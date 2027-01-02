mod lexical_arena;
mod simd;
mod command;
mod argon2;
mod crypto;
mod fast_loops;
mod json;
mod net;
mod text;
mod views;
use views::{View, ViewOp};

pub(crate) use net::TcpHandles;

use crate::check::Command;
use std::ffi::OsString;

use text::Text;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use crate::ast::*;
use crate::mir::*;
use crate::sched::{self, Channel, Context, GreenTask, Scheduler, ScopeState, TaskFrame, VmMutex};

const MAX_CALL_DEPTH: usize = 512;
const MAX_SCALAR_STACK_SLOTS: usize = 128 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }

    pub fn range_i64(&mut self, lo: i64, hi: i64) -> i64 {
        if lo >= hi {
            return lo;
        }
        let span = (hi as i128 - lo as i128) as u128 + 1;
        let draw = if span == (u64::MAX as u128) + 1 {
            self.next_u64() as u128
        } else {
            (self.next_u64() as u128) % span
        };
        (lo as i128 + draw as i128) as i64
    }

    pub fn next_bool(&mut self) -> bool {
        (self.next_u64() & 1) == 1
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumKind {
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MapKey {
    I8(i8),
    I16(i16),
    I32(i32),
    I64(i64),
    U8(u8),
    U16(u16),
    U32(u32),
    U64(u64),
    Bool(bool),
    Str(Text),
    Idx(u32),
}

impl MapKey {
    fn from_val(v: &Val) -> Result<Self, RuntimeTrap> {
        Ok(match v {
            Val::I8(n) => MapKey::I8(*n),
            Val::I16(n) => MapKey::I16(*n),
            Val::I32(n) => MapKey::I32(*n),
            Val::Int(n) => MapKey::I64(*n),
            Val::U8(n) => MapKey::U8(*n),
            Val::U16(n) => MapKey::U16(*n),
            Val::U32(n) => MapKey::U32(*n),
            Val::U64(n) => MapKey::U64(*n),
            Val::Bool(b) => MapKey::Bool(*b),
            Val::Str(s) => MapKey::Str(s.clone()),
            Val::Idx(n) => MapKey::Idx(*n),
            _ => return Err(RuntimeTrap::error("unsupported map key")),
        })
    }

    fn to_val(&self) -> Val {
        match self {
            MapKey::I8(n) => Val::I8(*n),
            MapKey::I16(n) => Val::I16(*n),
            MapKey::I32(n) => Val::I32(*n),
            MapKey::I64(n) => Val::Int(*n),
            MapKey::U8(n) => Val::U8(*n),
            MapKey::U16(n) => Val::U16(*n),
            MapKey::U32(n) => Val::U32(*n),
            MapKey::U64(n) => Val::U64(*n),
            MapKey::Bool(b) => Val::Bool(*b),
            MapKey::Str(s) => Val::Str(s.clone()),
            MapKey::Idx(n) => Val::Idx(*n),
        }
    }
}

#[derive(Debug, Clone)]
pub struct VmMap {
    entries: HashMap<MapKey, Val>,
    capacity: usize,
}

impl VmMap {
    const INITIAL: usize = 56;
    const MAX: usize = 7 << 28;

    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            capacity: 0,
        }
    }

    fn capacity_for(&self, total: i64) -> Option<usize> {
        let total = usize::try_from(total).ok()?;
        if total > Self::MAX {
            return None;
        }
        if total <= self.capacity {
            return Some(self.capacity);
        }
        let mut capacity = self.capacity.max(Self::INITIAL);
        while capacity < total {
            capacity *= 2;
        }
        let buckets = capacity / 7 * 8;
        (buckets <= isize::MAX as usize / (size_of::<(MapKey, Val)>() + 1)).then_some(capacity)
    }

    fn additional_bytes(&self, capacity: usize) -> usize {
        (capacity - self.capacity) / 7 * 8 * (size_of::<(MapKey, Val)>() + 1)
    }

    fn reserve_for_insert(&mut self, rt: &mut RuntimeCtx) -> Result<(), RuntimeTrap> {
        let capacity = self.capacity_for(self.entries.len() as i64 + 1)
            .ok_or_else(|| RuntimeTrap::error("map capacity overflow"))?;
        let bytes = self.additional_bytes(capacity);
        rt.check_growth(bytes)?;
        self.try_reserve(capacity).map_err(|_| RuntimeTrap::error("out of memory"))?;
        rt.charge_heap(bytes)
    }

    fn try_reserve(&mut self, capacity: usize) -> Result<(), std::collections::TryReserveError> {
        self.entries.try_reserve(capacity - self.entries.len())?;
        self.capacity = capacity;
        Ok(())
    }

    fn insert(&mut self, key: MapKey, value: Val) {
        if self.entries.len() == self.capacity && !self.entries.contains_key(&key) {
            let capacity = self.capacity_for(self.capacity as i64 + 1).expect("map capacity overflow");
            self.try_reserve(capacity).expect("out of memory");
        }
        self.entries.insert(key, value);
    }

    fn iter(&self) -> impl Iterator<Item = (&MapKey, &Val)> {
        let mut entries: Vec<_> = self.entries.iter().collect();
        entries.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
        entries.into_iter()
    }
}

#[derive(Debug)]
pub struct PoolInner {
    pub slots: Vec<Val>,
    pub gens: Vec<u32>,
    pub occupied: Vec<bool>,
    pub free_list: Vec<u32>,
    pub bump: usize,
    pub len: usize,
    pub cap: usize,
}

#[derive(Debug)]
pub struct Fields {
    values: Vec<Val>,
    charge: Option<(Arc<AtomicUsize>, usize)>,
}

impl Drop for Fields {
    fn drop(&mut self) {
        if let Some((live, bytes)) = &self.charge {
            live.fetch_sub(*bytes, Ordering::Relaxed);
        }
        let mut pending = std::mem::take(&mut self.values);
        while let Some(value) = pending.pop() {
            match value {
                Val::Struct(fields) | Val::Enum(_, _, fields) => {
                    if let Some(mut fields) = Arc::into_inner(fields) {
                        pending.append(&mut fields.values);
                    }
                }
                Val::Some(v) | Val::Ok(v) | Val::Err(v) => pending.push(*v),
                Val::List(items) | Val::Table(items) => {
                    if let Some(items) = Arc::into_inner(items) {
                        pending.extend(items.into_inner().unwrap_or_else(|e| e.into_inner()));
                    }
                }
                Val::Map(map) => {
                    if let Some(map) = Arc::into_inner(map) {
                        pending.extend(map.into_inner().unwrap_or_else(|e| e.into_inner()).entries.into_values());
                    }
                }
                Val::Pool(pool) => {
                    if let Some(pool) = Arc::into_inner(pool) {
                        pending.extend(pool.into_inner().unwrap_or_else(|e| e.into_inner()).slots);
                    }
                }
                Val::Closure(_, captures) => pending.extend(captures),
                _ => {}
            }
        }
    }
}

#[derive(Debug, Clone)]
pub enum Val {
    I8(i8),
    I16(i16),
    I32(i32),
    Int(i64),
    U8(u8),
    U16(u16),
    U32(u32),
    U64(u64),
    F32(f32),
    F64(f64),
    SimdU8x16([u8; 16]),
    SimdU8x32([u8; 32]),
    SimdI64x4([i64; 4]),
    SimdF32x4([f32; 4]),
    SimdF32x8([f32; 8]),
    SimdF64x2([f64; 2]),
    Mask(u8, u32),
    ArenaRef(lexical_arena::ArenaHandle),
    ArenaList(lexical_arena::ArenaList),
    Bool(bool),
    Str(Text),
    StrBuf(Arc<Mutex<String>>),
    File(Arc<Mutex<Option<std::fs::File>>>),
    Context(Context),
    Bytes(Arc<[u8]>, std::ops::Range<usize>),
    Struct(Arc<Fields>),
    Enum(usize, usize, Arc<Fields>),
    Ok(Box<Val>),
    Err(Box<Val>),
    Some(Box<Val>),
    None,
    List(Arc<Mutex<Vec<Val>>>),
    BoolList(Arc<Mutex<Vec<bool>>>),
    Array(Arc<Vec<Val>>),
    View(View),
    Map(Arc<Mutex<VmMap>>),
    Set(Arc<Mutex<BTreeSet<MapKey>>>),
    Pool(Arc<Mutex<PoolInner>>),
    Id(u32, u32),
    Table(Arc<Mutex<Vec<Val>>>),
    Idx(u32),
    Chan(Arc<Channel>),
    Mutex(Arc<VmMutex>),
    Closure(usize, Vec<Val>),
    FnRef(usize),
    Void,
}

impl Val {
    pub fn as_i64(&self) -> Result<i64, RuntimeTrap> {
        Ok(match self {
            Val::I8(n) => *n as i64,
            Val::I16(n) => *n as i64,
            Val::I32(n) => *n as i64,
            Val::Int(n) => *n,
            Val::U8(n) => *n as i64,
            Val::U16(n) => *n as i64,
            Val::U32(n) => *n as i64,
            Val::U64(n) => *n as i64,
            Val::Idx(n) => *n as i64,
            _ => return Err(RuntimeTrap::error("expected integer")),
        })
    }

    pub fn cast_num(&self, target: NumKind) -> Result<Val, RuntimeTrap> {
        Ok(match self {
            Val::U64(n) => match target {
                NumKind::I8 => Val::I8(*n as i8),
                NumKind::I16 => Val::I16(*n as i16),
                NumKind::I32 => Val::I32(*n as i32),
                NumKind::I64 => Val::Int(*n as i64),
                NumKind::U8 => Val::U8(*n as u8),
                NumKind::U16 => Val::U16(*n as u16),
                NumKind::U32 => Val::U32(*n as u32),
                NumKind::U64 => Val::U64(*n),
                NumKind::F32 => Val::F32(*n as f32),
                NumKind::F64 => Val::F64(*n as f64),
            },
            Val::F32(x) => match target {
                NumKind::I8 => Val::I8(*x as i8),
                NumKind::I16 => Val::I16(*x as i16),
                NumKind::I32 => Val::I32(*x as i32),
                NumKind::I64 => Val::Int(*x as i64),
                NumKind::U8 => Val::U8(*x as u8),
                NumKind::U16 => Val::U16(*x as u16),
                NumKind::U32 => Val::U32(*x as u32),
                NumKind::U64 => Val::U64(*x as u64),
                NumKind::F32 => Val::F32(*x),
                NumKind::F64 => Val::F64(*x as f64),
            },
            Val::F64(x) => match target {
                NumKind::I8 => Val::I8(*x as i8),
                NumKind::I16 => Val::I16(*x as i16),
                NumKind::I32 => Val::I32(*x as i32),
                NumKind::I64 => Val::Int(*x as i64),
                NumKind::U8 => Val::U8(*x as u8),
                NumKind::U16 => Val::U16(*x as u16),
                NumKind::U32 => Val::U32(*x as u32),
                NumKind::U64 => Val::U64(*x as u64),
                NumKind::F32 => Val::F32(*x as f32),
                NumKind::F64 => Val::F64(*x),
            },
            other => {
                let n = other.as_i64()?;
                match target {
                    NumKind::I8 => Val::I8(n as i8),
                    NumKind::I16 => Val::I16(n as i16),
                    NumKind::I32 => Val::I32(n as i32),
                    NumKind::I64 => Val::Int(n),
                    NumKind::U8 => Val::U8(n as u8),
                    NumKind::U16 => Val::U16(n as u16),
                    NumKind::U32 => Val::U32(n as u32),
                    NumKind::U64 => Val::U64(n as u64),
                    NumKind::F32 => Val::F32(n as f32),
                    NumKind::F64 => Val::F64(n as f64),
                }
            }
        })
    }

    pub fn as_bool(&self) -> Result<bool, RuntimeTrap> {
        Ok(match self {
            Val::Bool(b) => *b,
            _ => return Err(RuntimeTrap::error("expected bool")),
        })
    }

    pub fn as_str(&self) -> Result<&str, RuntimeTrap> {
        Ok(match self {
            Val::Str(s) => s,
            _ => return Err(RuntimeTrap::error("expected str")),
        })
    }

    pub fn display(&self, m: &BytecodeModule, limit: usize) -> Result<String, RuntimeTrap> {
        let mut text = String::new();
        self.write_value(m, None, &mut text, limit, 0)?;
        Ok(text)
    }

    fn display_in_arena(&self, m: &BytecodeModule, arena: &mut Arena, limit: usize) -> Result<String, RuntimeTrap> {
        let mut text = String::new();
        self.write_value(m, Some(arena), &mut text, limit, 0)?;
        Ok(text)
    }

    fn write_value(&self, m: &BytecodeModule, mut arena: Option<&mut Arena>, text: &mut String, limit: usize, depth: usize) -> Result<(), RuntimeTrap> {
        if depth >= DISPLAY_DEPTH_LIMIT {
            return Err(RuntimeTrap::error("cyclic or deeply nested value"));
        }
        match self {
            Val::I8(n) => text.push_str(&n.to_string()),
            Val::I16(n) => text.push_str(&n.to_string()),
            Val::I32(n) => text.push_str(&n.to_string()),
            Val::Int(n) => text.push_str(&n.to_string()),
            Val::U8(n) => text.push_str(&n.to_string()),
            Val::U16(n) => text.push_str(&n.to_string()),
            Val::U32(n) => text.push_str(&n.to_string()),
            Val::U64(n) => text.push_str(&n.to_string()),
            Val::F32(n) => text.push_str(&n.to_string()),
            Val::F64(n) => text.push_str(&n.to_string()),
            Val::SimdU8x16(x) => text.push_str(&format!("{x:?}")),
            Val::SimdU8x32(x) => text.push_str(&format!("{x:?}")),
            Val::SimdI64x4(x) => text.push_str(&format!("{x:?}")),
            Val::SimdF32x4(x) => {
                text.push('[');
                for (i, v) in x.iter().enumerate() {
                    if i > 0 { text.push_str(", "); }
                    text.push_str(&v.to_string());
                }
                text.push(']');
            }
            Val::SimdF32x8(x) => {
                text.push('[');
                for (i, v) in x.iter().enumerate() {
                    if i > 0 { text.push_str(", "); }
                    text.push_str(&v.to_string());
                }
                text.push(']');
            }
            Val::SimdF64x2(x) => {
                text.push('[');
                for (i, v) in x.iter().enumerate() {
                    if i > 0 { text.push_str(", "); }
                    text.push_str(&v.to_string());
                }
                text.push(']');
            }
            Val::Mask(_, bits) => text.push_str(&format!("{bits}")),
            Val::ArenaRef(handle) => {
                if let (Some(a), Some(layout)) = (arena.as_deref_mut(), m.arena_layouts.get(handle.layout_id())) {
                    let v = a.read_object(*handle, layout)?;
                    v.write_value(m, Some(a), text, limit, depth + 1)?;
                } else {
                    text.push_str("<arena ref>");
                }
            }
            Val::ArenaList(list) => {
                if let Some(a) = arena.as_deref_mut() {
                    let len = list.len(a);
                    let mut values = Vec::with_capacity(len);
                    for i in 0..len {
                        values.push(a.list_get(list, i as i64)?);
                    }
                    text.push('[');
                    for (i, v) in values.iter().enumerate() {
                        if i > 0 { text.push_str(", "); }
                        v.write_value(m, Some(a), text, limit, depth + 1)?;
                    }
                    text.push(']');
                } else {
                    text.push_str("<arena list>");
                }
            }
            Val::Bool(b) => text.push_str(&b.to_string()),
            Val::Str(s) => text.push_str(s),
            Val::StrBuf(sb) => text.push_str(&sb.lock().unwrap()),
            Val::File(_) => text.push_str("<file>"),
            Val::Context(_) => text.push_str("<context>"),
            Val::Bytes(data, range) => text.push_str(&String::from_utf8_lossy(&data[range.clone()])),
            Val::Struct(fields) | Val::Enum(_, _, fields) => {
                if let Val::Enum(ei, vi, _) = self {
                    let name = m.enum_variants.get(*ei).and_then(|vs| vs.get(*vi)).map(String::as_str);
                    text.push_str(name.unwrap_or("?"));
                }
                if !fields.values.is_empty() || matches!(self, Val::Struct(_)) {
                    text.push('(');
                    for (i, field) in fields.values.iter().enumerate() {
                        if i > 0 { text.push_str(", "); }
                        field.write_value(m, arena.as_deref_mut(), text, limit, depth + 1)?;
                    }
                    text.push(')');
                }
            }
            Val::Ok(v) | Val::Err(v) | Val::Some(v) => {
                text.push_str(match self {
                    Val::Ok(_) => "Ok(",
                    Val::Err(_) => "Err(",
                    _ => "Some(",
                });
                v.write_value(m, arena.as_deref_mut(), text, limit, depth + 1)?;
                text.push(')');
            }
            Val::None => text.push_str("None"),
            Val::List(items) => {
                let values = items.lock().unwrap().clone();
                text.push('[');
                for (i, v) in values.iter().enumerate() {
                    if i > 0 { text.push_str(", "); }
                    v.write_value(m, arena.as_deref_mut(), text, limit, depth + 1)?;
                }
                text.push(']');
            }
            Val::BoolList(items) => {
                let values = items.lock().unwrap().clone();
                text.push('[');
                for (i, &b) in values.iter().enumerate() {
                    if i > 0 { text.push_str(", "); }
                    text.push_str(if b { "true" } else { "false" });
                }
                text.push(']');
            }
            Val::Array(values) => {
                text.push('[');
                for (i, value) in values.iter().enumerate() {
                    if i > 0 { text.push_str(", "); }
                    value.write_value(m, arena.as_deref_mut(), text, limit, depth + 1)?;
                }
                text.push(']');
            }
            Val::View(view) => text.push_str(&format!("<view of {} bytes>", view.len())),
            Val::Map(map) => {
                let entries = map.lock().unwrap().clone();
                text.push('{');
                for (i, (k, v)) in entries.iter().enumerate() {
                    if i > 0 { text.push_str(", "); }
                    k.to_val().write_value(m, arena.as_deref_mut(), text, limit, depth + 1)?;
                    text.push_str(": ");
                    v.write_value(m, arena.as_deref_mut(), text, limit, depth + 1)?;
                }
                text.push('}');
            }
            Val::Set(set) => {
                let items = set.lock().unwrap().clone();
                text.push('{');
                for (i, k) in items.iter().enumerate() {
                    if i > 0 { text.push_str(", "); }
                    k.to_val().write_value(m, arena.as_deref_mut(), text, limit, depth + 1)?;
                }
                text.push('}');
            }
            Val::Pool(pool) => {
                let g = pool.lock().unwrap();
                text.push_str(&format!("<pool:{}/{}>", g.len, g.cap));
            }
            Val::Id(idx, generation) => text.push_str(&format!("Id({idx}#{generation})")),
            Val::Table(items) => {
                let values = items.lock().unwrap().clone();
                text.push_str("Table[");
                for (i, v) in values.iter().enumerate() {
                    if i > 0 { text.push_str(", "); }
                    v.write_value(m, arena.as_deref_mut(), text, limit, depth + 1)?;
                }
                text.push(']');
            }
            Val::Idx(n) => text.push_str(&format!("Idx({n})")),
            Val::Chan(_) => text.push_str("<chan>"),
            Val::Mutex(_) => text.push_str("<mutex>"),
            Val::Closure(_, _) | Val::FnRef(_) => text.push_str("<fn>"),
            Val::Void => text.push_str("void"),
        }
        if text.len() > limit {
            return Err(RuntimeTrap::ArenaOom("formatted value exceeds memory limit".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub enum RuntimeTrap {
    Exit(u8),
    FuelExhausted,
    Timeout(u64),
    ArenaOom(String),
    AssertFailed(String),
    RuntimeError(String),
}

impl RuntimeTrap {
    fn invalid_access(index: i64, len: usize) -> Self {
        Self::RuntimeError(format!("index {index} out of bounds for length {len}"))
    }

    fn error(msg: &str) -> Self {
        Self::RuntimeError(msg.into())
    }
}

pub struct IsolateOutcome {
    pub result: Result<String, RuntimeTrap>,
    pub fuel_used: u64,
    pub fuel_limit: u64,
    pub peak_arena_bytes: usize,
    pub mem_limit_bytes: usize,
    pub captured_output: Vec<String>,
}

pub struct Arena {
    pos: usize,
    peak_pos: usize,
    cap_limit: Option<usize>,
    marks: Vec<(usize, usize)>,
    slab: lexical_arena::Slab,
    heap_bytes: usize,
    live_fields: Option<Arc<AtomicUsize>>,
    resets: i64,
    heap_allocs: i64,
}

impl Arena {
    pub fn new() -> Self {
        Self::new_with_limit(None)
    }

    pub fn new_capped(limit_bytes: usize) -> Self {
        Self::new_with_limit(Some(limit_bytes))
    }

    fn new_with_limit(cap_limit: Option<usize>) -> Self {
        Self {
            pos: 0,
            peak_pos: 0,
            cap_limit,
            marks: Vec::with_capacity(8),
            slab: lexical_arena::Slab::default(),
            heap_bytes: 0,
            live_fields: cap_limit.map(|_| Arc::new(AtomicUsize::new(0))),
            resets: 0,
            heap_allocs: 0,
        }
    }

    pub fn enter(&mut self) {
        self.marks.push((self.pos, self.slab.mark()));
    }

    pub fn exit(&mut self) {
        let (pos, mark) = self.marks.pop().unwrap_or_default();
        self.pos = pos;
        self.slab.rewind(mark);
        self.resets += 1;
    }

    fn check_growth(&mut self, bytes: usize) -> Result<(), RuntimeTrap> {
        let Some(limit) = self.cap_limit else {
            return Ok(());
        };
        let used = self.pos + self.tracked_heap();
        if bytes > limit.saturating_sub(used) {
            return Err(RuntimeTrap::ArenaOom(format!(
                "isolate memory limit exceeded (used={used} bytes, requested={bytes} bytes, limit={limit} bytes)"
            )));
        }
        self.peak_pos = self.peak_pos.max(used + bytes);
        Ok(())
    }

    fn charge_heap(&mut self, bytes: usize) -> Result<(), RuntimeTrap> {
        if self.cap_limit.is_some() {
            self.check_growth(bytes)?;
            self.heap_bytes += bytes;
        }
        Ok(())
    }

    fn fields(&mut self, values: Vec<Val>) -> Result<Arc<Fields>, RuntimeTrap> {
        let charge = if let Some(live) = self.live_fields.clone() {
            let bytes = size_of::<Fields>() + values.capacity() * size_of::<Val>() + 2 * size_of::<usize>();
            self.check_growth(bytes)?;
            live.fetch_add(bytes, Ordering::Relaxed);
            Some((live, bytes))
        } else {
            None
        };
        Ok(Arc::new(Fields { values, charge }))
    }

    fn tracked_heap(&self) -> usize {
        self.heap_bytes + self.live_fields.as_ref().map_or(0, |live| live.load(Ordering::Relaxed))
    }

    fn charge(&mut self, bytes: usize, align: usize) -> Result<(), String> {
        let overflow = || format!("arena size overflow requesting {bytes} bytes");
        let aligned = self.pos.checked_add(align - 1).ok_or_else(overflow)? & !(align - 1);
        let end = aligned.checked_add(bytes).ok_or_else(overflow)?;
        let total = end.checked_add(self.tracked_heap()).ok_or_else(overflow)?;
        if let Some(limit) = self.cap_limit {
            if total > limit {
                return Err(format!(
                    "arena memory limit exceeded (used={} bytes, requested={bytes} bytes, limit={limit} bytes)",
                    self.pos + self.tracked_heap()
                ));
            }
        }
        if bytes != 0 {
            self.heap_allocs += 1;
        }
        self.pos = end;
        self.peak_pos = self.peak_pos.max(total);
        Ok(())
    }
}

#[derive(Default)]
pub struct TaskState {
    scopes: Vec<Arc<ScopeState>>,
    pos: usize,
    marks: Vec<(usize, usize)>,
    slab: lexical_arena::Slab,
}

fn frame_bytes(locals: usize) -> usize {
    size_of::<TaskFrame>() + (locals + 16) * size_of::<Val>()
}

fn task_bytes(locals: usize) -> usize {
    size_of::<GreenTask>() + size_of::<TaskState>() + frame_bytes(locals)
}

pub struct RuntimeCtx {
    program_args: Option<Vec<OsString>>,
    pub arena: Arena,
    tcp: Arc<TcpHandles>,
    pub sched: Option<Arc<Scheduler>>,
    owns_sched: bool,
    channels: Vec<std::sync::Weak<Channel>>,
    pub scopes: Vec<Arc<ScopeState>>,
    pub active_locks: Vec<(Arc<VmMutex>, usize)>,
    pub start_time: Instant,
    pub fake_clock_ms: Option<i64>,
    pub rand_rng: Option<SplitMix64>,
    pub captured_output: Option<Vec<String>>,
    pub fuzz_rng: Option<SplitMix64>,
    pub trap: Option<RuntimeTrap>,
    pub fuel_limit: Option<u64>,
    pub fuel_remaining: u64,
    pub fuel_used: u64,
    pub deadline: Option<Instant>,
    pub timeout_ms: u64,
    deadline_ticks: u32,
    pub call_depth: usize,
    scalar_frames: Vec<i64>,
}

fn deep_clone_val(val: &Val, rt: &mut RuntimeCtx, depth: usize) -> Result<Val, RuntimeTrap> {
    if depth > 256 {
        return Err(RuntimeTrap::error("channel value nesting limit exceeded"));
    }
    match val {
        Val::List(list) => {
            let snapshot: Vec<Val> = list.lock().unwrap_or_else(|e| e.into_inner()).clone();
            rt.charge_heap(
                size_of::<Vec<Val>>().saturating_add(snapshot.len().saturating_mul(size_of::<Val>())),
            )?;
            let mut out = Vec::with_capacity(snapshot.len());
            for item in &snapshot {
                out.push(deep_clone_val(item, rt, depth + 1)?);
            }
            Ok(Val::List(Arc::new(Mutex::new(out))))
        }
        Val::BoolList(list) => {
            let snapshot: Vec<bool> = list.lock().unwrap_or_else(|e| e.into_inner()).clone();
            rt.charge_heap(size_of::<Vec<bool>>().saturating_add(snapshot.len()))?;
            Ok(Val::BoolList(Arc::new(Mutex::new(snapshot))))
        }
        Val::Table(items) => {
            let snapshot: Vec<Val> = items.lock().unwrap_or_else(|e| e.into_inner()).clone();
            rt.charge_heap(
                size_of::<Vec<Val>>().saturating_add(snapshot.len().saturating_mul(size_of::<Val>())),
            )?;
            let mut out = Vec::with_capacity(snapshot.len());
            for item in &snapshot {
                out.push(deep_clone_val(item, rt, depth + 1)?);
            }
            Ok(Val::Table(Arc::new(Mutex::new(out))))
        }
        Val::Map(map) => {
            let snapshot: Vec<(MapKey, Val)> = map
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            rt.charge_heap(
                size_of::<VmMap>()
                    .saturating_add(snapshot.len().saturating_mul(size_of::<(MapKey, Val)>())),
            )?;
            let mut out = VmMap::new();
            for (k, v) in &snapshot {
                out.insert(k.clone(), deep_clone_val(v, rt, depth + 1)?);
            }
            Ok(Val::Map(Arc::new(Mutex::new(out))))
        }
        Val::Set(set) => {
            let snapshot: BTreeSet<MapKey> = set.lock().unwrap_or_else(|e| e.into_inner()).clone();
            rt.charge_heap(
                size_of::<BTreeSet<MapKey>>()
                    .saturating_add(snapshot.len().saturating_mul(size_of::<MapKey>())),
            )?;
            Ok(Val::Set(Arc::new(Mutex::new(snapshot))))
        }
        Val::Pool(pool) => {
            let p = pool.lock().unwrap_or_else(|e| e.into_inner());
            let mut new_slots = Vec::with_capacity(p.slots.len());
            for (i, s) in p.slots.iter().enumerate() {
                if p.occupied.get(i).copied().unwrap_or(false) {
                    new_slots.push(deep_clone_val(s, rt, depth + 1)?);
                } else {
                    new_slots.push(Val::Void);
                }
            }
            let cloned = PoolInner {
                slots: new_slots,
                gens: p.gens.clone(),
                occupied: p.occupied.clone(),
                free_list: p.free_list.clone(),
                bump: p.bump,
                len: p.len,
                cap: p.cap,
            };
            drop(p);
            rt.charge_heap(size_of::<PoolInner>().saturating_add(cloned.cap.saturating_mul(size_of::<Val>())))?;
            Ok(Val::Pool(Arc::new(Mutex::new(cloned))))
        }
        Val::StrBuf(sb) => {
            let text = sb.lock().unwrap_or_else(|e| e.into_inner()).clone();
            rt.charge_heap(size_of::<String>().saturating_add(text.len()))?;
            Ok(Val::StrBuf(Arc::new(Mutex::new(text))))
        }
        Val::Struct(fields) => {
            let mut out = Vec::with_capacity(fields.values.len());
            for f in &fields.values {
                out.push(deep_clone_val(f, rt, depth + 1)?);
            }
            Ok(Val::Struct(rt.fields(out)?))
        }
        Val::Enum(ei, vi, fields) => {
            let mut out = Vec::with_capacity(fields.values.len());
            for f in &fields.values {
                out.push(deep_clone_val(f, rt, depth + 1)?);
            }
            Ok(Val::Enum(*ei, *vi, rt.fields(out)?))
        }
        Val::Ok(v) => Ok(Val::Ok(Box::new(deep_clone_val(v, rt, depth + 1)?))),
        Val::Err(v) => Ok(Val::Err(Box::new(deep_clone_val(v, rt, depth + 1)?))),
        Val::Some(v) => Ok(Val::Some(Box::new(deep_clone_val(v, rt, depth + 1)?))),
        _ => Ok(val.clone()),
    }
}

impl RuntimeCtx {
    pub fn new_host() -> Self {
        Self::with_arena(Arena::new())
    }

    fn with_arena(arena: Arena) -> Self {
        Self {
            arena,
            program_args: None,
            tcp: Arc::default(),
            sched: None,
            owns_sched: true,
            channels: Vec::new(),
            scopes: Vec::new(),
            active_locks: Vec::new(),
            start_time: Instant::now(),
            fake_clock_ms: None,
            rand_rng: None,
            captured_output: None,
            fuzz_rng: None,
            trap: None,
            fuel_limit: None,
            fuel_remaining: 0,
            fuel_used: 0,
            deadline: None,
            timeout_ms: 0,
            deadline_ticks: 0,
            call_depth: 0,
            scalar_frames: Vec::new(),
        }
    }

    pub fn new_test(fake_clock_ms: Option<i64>) -> Self {
        let mut rt = Self::new_host();
        rt.fake_clock_ms = fake_clock_ms;
        rt.captured_output = Some(Vec::new());
        rt
    }

    pub fn new_worker(sched: Arc<Scheduler>) -> Self {
        let mut rt = Self::new_host();
        if let Some((dl, ms)) = sched.deadline() {
            rt.deadline = Some(dl);
            rt.timeout_ms = ms;
        }
        rt.tcp = Arc::clone(sched.tcp());
        rt.sched = Some(sched);
        rt.owns_sched = false;
        rt
    }

    pub fn new_isolate(fuel_limit: u64, mem_limit_bytes: usize, capture_io: bool) -> Self {
        let mut rt = Self::with_arena(Arena::new_capped(mem_limit_bytes));
        rt.captured_output = capture_io.then(Vec::new);
        rt.fuel_limit = Some(fuel_limit);
        rt.fuel_remaining = fuel_limit;
        rt
    }

    fn charge_fuel(&mut self, cost: u64) -> Result<(), RuntimeTrap> {
        if let Some(deadline) = self.deadline {
            self.deadline_ticks = self.deadline_ticks.wrapping_add(1);
            if self.deadline_ticks & 1023 == 0 && Instant::now() >= deadline {
                return Err(RuntimeTrap::Timeout(self.timeout_ms));
            }
        }
        if self.fuel_limit.is_none() {
            return Ok(());
        }
        if self.fuel_remaining < cost {
            self.fuel_used += self.fuel_remaining;
            self.fuel_remaining = 0;
            return Err(RuntimeTrap::FuelExhausted);
        }
        self.fuel_remaining -= cost;
        self.fuel_used += cost;
        Ok(())
    }

    fn check_growth(&mut self, bytes: usize) -> Result<(), RuntimeTrap> {
        self.arena.check_growth(bytes)
    }

    fn charge_heap(&mut self, bytes: usize) -> Result<(), RuntimeTrap> {
        self.arena.charge_heap(bytes)
    }

    fn fields(&mut self, values: Vec<Val>) -> Result<Arc<Fields>, RuntimeTrap> {
        self.arena.fields(values)
    }

    fn reserve_string(&mut self, buf: &mut String, extra: usize) -> Result<(), RuntimeTrap> {
        let growth = extra.saturating_sub(buf.capacity() - buf.len());
        if growth == 0 {
            return Ok(());
        }
        self.charge_heap(growth)?;
        let result = if self.arena.cap_limit.is_some() {
            buf.try_reserve_exact(extra)
        } else {
            buf.try_reserve(extra)
        };
        result.map_err(|_| RuntimeTrap::ArenaOom(format!("cannot grow string by {growth} bytes")))
    }

    pub(crate) fn swap_task_arena(&mut self, task: &mut TaskState) {
        std::mem::swap(&mut self.arena.pos, &mut task.pos);
        std::mem::swap(&mut self.arena.marks, &mut task.marks);
        std::mem::swap(&mut self.arena.slab, &mut task.slab);
    }

    fn switch_task(&mut self, task: &mut TaskState) {
        let used = self.arena.pos + self.arena.heap_bytes;
        std::mem::swap(&mut self.scopes, &mut task.scopes);
        std::mem::swap(&mut self.arena.pos, &mut task.pos);
        std::mem::swap(&mut self.arena.marks, &mut task.marks);
        std::mem::swap(&mut self.arena.slab, &mut task.slab);
        self.arena.heap_bytes = used - self.arena.pos;
    }

    fn run_next_task(&mut self, m: &Arc<BytecodeModule>, sched: &Scheduler) -> Result<(), RuntimeTrap> {
        let Some(task) = sched.next_local() else {
            return Err(RuntimeTrap::error("channel deadlock: no runnable tasks"));
        };
        let local = Arc::clone(&task.state);
        let mut state = local.lock().unwrap();
        let bytes = task_bytes(task.frames[0].locals.len());
        self.switch_task(&mut state);
        let outcome = step_task(m, task, self, 256);
        self.switch_task(&mut state);
        if let Some(trap) = self.trap.take() {
            return Err(trap);
        }
        match outcome {
            StepOutcome::Done(scope) => {
                self.arena.heap_bytes -= bytes + state.pos;
                sched.finish_local(&scope);
            }
            StepOutcome::Yield(task) => sched.push_task(task),
            StepOutcome::Suspended => {}
        }
        Ok(())
    }

    fn ensure_sched(&mut self, m: &Arc<BytecodeModule>) -> Result<Arc<Scheduler>, RuntimeTrap> {
        if let Some(s) = &self.sched {
            return Ok(Arc::clone(s));
        }
        let s = if self.fuel_limit.is_some() {
            Scheduler::local()
        } else {
            Scheduler::start_with_tcp(Arc::clone(m), self.deadline.map(|dl| (dl, self.timeout_ms)), Arc::clone(&self.tcp))?
        };
        self.sched = Some(Arc::clone(&s));
        Ok(s)
    }
}

impl Drop for RuntimeCtx {
    fn drop(&mut self) {
        if self.owns_sched {
            for ch in self.channels.iter().filter_map(std::sync::Weak::upgrade) {
                ch.cancel_waiters();
            }
            if let Some(s) = self.sched.take() {
                s.shutdown();
            }
        }
    }
}

#[derive(Debug, Clone)]
pub enum Op {
    Unsupported(String),
    PushInt(i64),
    PushTypedInt(i128, NumKind),
    PushFloat(f64),
    PushF32(f32),
    PushBool(bool),
    PushVoid,
    PushStr(Text),
    PushBytes(Arc<[u8]>),
    PushFn(usize),
    MakeClosure(usize, usize),
    Load(usize),
    Store(usize),
    Dup,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Not,
    Neg,
    Min,
    Max,
    Clamp,
    Sin,
    Cos,
    MakeStruct(usize),
    GetField(usize),
    SetField(usize),
    MakeEnum(usize, usize, usize),
    CheckVariant(usize, usize, usize),
    ExtractVariantField(usize),
    MakeOk,
    MakeErr,
    MakeSome,
    MakeNone,
    CheckOk(usize),
    CheckErr(usize),
    CheckSome(usize),
    CheckNone(usize),
    UnwrapPayload,
    TryUnwrap(usize),
    IsOk,
    IsErr,
    IsSome,
    IsNone,
    CheckInt(i64, usize),
    CheckBool(bool, usize),
    MakeList(usize),
    MakeBoolList(usize),
    MakeArray(usize),
    RepeatArray(usize),
    View(ViewOp),
    IndexReplace,
    MakeMap(usize),
    MapSet,
    MapReserve,
    MapCapacity,
    MapAdd,
    MapGet,
    MapContains,
    MapRemove,
    MapKeys,
    MapValues,
    MapCopy,
    SetNew,
    SetInsert,
    SetContains,
    SetRemove,
    SetItems,
    SetCopy,
    TableNew,
    TableAdd,
    TableCopy,
    IdxRaw,
    ViewCheck,
    Index,
    IndexSet,
    ArenaSlice(usize),
    PoolNew(usize),
    PoolInsert,
    PoolGet,
    PoolSet,
    PoolRemove,
    PoolLen,
    PoolCap,
    IdIndex,
    IdGen,
    HostLog,
    Len,
    ListPush,
    ListPop,
    ListCopy,
    ListExtend,
    ToLeBytes,
    F32ToBits,
    F64ToBits,
    F32FromBits,
    F64FromBits,
    ListMap,
    ListFilter,
    ListAny,
    ListSum,
    Range(bool),
    BytesFromStr,
    Simd(simd::SimdOp),
    ArenaObject(u32, Option<usize>),
    ArenaList(Arc<lexical_arena::Layout>),
    GetArenaField(Arc<lexical_arena::Layout>, usize),
    ArenaEnter,
    ArenaExit,
    ArenaBytes,
    Slice,
    FindByte(bool),
    BytesToStr,
    ArenaPos,
    ArenaResets,
    ArenaHeapAllocs,
    ChanNew,
    MutexNew,
    MutexLock(usize),
    MutexUnlock(usize),
    DeepClone,
    Send(bool),
    Recv,
    RecvTimeout,
    ScopeEnter,
    ScopeExit,
    Spawn(usize, usize),
    ParallelMap,
    ParallelSum,
    ParallelMapWith,
    SchedExecuted,
    SchedStolen,
    SchedWorkers,
    CpuThreads,
    ClockUs,
    NowMs,
    SleepMs,
    AdvanceClock,
    CapturedOutput,
    RuntimeStats,
    FuzzInt,
    FuzzSlice,
    StrConcat,
    StrStartsWith,
    StrSlice,
    StrFind,
    StrCompare,
    StrTrim,
    StrToLower,
    StrToUpper,
    StrReplace,
    StrRepeat,
    WrapAdd,
    WrapSub,
    WrapMul,
    ToStr,
    ParseI64,
    StrParseF64,
    StrByteAt,
    StrFindByte,
    FmtF64,
    StrBufNew,
    StrBufPush,
    StrBufPushI64,
    StrBufPushByte,
    StrBufToStr,
    Sqrt,
    Abs,
    Command(Command),
    FsOpenWrite,
    FsOpenRead,
    FsOpenRw,
    FsPread,
    FsPwrite,
    FsSize,
    FsReadBytes,
    FsWriteBytes,
    EnvGet,
    ListSlice,
    FsWriteI64Buf,
    FsReadI64Buf,
    FsSync,
    FsClose,
    FsRemove,
    StrToBytes,
    Cast(NumKind),
    TcpListen,
    TcpLocalPort,
    TcpAccept,
    CtxBackground,
    CtxChild(bool),
    CtxCancel,
    CtxDone,
    CtxErr,
    CtxRemaining,
    SleepCtx,
    ChanCtx(bool),
    TcpConnectCtx,
    TcpReadCtx,
    HttpRequestCtx(bool),
    HttpReqContext,
    TcpConnect,
    TcpRead,
    TcpReadBytes,
    TcpWrite,
    TcpWriteBytes,
    TcpSetTimeout,
    TcpClose,
    HttpRespond,
    HttpListen,
    HttpLocalPort,
    HttpAccept,
    HttpAcceptTimeout,
    HttpNext,
    HttpListenConfig,
    HttpServeStart,
    HttpShutdown,
    HttpReqMethod,
    HttpReqPath,
    HttpReqQuery,
    HttpReqBody,
    HttpReqBodyBytes,
    HttpReqHeader,
    HttpReqHeaders,
    HttpRespondText,
    HttpRespondBytes,
    HttpRespondHeaders,
    HttpReqUpgrade,
    HttpStreamStart(bool),
    HttpStreamWrite,
    HttpStreamWriteBytes,
    HttpStreamEnd,
    HttpClose,
    HttpGet,
    HttpPost,
    HttpRequest,
    HttpRequestTimeout,
    HttpClientOpen(bool),
    HttpClientRead,
    HttpClientClose,
    SignalShouldStop,
    JsonValid,
    JsonGetStr,
    JsonGetI64,
    JsonGetBool,
    JsonGetRaw,
    JsonArrayItems,
    JsonEscape,
    JsonParseStr,
    JsonEncode(Box<Type>),
    JsonDecode(Box<Type>),
    Sha256Bytes,
    Sha256Hex,
    Sha512Bytes,
    Sha512Hex,
    Argon2id { extended: bool, verify: bool },
    HmacSha256,
    HmacSha256Hex,
    ConstTimeEq,
    Ed25519PublicKey,
    Ed25519Sign,
    Ed25519Verify,
    HexEncode,
    HexDecode,
    Base64Encode,
    Base64Decode,
    Base64UrlEncode,
    Base64UrlDecode,
    UrlEncode,
    UrlDecode,
    SetRandSeed,
    RandBytes,
    RandU64,
    FsMkdirAll,
    FsListDir,
    FsIsDir,
    FsStatSize,
    FsChmod,
    FsCreatePrivate,
    FsWriteAtomic,
    ExecRun,
    ExternUnsupported(String),
    ExecRunEx,
    ExecRunCtx,
    ProcExecKill,
    ExecSpawn,
    ExecKill,
    ExecWait,
    Assert(usize, String),
    JumpIfFalse(usize),
    Jump(usize),
    Call(usize, usize),
    Print(usize),
    Pop,
    Ret,
}

pub struct Chunk {
    pub name: String,
    pub params: usize,
    pub locals: usize,
    pub mut_params: Vec<usize>,
    pub code: Vec<Op>,
    pub local_tys: Vec<Type>,
    loops: OnceLock<Option<fast_loops::Table>>,
}

impl Chunk {
    fn loops(&self) -> Option<&fast_loops::Table> {
        self.loops
            .get_or_init(|| fast_loops::build(&self.code, &self.local_tys, &self.mut_params))
            .as_ref()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScalarKind {
    Int,
    Bool,
}

impl ScalarKind {
    fn from_type(ty: &Type) -> Option<Self> {
        match ty {
            Type::I64 => Some(Self::Int),
            Type::Bool => Some(Self::Bool),
            _ => None,
        }
    }

    fn unpack(self, val: &Val) -> Option<i64> {
        match (self, val) {
            (Self::Int, Val::Int(n)) => Some(*n),
            (Self::Bool, Val::Bool(b)) => Some(i64::from(*b)),
            _ => None,
        }
    }

    fn pack(self, n: i64) -> Val {
        match self {
            Self::Int => Val::Int(n),
            Self::Bool => Val::Bool(n != 0),
        }
    }
}

struct ScalarChunk {
    signature: ScalarSignature,
    fast: OnceLock<Option<FastFunc>>,
}

struct ScalarSignature {
    params: Box<[ScalarKind]>,
    ret: ScalarKind,
}

impl ScalarSignature {
    fn from_func(func: &MirFunc) -> Option<Self> {
        let ret = ScalarKind::from_type(&func.ret)?;
        let params = func
            .params
            .iter()
            .enumerate()
            .map(|(slot, param)| {
                if param.is_mut || param.local != slot {
                    return None;
                }
                ScalarKind::from_type(&param.ty)
            })
            .collect::<Option<_>>()?;
        Some(Self { params, ret })
    }
}

#[derive(Clone, Copy)]
enum FastOperand {
    Slot(usize),
    Immediate(i64),
}

impl FastOperand {
    #[inline]
    fn read(self, frame: &[i64]) -> i64 {
        match self {
            Self::Slot(slot) => frame[slot],
            Self::Immediate(n) => n,
        }
    }
}

#[derive(Clone, Copy)]
enum FastBinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    WrapAdd,
    WrapSub,
    WrapMul,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl FastBinaryOp {
    fn from_op(op: &Op) -> Option<Self> {
        Some(match op {
            Op::Add => Self::Add,
            Op::Sub => Self::Sub,
            Op::Mul => Self::Mul,
            Op::Div => Self::Div,
            Op::Mod => Self::Mod,
            Op::BitAnd => Self::BitAnd,
            Op::BitOr => Self::BitOr,
            Op::BitXor => Self::BitXor,
            Op::Shl => Self::Shl,
            Op::Shr => Self::Shr,
            Op::WrapAdd => Self::WrapAdd,
            Op::WrapSub => Self::WrapSub,
            Op::WrapMul => Self::WrapMul,
            Op::Eq => Self::Eq,
            Op::Ne => Self::Ne,
            Op::Lt => Self::Lt,
            Op::Le => Self::Le,
            Op::Gt => Self::Gt,
            Op::Ge => Self::Ge,
            _ => return None,
        })
    }

    fn result(self, left: ScalarKind, right: ScalarKind) -> Option<ScalarKind> {
        use ScalarKind::{Bool, Int};

        match (self, left, right) {
            (Self::Eq | Self::Ne, a, b) if a == b => Some(Bool),
            (Self::Lt | Self::Le | Self::Gt | Self::Ge, Int, Int) => Some(Bool),
            (Self::Add | Self::Sub | Self::Mul | Self::Div | Self::Mod, Int, Int) => Some(Int),
            (Self::BitAnd | Self::BitOr | Self::BitXor | Self::Shl | Self::Shr | Self::WrapAdd | Self::WrapSub | Self::WrapMul, Int, Int) => Some(Int),
            _ => None,
        }
    }

    #[inline]
    fn eval(self, a: i64, b: i64) -> Result<i64, &'static str> {
        match self {
            Self::Add => a.checked_add(b).ok_or("integer overflow in `+`"),
            Self::Sub => a.checked_sub(b).ok_or("integer underflow in `-`"),
            Self::Mul => a.checked_mul(b).ok_or("integer overflow in `*`"),
            Self::Div => a.checked_div(b).ok_or("division by zero or overflow"),
            Self::Mod => a.checked_rem(b).ok_or("modulo by zero or overflow"),
            Self::BitAnd => Ok(a & b),
            Self::BitOr => Ok(a | b),
            Self::BitXor => Ok(a ^ b),
            Self::Shl => (0..64).contains(&b).then(|| a.wrapping_shl(b as u32)).ok_or("shift amount out of range"),
            Self::Shr => (0..64).contains(&b).then(|| a.wrapping_shr(b as u32)).ok_or("shift amount out of range"),
            Self::WrapAdd => Ok(a.wrapping_add(b)),
            Self::WrapSub => Ok(a.wrapping_sub(b)),
            Self::WrapMul => Ok(a.wrapping_mul(b)),
            Self::Eq => Ok(i64::from(a == b)),
            Self::Ne => Ok(i64::from(a != b)),
            Self::Lt => Ok(i64::from(a < b)),
            Self::Le => Ok(i64::from(a <= b)),
            Self::Gt => Ok(i64::from(a > b)),
            Self::Ge => Ok(i64::from(a >= b)),
        }
    }
}

#[derive(Clone, Copy)]
enum FastExpr {
    Value(FastOperand),
    Binary(FastBinaryOp, FastOperand, FastOperand),
    Neg(FastOperand),
    Not(FastOperand),
}

impl FastExpr {
    #[inline]
    fn eval(self, frame: &[i64]) -> Result<i64, &'static str> {
        match self {
            Self::Value(value) => Ok(value.read(frame)),
            Self::Binary(op, a, b) => op.eval(a.read(frame), b.read(frame)),
            Self::Neg(value) => value.read(frame).checked_neg().ok_or("integer overflow in unary `-`"),
            Self::Not(value) => Ok(i64::from(value.read(frame) == 0)),
        }
    }
}

enum FastOp {
    Eval(usize, FastExpr),
    Jump(usize),
    Branch(FastExpr, usize),
    GuardReturn(FastExpr, FastOperand, usize),
    CountedLoop(Box<FastLoop>),
    CallOne(Option<usize>, FastExpr, usize),
    CallOneAdjusted(Option<usize>, FastAdjustment, usize),
    Call(Option<usize>, Box<[FastOperand]>, usize),
    Return(FastExpr),
}

struct FastAdjustment {
    slot: usize,
    amount: i64,
    subtract: bool,
}

impl FastAdjustment {
    fn from_expr(expr: FastExpr) -> Option<Self> {
        let FastExpr::Binary(op, FastOperand::Slot(slot), FastOperand::Immediate(amount)) = expr else {
            return None;
        };
        let subtract = match op {
            FastBinaryOp::Add => false,
            FastBinaryOp::Sub => true,
            _ => return None,
        };
        Some(Self { slot, amount, subtract })
    }

    #[inline]
    fn eval(&self, frame: &[i64]) -> Result<i64, &'static str> {
        if self.subtract {
            frame[self.slot].checked_sub(self.amount).ok_or("integer underflow in `-`")
        } else {
            frame[self.slot].checked_add(self.amount).ok_or("integer overflow in `+`")
        }
    }
}

struct FastLoop {
    counter: usize,
    limit: FastOperand,
    compare: FastBinaryOp,
    update: (usize, FastExpr),
    step_op: FastBinaryOp,
    step: i64,
    exit: usize,
}

impl FastLoop {
    fn from_blocks(header: &[FastOp], body: &[FastOp], start: usize, locals: usize) -> Option<Self> {
        use FastOperand::{Immediate, Slot};

        let [FastOp::Branch(FastExpr::Binary(compare, Slot(counter), limit), exit)] = header else {
            return None;
        };
        let [FastOp::Eval(dst, update), FastOp::Eval(next, FastExpr::Binary(step_op, Slot(source), Immediate(step))), FastOp::Jump(back)] = body else {
            return None;
        };
        if *back != start
            || *next != *counter
            || *source != *counter
            || *counter >= locals
            || *dst >= locals
            || *dst == *counter
            || matches!(limit, Slot(slot) if slot == dst || slot == counter || *slot >= locals)
            || !matches!(compare, FastBinaryOp::Lt | FastBinaryOp::Le | FastBinaryOp::Gt | FastBinaryOp::Ge)
            || !matches!(step_op, FastBinaryOp::Add | FastBinaryOp::Sub)
        {
            return None;
        }
        Some(Self {
            counter: *counter,
            limit: *limit,
            compare: *compare,
            update: (*dst, *update),
            step_op: *step_op,
            step: *step,
            exit: *exit,
        })
    }

    fn run(&self, frame: &mut [i64]) -> Result<(), &'static str> {
        let limit = self.limit.read(frame);
        let mut counter = frame[self.counter];
        while self.compare.eval(counter, limit)? != 0 {
            frame[self.update.0] = self.update.1.eval(frame)?;
            counter = self.step_op.eval(counter, self.step)?;
            frame[self.counter] = counter;
        }
        Ok(())
    }
}

struct FastFunc {
    code: Vec<FastOp>,
    slots: usize,
    max_frame_slots: OnceLock<Option<usize>>,
}

#[derive(Clone, Copy)]
struct FastValue {
    kind: ScalarKind,
    operand: FastOperand,
}

struct FastState {
    locals: Vec<Option<ScalarKind>>,
    stack: Vec<ScalarKind>,
}

struct FastBlock {
    ops: Vec<FastOp>,
    locals: Vec<Option<ScalarKind>>,
    stack: Vec<FastValue>,
    slots: usize,
}

impl FastBlock {
    fn new(state: &FastState) -> Self {
        let locals = state.locals.clone();
        let stack = state
            .stack
            .iter()
            .enumerate()
            .map(|(i, &kind)| FastValue {
                kind,
                operand: FastOperand::Slot(locals.len() + i),
            })
            .collect();
        Self { ops: Vec::new(), slots: locals.len() + state.stack.len(), locals, stack }
    }

    fn next_slot(&self) -> usize {
        self.locals.len() + self.stack.len()
    }

    fn push(&mut self, kind: ScalarKind, operand: FastOperand) {
        self.stack.push(FastValue { kind, operand });
    }

    fn push_slot(&mut self, kind: ScalarKind, slot: usize) {
        self.slots = self.slots.max(slot + 1);
        self.push(kind, FastOperand::Slot(slot));
    }

    fn push_expr(&mut self, kind: ScalarKind, expr: FastExpr) {
        let dst = self.next_slot();
        self.ops.push(FastOp::Eval(dst, expr));
        self.push_slot(kind, dst);
    }

    fn take_expr(&mut self, operand: FastOperand) -> FastExpr {
        let dst = self.next_slot();
        if matches!(operand, FastOperand::Slot(src) if src == dst)
            && let Some(FastOp::Eval(last, expr)) = self.ops.last()
            && *last == dst
        {
            let expr = *expr;
            self.ops.pop();
            return expr;
        }
        FastExpr::Value(operand)
    }

    fn spill(&mut self, overwritten: Option<usize>) {
        for (i, value) in self.stack.iter_mut().enumerate() {
            let dst = self.locals.len() + i;
            let copy = match (overwritten, value.operand) {
                (Some(local), FastOperand::Slot(src)) => src == local,
                (None, FastOperand::Slot(src)) => src != dst,
                (None, FastOperand::Immediate(_)) => true,
                (Some(_), FastOperand::Immediate(_)) => false,
            };
            if copy {
                self.ops.push(FastOp::Eval(dst, FastExpr::Value(value.operand)));
                value.operand = FastOperand::Slot(dst);
                self.slots = self.slots.max(dst + 1);
            }
        }
    }

    fn lower(
        &mut self,
        m: &BytecodeModule,
        fi: usize,
        sig: &ScalarSignature,
        loads: &[u8],
        code: &[Op],
    ) -> Option<()> {
        use ScalarKind::{Bool, Int};

        for op in code {
            match op {
                Op::PushInt(n) => self.push(Int, FastOperand::Immediate(*n)),
                Op::PushTypedInt(n, NumKind::I64) => self.push(Int, FastOperand::Immediate(*n as i64)),
                Op::PushBool(b) => self.push(Bool, FastOperand::Immediate(i64::from(*b))),
                Op::Load(slot) => self.push((*self.locals.get(*slot)?)?, FastOperand::Slot(*slot)),
                Op::Store(slot) => {
                    let value = self.stack.pop()?;
                    let expr = self.take_expr(value.operand);
                    self.spill(Some(*slot));
                    let dst = self.next_slot();
                    let source = match expr {
                        FastExpr::Value(FastOperand::Slot(src)) if src == dst => Some(src),
                        FastExpr::Value(FastOperand::Slot(src))
                            if loads.get(src) == Some(&1)
                                && self.stack.iter().all(|value| !matches!(value.operand, FastOperand::Slot(slot) if slot == src)) => Some(src),
                        _ => None,
                    };
                    if let Some(FastOp::Eval(out, _) | FastOp::CallOne(_, _, out) | FastOp::CallOneAdjusted(_, _, out) | FastOp::Call(_, _, out)) = self.ops.last_mut()
                        && source == Some(*out)
                    {
                        *out = *slot;
                    } else {
                        self.ops.push(FastOp::Eval(*slot, expr));
                    }
                    *self.locals.get_mut(*slot)? = Some(value.kind);
                }
                Op::Dup => {
                    let value = *self.stack.last()?;
                    self.push_expr(value.kind, FastExpr::Value(value.operand));
                }
                Op::Pop => { self.stack.pop()?; }
                Op::Neg | Op::Not => {
                    let value = self.stack.pop()?;
                    let expr = match (op, value.kind) {
                        (Op::Neg, Int) => FastExpr::Neg(value.operand),
                        (Op::Not, Bool) => FastExpr::Not(value.operand),
                        _ => return None,
                    };
                    self.push_expr(value.kind, expr);
                }
                Op::Call(callee, argc) => {
                    let sig = &m.scalar_chunk(*callee)?.signature;
                    let (rest, args) = self.stack.split_at_checked(self.stack.len().checked_sub(*argc)?)?;
                    if !args.iter().map(|arg| arg.kind).eq(sig.params.iter().copied()) {
                        return None;
                    }
                    let dst = self.locals.len() + rest.len();
                    let callee = (*callee != fi).then_some(*callee);
                    if let [arg] = args {
                        let operand = arg.operand;
                        self.stack.pop();
                        let expr = self.take_expr(operand);
                        self.ops.push(if let Some(adjustment) = FastAdjustment::from_expr(expr) {
                            FastOp::CallOneAdjusted(callee, adjustment, dst)
                        } else {
                            FastOp::CallOne(callee, expr, dst)
                        });
                    } else {
                        let args = args.iter().map(|arg| arg.operand).collect();
                        self.stack.truncate(rest.len());
                        self.ops.push(FastOp::Call(callee, args, dst));
                    }
                    self.push_slot(sig.ret, dst);
                }
                Op::Jump(target) => {
                    self.spill(None);
                    self.ops.push(FastOp::Jump(*target));
                }
                Op::JumpIfFalse(target) => {
                    let cond = self.stack.pop()?;
                    if cond.kind != Bool {
                        return None;
                    }
                    let expr = self.take_expr(cond.operand);
                    self.spill(None);
                    self.ops.push(FastOp::Branch(expr, *target));
                }
                Op::Ret => {
                    let value = self.stack.pop()?;
                    if value.kind != sig.ret {
                        return None;
                    }
                    let expr = self.take_expr(value.operand);
                    self.ops.push(FastOp::Return(expr));
                }
                op => {
                    let op = FastBinaryOp::from_op(op)?;
                    let b = self.stack.pop()?;
                    let a = self.stack.pop()?;
                    self.push_expr(op.result(a.kind, b.kind)?, FastExpr::Binary(op, a.operand, b.operand));
                }
            }
        }
        Some(())
    }
}

impl FastFunc {
    fn lower(m: &BytecodeModule, fi: usize) -> Option<Self> {
        let chunk = &m.chunks[fi];
        let sig = &m.scalar_chunk(fi)?.signature;
        let len = chunk.code.len();
        let mut starts = vec![0, len];
        let mut loads = vec![0u8; chunk.locals];
        for (ip, op) in chunk.code.iter().enumerate() {
            match *op {
                Op::Jump(target) | Op::JumpIfFalse(target) => {
                    if target > len {
                        return None;
                    }
                    starts.extend([ip + 1, target]);
                }
                Op::Ret => starts.push(ip + 1),
                Op::Load(slot) => {
                    let count = loads.get_mut(slot)?;
                    *count = count.saturating_add(1);
                }
                _ => {}
            }
        }
        starts.sort_unstable();
        starts.dedup();
        let mut blocks: Vec<_> = (0..starts.len()).map(|_| None).collect();
        let mut states: Vec<_> = (0..starts.len()).map(|_| None).collect();
        let mut locals = vec![None; chunk.locals];
        for (local, &kind) in locals.iter_mut().zip(&sig.params) {
            *local = Some(kind);
        }
        states[0] = Some(FastState { locals, stack: Vec::new() });
        let mut pending = vec![0];
        let mut slots = chunk.locals;

        while let Some(index) = pending.pop() {
            let start = starts[index];
            let end = *starts.get(index + 1)?;
            let mut block = FastBlock::new(states[index].as_ref()?);
            block.lower(m, fi, sig, &loads, &chunk.code[start..end])?;

            let targets = match chunk.code[end - 1] {
                Op::Jump(target) => [Some(target), None],
                Op::JumpIfFalse(target) => [Some(target), Some(end)],
                Op::Ret => [None, None],
                _ => {
                    block.spill(None);
                    [Some(end), None]
                }
            };
            for target in targets.into_iter().flatten() {
                let target = starts.binary_search(&target).ok()?;
                let stack = block.stack.iter().map(|value| value.kind);
                if let Some(state) = &mut states[target] {
                    if !stack.eq(state.stack.iter().copied()) {
                        return None;
                    }
                    let mut changed = false;
                    for (before, &incoming) in state.locals.iter_mut().zip(&block.locals) {
                        if before.is_some() && *before != incoming {
                            *before = None;
                            changed = true;
                        }
                    }
                    if changed {
                        pending.push(target);
                    }
                } else {
                    states[target] = Some(FastState {
                        locals: block.locals.clone(),
                        stack: stack.collect(),
                    });
                    pending.push(target);
                }
            }
            slots = slots.max(block.slots);
            blocks[index] = Some(block.ops);
        }

        for index in 0..blocks.len() - 1 {
            let (Some(header), Some(body)) = (&blocks[index], &blocks[index + 1]) else {
                continue;
            };
            if let ([FastOp::Branch(cond, target)], [FastOp::Return(FastExpr::Value(value))]) =
                (header.as_slice(), body.as_slice())
            {
                blocks[index] = Some(vec![FastOp::GuardReturn(*cond, *value, *target)]);
            } else if let Some(counted) = FastLoop::from_blocks(header, body, starts[index], chunk.locals) {
                blocks[index] = Some(vec![FastOp::CountedLoop(Box::new(counted))]);
            }
        }

        let mut offset = 0;
        let offsets: Vec<_> = blocks.iter().map(|block| {
            let here = offset;
            offset += block.as_ref().map_or(0, Vec::len);
            here
        }).collect();
        let mut code = Vec::with_capacity(offset);
        for mut op in blocks.into_iter().flatten().flatten() {
            let target = match &mut op {
                FastOp::Jump(target) | FastOp::Branch(_, target) | FastOp::GuardReturn(_, _, target) => Some(target),
                FastOp::CountedLoop(counted) => Some(&mut counted.exit),
                _ => None,
            };
            if let Some(target) = target {
                *target = offsets[starts.binary_search(target).ok()?];
            }
            code.push(op);
        }
        Some(Self { code, slots, max_frame_slots: OnceLock::new() })
    }

    fn get(m: &BytecodeModule, fi: usize) -> Option<&Self> {
        m.scalar_chunk(fi)?.fast.get_or_init(|| Self::lower(m, fi)).as_ref()
    }

    fn max_frame_slots(&self, m: &BytecodeModule, fi: usize) -> Option<usize> {
        *self.max_frame_slots.get_or_init(|| {
            let mut slots = self.slots;
            let mut visited = HashSet::from([fi]);
            let mut pending = vec![self];
            while let Some(func) = pending.pop() {
                slots = slots.max(func.slots);
                for op in &func.code {
                    if let FastOp::CallOne(Some(callee), _, _)
                        | FastOp::CallOneAdjusted(Some(callee), _, _)
                        | FastOp::Call(Some(callee), _, _) = op
                        && visited.insert(*callee)
                    {
                        pending.push(Self::get(m, *callee)?);
                    }
                }
            }
            Some(slots)
        })
    }

    #[inline]
    fn callee<'a>(&'a self, m: &'a BytecodeModule, fi: Option<usize>) -> &'a Self {
        match fi {
            Some(fi) => m.scalar_chunk(fi).and_then(|chunk| chunk.fast.get()).and_then(Option::as_ref).expect("verified scalar callee"),
            None => self,
        }
    }

    fn run(&self, m: &BytecodeModule, depth: usize, frames: &mut [i64]) -> Result<i64, &'static str> {
        let (frame, children) = frames.split_at_mut(self.slots);
        let mut ip = 0;
        loop {
            match &self.code[ip] {
                FastOp::Eval(dst, expr) => frame[*dst] = expr.eval(frame)?,
                FastOp::Jump(target) => {
                    ip = *target;
                    continue;
                }
                FastOp::Branch(cond, target) => {
                    if cond.eval(frame)? == 0 {
                        ip = *target;
                        continue;
                    }
                }
                FastOp::GuardReturn(cond, value, target) => {
                    if cond.eval(frame)? != 0 {
                        return Ok(value.read(frame));
                    }
                    ip = *target;
                    continue;
                }
                FastOp::CountedLoop(counted) => {
                    counted.run(frame)?;
                    ip = counted.exit;
                    continue;
                }
                FastOp::CallOne(callee, arg, dst) => {
                    let arg = arg.eval(frame)?;
                    if depth == 1 {
                        return Err("VM call depth exceeded");
                    }
                    children[0] = arg;
                    frame[*dst] = self.callee(m, *callee).run(m, depth - 1, children)?;
                }
                FastOp::CallOneAdjusted(callee, adjustment, dst) => {
                    let arg = adjustment.eval(frame)?;
                    if depth == 1 {
                        return Err("VM call depth exceeded");
                    }
                    children[0] = arg;
                    frame[*dst] = self.callee(m, *callee).run(m, depth - 1, children)?;
                }
                FastOp::Call(callee, args, dst) => {
                    if depth == 1 {
                        return Err("VM call depth exceeded");
                    }
                    for (slot, arg) in children.iter_mut().zip(args) {
                        *slot = arg.read(frame);
                    }
                    frame[*dst] = self.callee(m, *callee).run(m, depth - 1, children)?;
                }
                FastOp::Return(expr) => return expr.eval(frame),
            }
            ip += 1;
        }
    }
}

pub struct CompiledTest {
    pub name: String,
    pub chunk_idx: usize,
    pub fake_clock_ms: Option<i64>,
}

pub struct CompiledFuzzParam {
    pub name: String,
    pub ty: Type,
    pub range: Option<(i64, i64)>,
}

pub struct CompiledFuzz {
    pub name: String,
    pub chunk_idx: usize,
    pub params: Vec<CompiledFuzzParam>,
}

#[derive(Debug, Clone)]
pub struct VmJsonField {
    pub ty: Type,
    pub wire_name: String,
    pub default: Option<MirJsonDefault>,
}

pub struct BytecodeModule {
    program_stdio: bool,
    scalar_chunks: Vec<Option<ScalarChunk>>,
    pub chunks: Vec<Chunk>,
    pub func_index: HashMap<String, usize>,
    pub tests: Vec<CompiledTest>,
    pub fuzzes: Vec<CompiledFuzz>,
    pub enum_variants: Vec<Vec<String>>,
    pub json_structs: HashMap<String, Vec<VmJsonField>>,
    pub json_struct_invs: HashMap<String, usize>,
    pub json_enums: HashMap<String, (usize, Vec<String>)>,
    arena_layouts: Vec<Arc<lexical_arena::Layout>>,
}

impl BytecodeModule {
    fn scalar_chunk(&self, fi: usize) -> Option<&ScalarChunk> {
        self.scalar_chunks.get(fi)?.as_ref()
    }
}

pub enum StepOutcome {
    Done(Arc<ScopeState>),
    Yield(GreenTask),
    Suspended,
}

fn num_kind_from_type(ty: &Type) -> Option<NumKind> {
    match ty {
        Type::I8 => Some(NumKind::I8),
        Type::I16 => Some(NumKind::I16),
        Type::I32 => Some(NumKind::I32),
        Type::I64 => Some(NumKind::I64),
        Type::U8 => Some(NumKind::U8),
        Type::U16 => Some(NumKind::U16),
        Type::U32 => Some(NumKind::U32),
        Type::U64 => Some(NumKind::U64),
        Type::F32 => Some(NumKind::F32),
        Type::F64 => Some(NumKind::F64),
        _ => None,
    }
}

pub fn compile_vm(mir: &MirProgram) -> BytecodeModule {
    let json_structs: HashMap<String, Vec<VmJsonField>> = mir
        .structs
        .iter()
        .map(|s| {
            let fs = s
                .fields
                .iter()
                .enumerate()
                .map(|(i, (fname, fty))| {
                    let (wire_name, default) = match s.field_json.get(i) {
                        Some(fj) => (fj.wire_name.clone(), fj.default.clone()),
                        None => (fname.clone(), None),
                    };
                    VmJsonField {
                        ty: fty.clone(),
                        wire_name,
                        default,
                    }
                })
                .collect();
            (s.name.clone(), fs)
        })
        .collect();
    let json_enums: HashMap<String, (usize, Vec<String>)> = mir
        .enums
        .iter()
        .enumerate()
        .map(|(ei, e)| {
            let names = (0..e.variants.len()).map(|vi| e.json_variant_name(vi)).collect();
            (e.name.clone(), (ei, names))
        })
        .collect();
    let enum_variants: Vec<Vec<String>> = mir
        .enums
        .iter()
        .map(|e| e.variants.iter().map(|(v, _)| v.clone()).collect())
        .collect();
    let func_index: HashMap<String, usize> = mir
        .funcs
        .iter()
        .enumerate()
        .map(|(i, f)| (f.name.clone(), i))
        .collect();
    let json_struct_invs: HashMap<String, usize> = mir
        .structs
        .iter()
        .filter_map(|s| {
            let inv_name = s.json_inv_fn.as_deref()?;
            let &fi = func_index.get(inv_name)?;
            Some((s.name.clone(), fi))
        })
        .collect();
    let mut chunks = Vec::new();
    let mut scalar_chunks = Vec::with_capacity(mir.funcs.len());
    let mut extra_chunks = Vec::new();
    let mut arena_layouts = Vec::new();
    let base_count = mir.funcs.len() + mir.tests.len() + mir.fuzzes.len();

    for f in &mir.funcs {
        let mut c = MirCompiler {
            mir,
            func_index: &func_index,
            next_local: f.locals.len(),
            code: Vec::new(),
            extra_chunks: &mut extra_chunks,
            arena_layouts: &mut arena_layouts,
            base_count,
            loop_stack: Vec::new(),
        };
        if let Some(ref c_name) = f.extern_c {
            c.code.push(Op::ExternUnsupported(c_name.clone()));
        } else {
            c.compile_stmts(&f.body);
        }
        if !matches!(c.code.last(), Some(Op::Ret)) {
            c.code.push(Op::PushInt(0));
            c.code.push(Op::Ret);
        }
        let mut_params: Vec<usize> = f.params.iter().filter(|p| p.is_mut).map(|p| p.local).collect();
        chunks.push(Chunk {
            name: f.name.clone(),
            params: f.params.len(),
            locals: c.next_local,
            mut_params,
            code: c.code,
            local_tys: f.locals.iter().map(|l| l.ty.clone()).collect(),
            loops: OnceLock::new(),
        });
        scalar_chunks.push(ScalarSignature::from_func(f).map(|signature| ScalarChunk {
            signature,
            fast: OnceLock::new(),
        }));
    }

    let mut tests = Vec::new();
    for t in &mir.tests {
        let mut c = MirCompiler {
            mir,
            func_index: &func_index,
            next_local: t.locals.len(),
            code: Vec::new(),
            extra_chunks: &mut extra_chunks,
            arena_layouts: &mut arena_layouts,
            base_count,
            loop_stack: Vec::new(),
        };
        c.compile_stmts(&t.body);
        if !matches!(c.code.last(), Some(Op::Ret)) {
            c.code.push(Op::PushInt(0));
            c.code.push(Op::Ret);
        }
        let chunk_idx = chunks.len();
        chunks.push(Chunk {
            name: format!("test \"{}\"", t.name),
            params: 0,
            locals: c.next_local,
            mut_params: Vec::new(),
            code: c.code,
            local_tys: t.locals.iter().map(|l| l.ty.clone()).collect(),
            loops: OnceLock::new(),
        });
        tests.push(CompiledTest {
            name: t.name.clone(),
            chunk_idx,
            fake_clock_ms: t.fake_clock_ms,
        });
    }

    let mut fuzzes = Vec::new();
    for fz in &mir.fuzzes {
        let mut c = MirCompiler {
            mir,
            func_index: &func_index,
            next_local: fz.locals.len(),
            code: Vec::new(),
            extra_chunks: &mut extra_chunks,
            arena_layouts: &mut arena_layouts,
            base_count,
            loop_stack: Vec::new(),
        };
        c.compile_stmts(&fz.body);
        if !matches!(c.code.last(), Some(Op::Ret)) {
            c.code.push(Op::PushInt(0));
            c.code.push(Op::Ret);
        }
        let chunk_idx = chunks.len();
        chunks.push(Chunk {
            name: format!("fuzz \"{}\"", fz.name),
            params: fz.params.len(),
            locals: c.next_local,
            mut_params: Vec::new(),
            code: c.code,
            local_tys: fz.locals.iter().map(|l| l.ty.clone()).collect(),
            loops: OnceLock::new(),
        });
        fuzzes.push(CompiledFuzz {
            name: fz.name.clone(),
            chunk_idx,
            params: fz
                .params
                .iter()
                .map(|p| CompiledFuzzParam {
                    name: p.name.clone(),
                    ty: p.ty.clone(),
                    range: p.range,
                })
                .collect(),
        });
    }

    chunks.extend(extra_chunks);

    BytecodeModule {
        program_stdio: false,
        scalar_chunks,
        chunks,
        func_index,
        tests,
        fuzzes,
        enum_variants,
        json_structs,
        json_struct_invs,
        json_enums,
        arena_layouts,
    }
}

pub fn compile_vm_sandbox(mir: &MirProgram) -> BytecodeModule {
    compile_vm(mir)
}

struct LoopPatch {
    break_jumps: Vec<usize>,
    continue_jumps: Vec<usize>,
}

struct MirCompiler<'a> {
    mir: &'a MirProgram,
    func_index: &'a HashMap<String, usize>,
    next_local: usize,
    code: Vec<Op>,
    extra_chunks: &'a mut Vec<Chunk>,
    arena_layouts: &'a mut Vec<Arc<lexical_arena::Layout>>,
    base_count: usize,
    loop_stack: Vec<LoopPatch>,
}

impl<'a> MirCompiler<'a> {
    fn alloc_temp(&mut self) -> usize {
        let slot = self.next_local;
        self.next_local += 1;
        slot
    }

    fn emit_place_load(&mut self, place: &MirPlace) {
        match place {
            MirPlace::Local(slot) => self.code.push(Op::Load(*slot)),
            MirPlace::Field(base, fidx, _) => {
                self.emit_place_load(base);
                self.code.push(Op::GetField(*fidx));
            }
            MirPlace::Index(base, idx, _, _) => {
                self.emit_place_load(base);
                self.compile_expr(idx);
                self.code.push(Op::Index);
            }
        }
    }

    fn emit_place_store(&mut self, place: &MirPlace) {
        match place {
            MirPlace::Local(slot) => self.code.push(Op::Store(*slot)),
            MirPlace::Field(base, fidx, _) => {
                self.emit_place_load(base);
                self.code.push(Op::SetField(*fidx));
                self.emit_place_store(base);
            }
            MirPlace::Index(base, idx, _, _) => {
                let tmp = self.alloc_temp();
                self.code.push(Op::Store(tmp));
                self.emit_place_load(base);
                self.compile_expr(idx);
                self.code.push(Op::Load(tmp));
                self.code.push(Op::IndexReplace);
                self.emit_place_store(base);
            }
        }
    }

    fn compile_stmts(&mut self, stmts: &[MirStmt]) {
        for s in stmts {
            match s {
                MirStmt::Assign { dst, expr, .. } => {
                    self.compile_expr(expr);
                    self.code.push(Op::Store(*dst));
                }
                MirStmt::PlaceSet { place, val } => {
                    self.compile_expr(val);
                    self.emit_place_store(place);
                }
                MirStmt::SliceSet { slice, idx, val, .. } => {
                    self.compile_expr(slice);
                    self.compile_expr(idx);
                    self.compile_expr(val);
                    self.code.push(Op::IndexSet);
                }
                MirStmt::If { cond, then_body, else_body } => {
                    self.compile_expr(cond);
                    let j_false = self.code.len();
                    self.code.push(Op::JumpIfFalse(0));
                    self.compile_stmts(then_body);
                    if else_body.is_empty() {
                        let end = self.code.len();
                        self.code[j_false] = Op::JumpIfFalse(end);
                    } else {
                        let j_end = self.code.len();
                        self.code.push(Op::Jump(0));
                        let else_start = self.code.len();
                        self.code[j_false] = Op::JumpIfFalse(else_start);
                        self.compile_stmts(else_body);
                        let end = self.code.len();
                        self.code[j_end] = Op::Jump(end);
                    }
                }
                MirStmt::While { cond, step, body } => {
                    let loop_start = self.code.len();
                    self.compile_expr(cond);
                    let j_exit = self.code.len();
                    self.code.push(Op::JumpIfFalse(0));
                    self.loop_stack.push(LoopPatch {
                        break_jumps: Vec::new(),
                        continue_jumps: Vec::new(),
                    });
                    self.compile_stmts(body);
                    let patches = self.loop_stack.pop().unwrap();
                    let step_start = self.code.len();
                    for jc in patches.continue_jumps {
                        self.code[jc] = Op::Jump(step_start);
                    }
                    self.compile_stmts(step);
                    self.code.push(Op::Jump(loop_start));
                    let end = self.code.len();
                    self.code[j_exit] = Op::JumpIfFalse(end);
                    for jb in patches.break_jumps {
                        self.code[jb] = Op::Jump(end);
                    }
                }
                MirStmt::Break { unwind_arenas, unwind_scopes, unwind_locks } => {
                    for &slot in unwind_locks {
                        self.code.push(Op::MutexUnlock(slot));
                    }
                    for _ in 0..*unwind_scopes {
                        self.code.push(Op::ScopeExit);
                    }
                    for _ in 0..*unwind_arenas {
                        self.code.push(Op::ArenaExit);
                    }
                    let j = self.code.len();
                    self.code.push(Op::Jump(0));
                    if let Some(top) = self.loop_stack.last_mut() {
                        top.break_jumps.push(j);
                    }
                }
                MirStmt::Continue { unwind_arenas, unwind_scopes, unwind_locks } => {
                    for &slot in unwind_locks {
                        self.code.push(Op::MutexUnlock(slot));
                    }
                    for _ in 0..*unwind_scopes {
                        self.code.push(Op::ScopeExit);
                    }
                    for _ in 0..*unwind_arenas {
                        self.code.push(Op::ArenaExit);
                    }
                    let j = self.code.len();
                    self.code.push(Op::Jump(0));
                    if let Some(top) = self.loop_stack.last_mut() {
                        top.continue_jumps.push(j);
                    }
                }
                MirStmt::Match { scrutinee, arms } => {
                    self.compile_expr(scrutinee);
                    let scrut_slot = self.alloc_temp();
                    self.code.push(Op::Store(scrut_slot));
                    let mut end_jumps = Vec::new();
                    for arm in arms {
                        let mut fail_jump = None;
                        match &arm.pattern {
                            MirPattern::Wildcard => {}
                            MirPattern::Int(n) => {
                                self.code.push(Op::Load(scrut_slot));
                                let j = self.code.len();
                                self.code.push(Op::CheckInt(*n as i64, 0));
                                fail_jump = Some(j);
                            }
                            MirPattern::Bool(b) => {
                                self.code.push(Op::Load(scrut_slot));
                                let j = self.code.len();
                                self.code.push(Op::CheckBool(*b, 0));
                                fail_jump = Some(j);
                            }
                            MirPattern::Ok(bind) => {
                                self.code.push(Op::Load(scrut_slot));
                                let j = self.code.len();
                                self.code.push(Op::CheckOk(0));
                                fail_jump = Some(j);
                                if let Some(slot) = bind {
                                    self.code.push(Op::Load(scrut_slot));
                                    self.code.push(Op::UnwrapPayload);
                                    self.code.push(Op::Store(*slot));
                                }
                            }
                            MirPattern::Err(bind) => {
                                self.code.push(Op::Load(scrut_slot));
                                let j = self.code.len();
                                self.code.push(Op::CheckErr(0));
                                fail_jump = Some(j);
                                if let Some(slot) = bind {
                                    self.code.push(Op::Load(scrut_slot));
                                    self.code.push(Op::UnwrapPayload);
                                    self.code.push(Op::Store(*slot));
                                }
                            }
                            MirPattern::Some(bind) => {
                                self.code.push(Op::Load(scrut_slot));
                                let j = self.code.len();
                                self.code.push(Op::CheckSome(0));
                                fail_jump = Some(j);
                                if let Some(slot) = bind {
                                    self.code.push(Op::Load(scrut_slot));
                                    self.code.push(Op::UnwrapPayload);
                                    self.code.push(Op::Store(*slot));
                                }
                            }
                            MirPattern::None => {
                                self.code.push(Op::Load(scrut_slot));
                                let j = self.code.len();
                                self.code.push(Op::CheckNone(0));
                                fail_jump = Some(j);
                            }
                            MirPattern::EnumVariant { enum_idx, variant_idx, binds } => {
                                self.code.push(Op::Load(scrut_slot));
                                let j = self.code.len();
                                self.code.push(Op::CheckVariant(*enum_idx, *variant_idx, 0));
                                fail_jump = Some(j);
                                for (bi, slot) in binds.iter().enumerate() {
                                    self.code.push(Op::Load(scrut_slot));
                                    self.code.push(Op::ExtractVariantField(bi));
                                    self.code.push(Op::Store(*slot));
                                }
                            }
                        }
                        self.compile_stmts(&arm.body);
                        let je = self.code.len();
                        self.code.push(Op::Jump(0));
                        end_jumps.push(je);
                        if let Some(j) = fail_jump {
                            let next_arm = self.code.len();
                            match &mut self.code[j] {
                                Op::CheckInt(_, target)
                                | Op::CheckBool(_, target)
                                | Op::CheckVariant(_, _, target)
                                | Op::CheckOk(target)
                                | Op::CheckErr(target)
                                | Op::CheckSome(target)
                                | Op::CheckNone(target) => *target = next_arm,
                                _ => {}
                            }
                        }
                    }
                    let end = self.code.len();
                    for je in end_jumps {
                        self.code[je] = Op::Jump(end);
                    }
                }
                MirStmt::ArenaScope { body } => {
                    self.code.push(Op::ArenaEnter);
                    self.compile_stmts(body);
                    self.code.push(Op::ArenaExit);
                }
                MirStmt::TaskScope { body } => {
                    self.code.push(Op::ScopeEnter);
                    self.compile_stmts(body);
                    self.code.push(Op::ScopeExit);
                }
                MirStmt::LockScope { mutex, binding, body, .. } => {
                    self.compile_expr(mutex);
                    self.code.push(Op::MutexLock(*binding));
                    self.compile_stmts(body);
                    self.code.push(Op::MutexUnlock(*binding));
                }
                MirStmt::Spawn { func, args } => {
                    for a in args {
                        self.compile_expr(a);
                    }
                    let fi = self.func_index[func];
                    self.code.push(Op::Spawn(fi, args.len()));
                }
                MirStmt::Assert { cond, line, text } => {
                    self.compile_expr(cond);
                    self.code.push(Op::Assert(*line, text.clone()));
                }
                MirStmt::Return { val, unwind_arenas, unwind_scopes, unwind_locks } => {
                    match val {
                        Some(e) => self.compile_expr(e),
                        None => self.code.push(Op::PushInt(0)),
                    }
                    for &slot in unwind_locks {
                        self.code.push(Op::MutexUnlock(slot));
                    }
                    for _ in 0..*unwind_arenas {
                        self.code.push(Op::ArenaExit);
                    }
                    for _ in 0..*unwind_scopes {
                        self.code.push(Op::ScopeExit);
                    }
                    self.code.push(Op::Ret);
                }
                MirStmt::Expr(e) => {
                    self.compile_expr(e);
                    self.code.push(Op::Pop);
                }
            }
        }
    }

    fn compile_expr(&mut self, expr: &MirExpr) {
        match &expr.kind {
            MirExprKind::ConstInt(n) => {
                let nk = num_kind_from_type(&expr.ty).unwrap_or(NumKind::I64);
                if nk == NumKind::I64 {
                    self.code.push(Op::PushInt(*n as i64));
                } else {
                    self.code.push(Op::PushTypedInt(*n, nk));
                }
            }
            MirExprKind::ConstFloat(x) => {
                if expr.ty == Type::F32 {
                    self.code.push(Op::PushF32(*x as f32));
                } else {
                    self.code.push(Op::PushFloat(*x));
                }
            }
            MirExprKind::ConstBool(b) => self.code.push(Op::PushBool(*b)),
            MirExprKind::Zero => self.code.push(Op::PushInt(0)),
            MirExprKind::ConstStr(s) => self.code.push(Op::PushStr(s.as_str().into())),
            MirExprKind::Local(slot) => self.code.push(Op::Load(*slot)),
            MirExprKind::BinOp { op: BinOp::And, lhs, rhs, .. } => {
                self.compile_expr(lhs);
                self.code.push(Op::Dup);
                let j_end = self.code.len();
                self.code.push(Op::JumpIfFalse(0));
                self.code.push(Op::Pop);
                self.compile_expr(rhs);
                let end = self.code.len();
                self.code[j_end] = Op::JumpIfFalse(end);
            }
            MirExprKind::BinOp { op: op @ (BinOp::Or | BinOp::Implies), lhs, rhs, .. } => {
                self.compile_expr(lhs);
                if *op == BinOp::Implies {
                    self.code.push(Op::Not);
                }
                self.code.push(Op::Dup);
                self.code.push(Op::Not);
                let j_end = self.code.len();
                self.code.push(Op::JumpIfFalse(0));
                self.code.push(Op::Pop);
                self.compile_expr(rhs);
                let end = self.code.len();
                self.code[j_end] = Op::JumpIfFalse(end);
            }
            MirExprKind::BinOp { op, lhs, rhs, .. } => {
                self.compile_expr(lhs);
                self.compile_expr(rhs);
                if *op == BinOp::Add && expr.ty == Type::Str {
                    self.code.push(Op::StrConcat);
                } else {
                    self.code.push(match op {
                        BinOp::Add => Op::Add,
                        BinOp::Sub => Op::Sub,
                        BinOp::Mul => Op::Mul,
                        BinOp::Div => Op::Div,
                        BinOp::Mod => Op::Mod,
                        BinOp::BitAnd => Op::BitAnd,
                        BinOp::BitOr => Op::BitOr,
                        BinOp::BitXor => Op::BitXor,
                        BinOp::Shl => Op::Shl,
                        BinOp::Shr => Op::Shr,
                        BinOp::Eq => Op::Eq,
                        BinOp::Ne => Op::Ne,
                        BinOp::Lt => Op::Lt,
                        BinOp::Le => Op::Le,
                        BinOp::Gt => Op::Gt,
                        BinOp::Ge => Op::Ge,
                        BinOp::And | BinOp::Or | BinOp::Implies => unreachable!(),
                    });
                }
            }
            MirExprKind::UnaryOp { op, expr: inner } => {
                self.compile_expr(inner);
                self.code.push(match op {
                    UnOp::Neg => Op::Neg,
                    UnOp::Not => Op::Not,
                });
            }
            MirExprKind::Cast { expr: inner, to } => {
                self.compile_expr(inner);
                if let Some(nk) = num_kind_from_type(to) {
                    self.code.push(Op::Cast(nk));
                }
            }
            MirExprKind::Call { func, args } => {
                if crate::mir_opt::stage_call_values(args) {
                    let mut temps = Vec::new();
                    for arg in args.iter().filter(|a| a.mut_place.is_none()) {
                        self.compile_expr(&arg.expr);
                        let slot = self.alloc_temp();
                        self.code.push(Op::Store(slot));
                        temps.push(slot);
                    }
                    let mut temps = temps.into_iter();
                    for arg in args {
                        if let Some(place) = &arg.mut_place {
                            self.emit_place_load(place);
                        } else if let Some(slot) = temps.next() {
                            self.code.push(Op::Load(slot));
                        }
                    }
                } else {
                    for a in args {
                        self.compile_expr(&a.expr);
                    }
                }
                let fi = self.func_index[func];
                self.code.push(Op::Call(fi, args.len()));
                let mut writebacks = Vec::new();
                for arg in args.iter().rev() {
                    if let Some(place) = &arg.mut_place {
                        let slot = self.alloc_temp();
                        self.code.push(Op::Store(slot));
                        writebacks.push((place, slot));
                    }
                }
                for (place, slot) in writebacks.into_iter().rev() {
                    self.code.push(Op::Load(slot));
                    self.emit_place_store(place);
                }
            }
            MirExprKind::SliceAlloc { len, init, elem_ty } => {
                self.compile_expr(len);
                self.compile_expr(init);
                self.code.push(Op::ArenaSlice(elem_ty.elem_byte_size()));
            }
            MirExprKind::SliceLen { slice } => {
                self.compile_expr(slice);
                self.code.push(Op::Len);
            }
            MirExprKind::SliceGet { slice, idx, .. } => {
                self.compile_expr(slice);
                self.compile_expr(idx);
                self.code.push(Op::Index);
            }
            MirExprKind::PoolNew { cap, elem_ty } => {
                self.compile_expr(cap);
                self.code.push(Op::PoolNew(elem_ty.elem_byte_size()));
            }
            MirExprKind::PoolInsert { pool, val } => {
                self.compile_expr(pool);
                self.compile_expr(val);
                self.code.push(Op::PoolInsert);
            }
            MirExprKind::PoolGet { pool, id } => {
                self.compile_expr(pool);
                self.compile_expr(id);
                self.code.push(Op::PoolGet);
            }
            MirExprKind::PoolSet { pool, id, val } => {
                self.compile_expr(pool);
                self.compile_expr(id);
                self.compile_expr(val);
                self.code.push(Op::PoolSet);
            }
            MirExprKind::PoolRemove { pool, id } => {
                self.compile_expr(pool);
                self.compile_expr(id);
                self.code.push(Op::PoolRemove);
            }
            MirExprKind::PoolLen { pool } => {
                self.compile_expr(pool);
                self.code.push(Op::PoolLen);
            }
            MirExprKind::PoolCap { pool } => {
                self.compile_expr(pool);
                self.code.push(Op::PoolCap);
            }
            MirExprKind::IdIndex { id } => {
                self.compile_expr(id);
                self.code.push(Op::IdIndex);
            }
            MirExprKind::IdGen { id } => {
                self.compile_expr(id);
                self.code.push(Op::IdGen);
            }
            MirExprKind::FieldGet { base, field_idx, .. } => {
                self.compile_expr(base);
                if let Type::ArenaRef(ty) = &base.ty {
                    let layout = lexical_arena::Layout::new(ty, self.mir);
                    let (offset, field) = layout.into_field(*field_idx);
                    self.code.push(Op::GetArenaField(Arc::new(field), offset));
                } else {
                    self.code.push(Op::GetField(*field_idx));
                }
            }
            MirExprKind::Construct { fields, .. } => {
                for f in fields {
                    self.compile_expr(f);
                }
                self.code.push(Op::MakeStruct(fields.len()));
            }
            MirExprKind::ConstructEnum { enum_idx, variant_idx, fields } => {
                for f in fields {
                    self.compile_expr(f);
                }
                self.code.push(Op::MakeEnum(*enum_idx, *variant_idx, fields.len()));
            }
            MirExprKind::ConstructWrapper { kind, payload } => {
                if let Some(p) = payload {
                    self.compile_expr(p);
                } else if *kind == WrapperKind::Ok {
                    self.code.push(Op::PushVoid);
                }
                self.code.push(match kind {
                    WrapperKind::Ok => Op::MakeOk,
                    WrapperKind::Err => Op::MakeErr,
                    WrapperKind::Some => Op::MakeSome,
                    WrapperKind::None => Op::MakeNone,
                });
            }
            MirExprKind::ListLit(items) => {
                for it in items {
                    self.compile_expr(it);
                }
                self.code.push(if matches!(expr.ty, Type::Array(..)) {
                    Op::MakeArray(items.len())
                } else if matches!(&expr.ty, Type::List(inner) if matches!(inner.as_ref(), Type::Bool)) {
                    Op::MakeBoolList(items.len())
                } else {
                    Op::MakeList(items.len())
                });
            }
            MirExprKind::MapLit(entries) => {
                for (k, v) in entries {
                    self.compile_expr(k);
                    self.compile_expr(v);
                }
                self.code.push(Op::MakeMap(entries.len()));
            }
            MirExprKind::Interp(parts) => {
                if parts.is_empty() {
                    self.code.push(Op::PushStr("".into()));
                } else {
                    for (idx, p) in parts.iter().enumerate() {
                        self.compile_expr(p);
                        if p.ty != Type::Str {
                            self.code.push(Op::ToStr);
                        }
                        if idx > 0 {
                            self.code.push(Op::StrConcat);
                        }
                    }
                }
            }
            MirExprKind::FnRef(name) => {
                let fi = self.func_index[name];
                self.code.push(Op::PushFn(fi));
            }
            MirExprKind::Lambda { captures, locals, pre, body } => {
                for (cap_slot, _) in captures {
                    self.code.push(Op::Load(*cap_slot));
                }
                let mut sub = MirCompiler {
                    mir: self.mir,
                    func_index: self.func_index,
                    next_local: locals.len(),
                    code: Vec::new(),
                    extra_chunks: self.extra_chunks,
                    arena_layouts: self.arena_layouts,
                    base_count: self.base_count,
                    loop_stack: Vec::new(),
                };
                sub.compile_stmts(pre);
                sub.compile_expr(body);
                sub.code.push(Op::Ret);
                let chunk = Chunk {
                    name: format!("__lambda_{}", sub.extra_chunks.len()),
                    params: captures.len() + 1,
                    locals: sub.next_local,
                    mut_params: Vec::new(),
                    code: sub.code,
                    local_tys: locals.iter().map(|l| l.ty.clone()).collect(),
                    loops: OnceLock::new(),
                };
                let chunk_idx = self.base_count + self.extra_chunks.len();
                self.extra_chunks.push(chunk);
                self.code.push(Op::MakeClosure(chunk_idx, captures.len()));
            }
            MirExprKind::If { cond, then_expr, else_expr } => {
                self.compile_expr(cond);
                let j_else = self.code.len();
                self.code.push(Op::JumpIfFalse(0));
                self.compile_expr(then_expr);
                let j_end = self.code.len();
                self.code.push(Op::Jump(0));
                let else_target = self.code.len();
                self.code[j_else] = Op::JumpIfFalse(else_target);
                self.compile_expr(else_expr);
                let end_target = self.code.len();
                self.code[j_end] = Op::Jump(end_target);
            }
            MirExprKind::Try { expr: inner, unwind_arenas, unwind_scopes, unwind_locks, .. } => {
                self.compile_expr(inner);
                let j_try = self.code.len();
                self.code.push(Op::TryUnwrap(0));
                let j_ok = self.code.len();
                self.code.push(Op::Jump(0));
                let err_target = self.code.len();
                self.code[j_try] = Op::TryUnwrap(err_target);
                for &slot in unwind_locks {
                    self.code.push(Op::MutexUnlock(slot));
                }
                for _ in 0..*unwind_arenas {
                    self.code.push(Op::ArenaExit);
                }
                for _ in 0..*unwind_scopes {
                    self.code.push(Op::ScopeExit);
                }
                self.code.push(Op::Ret);
                let ok_target = self.code.len();
                self.code[j_ok] = Op::Jump(ok_target);
            }
            MirExprKind::DeepClone(inner) => {
                self.compile_expr(inner);
                self.code.push(Op::DeepClone);
            }
            MirExprKind::Intrinsic { name, args } => {
                if name == "bytes" {
                    if let Some(MirExpr { kind: MirExprKind::ConstStr(s), .. }) = args.first() {
                        self.code.push(Op::PushBytes(Arc::from(s.as_bytes())));
                        return;
                    }
                }
                if name == "arena_object" {
                    let layout = Arc::new(lexical_arena::Layout::new(&args[0].ty, self.mir));
                    let layout_id = self.arena_layouts.len() as u32;
                    self.arena_layouts.push(layout);
                    if let MirExprKind::Construct { fields, .. } = &args[0].kind {
                        for field in fields {
                            self.compile_expr(field);
                        }
                        self.code.push(Op::ArenaObject(layout_id, Some(fields.len())));
                    } else {
                        self.compile_expr(&args[0]);
                        self.code.push(Op::ArenaObject(layout_id, None));
                    }
                    return;
                }
                for a in args {
                    self.compile_expr(a);
                }
                if let Some(op) = simd::SimdOp::lookup(name, &expr.ty) {
                    self.code.push(Op::Simd(op));
                    return;
                }
                if let Some(op) = ViewOp::lookup(name) {
                    self.code.push(Op::View(op));
                    return;
                }
                if let Some(command) = Command::lookup(name) {
                    self.code.push(Op::Command(command));
                    return;
                }
                if name == "fma" {
                    self.code.push(Op::Simd(simd::SimdOp::ScalarFma));
                    return;
                }
                match name.as_str() {
                    "min" => self.code.push(Op::Min),
                    "max" => self.code.push(Op::Max),
                    "clamp" => self.code.push(Op::Clamp),
                    "sqrt" => self.code.push(Op::Sqrt),
                    "sin" => self.code.push(Op::Sin),
                    "cos" => self.code.push(Op::Cos),
                    "abs" => self.code.push(Op::Abs),
                    "black_box" => {}
                    "array_repeat" => {
                        let Type::Array(_, count) = expr.ty else { unreachable!() };
                        self.code.push(Op::RepeatArray(count));
                    }
                    "array_len" => {
                        let Type::Array(_, count) = args[0].ty else { unreachable!() };
                        self.code.push(Op::Pop);
                        self.code.push(Op::PushInt(count as i64));
                    }
                    "consume" => {
                        for _ in args {
                            self.code.push(Op::Pop);
                        }
                        self.code.push(Op::PushInt(0));
                    }
                    "print" => self.code.push(Op::Print(args.len())),
                    "host_log" => self.code.push(Op::HostLog),
                    "map_new" => self.code.push(Op::MakeMap(0)),
                    "map_set" => self.code.push(Op::MapSet),
                    "map_reserve" => self.code.push(Op::MapReserve),
                    "map_capacity" => self.code.push(Op::MapCapacity),
                    "map_add" => self.code.push(Op::MapAdd),
                    "map_get" => self.code.push(Op::MapGet),
                    "map_contains" => self.code.push(Op::MapContains),
                    "map_remove" => self.code.push(Op::MapRemove),
                    "map_keys" => self.code.push(Op::MapKeys),
                    "map_values" => self.code.push(Op::MapValues),
                    "map_copy" => self.code.push(Op::MapCopy),
                    "set_new" => self.code.push(Op::SetNew),
                    "set_insert" => self.code.push(Op::SetInsert),
                    "set_contains" => self.code.push(Op::SetContains),
                    "set_remove" => self.code.push(Op::SetRemove),
                    "set_items" => self.code.push(Op::SetItems),
                    "set_copy" => self.code.push(Op::SetCopy),
                    "table_new" => self.code.push(Op::TableNew),
                    "table_add" => self.code.push(Op::TableAdd),
                    "table_copy" => self.code.push(Op::TableCopy),
                    "idx_raw" => self.code.push(Op::IdxRaw),
                    "view_check" => self.code.push(Op::ViewCheck),
                    "list_push" => self.code.push(Op::ListPush),
                    "list_pop" => self.code.push(Op::ListPop),
                    "list_copy" => self.code.push(Op::ListCopy),
                    "list_extend" => self.code.push(Op::ListExtend),
                    "to_le_bytes" => self.code.push(Op::ToLeBytes),
                    "f32_to_bits" => self.code.push(Op::F32ToBits),
                    "f64_to_bits" => self.code.push(Op::F64ToBits),
                    "f32_from_bits" => self.code.push(Op::F32FromBits),
                    "f64_from_bits" => self.code.push(Op::F64FromBits),
                    "list_map" => self.code.push(Op::ListMap),
                    "list_filter" => self.code.push(Op::ListFilter),
                    "list_any" => self.code.push(Op::ListAny),
                    "list_sum" => self.code.push(Op::ListSum),
                    "is_ok" => self.code.push(Op::IsOk),
                    "is_err" => self.code.push(Op::IsErr),
                    "is_some" => self.code.push(Op::IsSome),
                    "is_none" => self.code.push(Op::IsNone),
                    "range" => self.code.push(Op::Range(args.len() == 2)),
                    "bytes" => self.code.push(Op::BytesFromStr),
                    "arena_list" => {
                        let Type::List(ty) = &expr.ty else { unreachable!() };
                        let layout = lexical_arena::Layout::new(ty, self.mir);
                        self.code.push(Op::ArenaList(Arc::new(layout)));
                    }
                    "arena_bytes" => self.code.push(Op::ArenaBytes),
                    "bytes_slice" => self.code.push(Op::Slice),
                    "find_byte" => self.code.push(Op::FindByte(args.len() == 3)),
                    "bytes_to_str" => self.code.push(Op::BytesToStr),
                    "arena_pos" => self.code.push(Op::ArenaPos),
                    "arena_resets" => self.code.push(Op::ArenaResets),
                    "arena_heap_allocs" => self.code.push(Op::ArenaHeapAllocs),
                    "chan" => self.code.push(Op::ChanNew),
                    "mutex_new" => self.code.push(Op::MutexNew),
                    "send" => self.code.push(Op::Send(false)),
                    "http_dispatch_request" => self.code.push(Op::Send(true)),
                    "recv" => self.code.push(Op::Recv),
                    "recv_timeout" => self.code.push(Op::RecvTimeout),
                    "parallel_map" => self.code.push(Op::ParallelMap),
                    "parallel_sum" => self.code.push(Op::ParallelSum),
                    "parallel_map_with" => self.code.push(Op::ParallelMapWith),
                    "sched_executed" => self.code.push(Op::SchedExecuted),
                    "sched_stolen" => self.code.push(Op::SchedStolen),
                    "sched_workers" => self.code.push(Op::SchedWorkers),
                    "cpu_threads" => self.code.push(Op::CpuThreads),
                    "clock_us" => self.code.push(Op::ClockUs),
                    "now_ms" => self.code.push(Op::NowMs),
                    "sleep_ms" => self.code.push(Op::SleepMs),
                    "advance_clock" => self.code.push(Op::AdvanceClock),
                    "captured_output" => self.code.push(Op::CapturedOutput),
                    "runtime_stats" => self.code.push(Op::RuntimeStats),
                    "fuzz_int" => self.code.push(Op::FuzzInt),
                    "fuzz_slice" => self.code.push(Op::FuzzSlice),
                    "str_concat" => self.code.push(Op::StrConcat),
                    "str_starts_with" => self.code.push(Op::StrStartsWith),
                    "str_slice" => self.code.push(Op::StrSlice),
                    "str_find" => self.code.push(Op::StrFind),
                    "str_compare" => self.code.push(Op::StrCompare),
                    "str_trim" => self.code.push(Op::StrTrim),
                    "str_to_lower" => self.code.push(Op::StrToLower),
                    "str_to_upper" => self.code.push(Op::StrToUpper),
                    "str_replace" => self.code.push(Op::StrReplace),
                    "str_repeat" => self.code.push(Op::StrRepeat),
                    "wrapping_add" => self.code.push(Op::WrapAdd),
                    "wrapping_sub" => self.code.push(Op::WrapSub),
                    "wrapping_mul" => self.code.push(Op::WrapMul),
                    "int_to_str" | "to_str" => self.code.push(Op::ToStr),
                    "parse_i64" => self.code.push(Op::ParseI64),
                    "str_parse_f64" => self.code.push(Op::StrParseF64),
                    "str_byte_at" => self.code.push(Op::StrByteAt),
                    "str_find_byte" => self.code.push(Op::StrFindByte),
                    "fmt_f64" => self.code.push(Op::FmtF64),
                    "strbuf_new" => self.code.push(Op::StrBufNew),
                    "strbuf_push" => self.code.push(Op::StrBufPush),
                    "strbuf_push_i64" => self.code.push(Op::StrBufPushI64),
                    "strbuf_push_byte" => self.code.push(Op::StrBufPushByte),
                    "strbuf_to_str" => self.code.push(Op::StrBufToStr),
                    "fs_open_write" => self.code.push(Op::FsOpenWrite),
                    "fs_open_read" => self.code.push(Op::FsOpenRead),
                    "fs_open_rw" => self.code.push(Op::FsOpenRw),
                    "fs_pread" => self.code.push(Op::FsPread),
                    "fs_pwrite" => self.code.push(Op::FsPwrite),
                    "fs_size" => self.code.push(Op::FsSize),
                    "fs_read_bytes" => self.code.push(Op::FsReadBytes),
                    "fs_write_bytes" => self.code.push(Op::FsWriteBytes),
                    "env_get" => self.code.push(Op::EnvGet),
                    "list_slice" => self.code.push(Op::ListSlice),
                    "fs_write_i64_buf" => self.code.push(Op::FsWriteI64Buf),
                    "fs_read_i64_buf" => self.code.push(Op::FsReadI64Buf),
                    "fs_sync" => self.code.push(Op::FsSync),
                    "fs_close" => self.code.push(Op::FsClose),
                    "fs_remove" => self.code.push(Op::FsRemove),
                    "str_to_bytes" => self.code.push(Op::StrToBytes),
                    "tcp_listen" => self.code.push(Op::TcpListen),
                    "tcp_local_port" => self.code.push(Op::TcpLocalPort),
                    "tcp_accept" => self.code.push(Op::TcpAccept),
                    "ctx_background" => self.code.push(Op::CtxBackground),
                    "ctx_with_cancel" => self.code.push(Op::CtxChild(false)),
                    "ctx_with_timeout" => self.code.push(Op::CtxChild(true)),
                    "ctx_cancel" => self.code.push(Op::CtxCancel),
                    "ctx_is_done" => self.code.push(Op::CtxDone),
                    "ctx_err" => self.code.push(Op::CtxErr),
                    "ctx_remaining_ms" => self.code.push(Op::CtxRemaining),
                    "sleep_ctx" => self.code.push(Op::SleepCtx),
                    "chan_send_ctx" => self.code.push(Op::ChanCtx(true)),
                    "chan_recv_ctx" => self.code.push(Op::ChanCtx(false)),
                    "tcp_connect_ctx" => self.code.push(Op::TcpConnectCtx),
                    "tcp_read_ctx" => self.code.push(Op::TcpReadCtx),
                    "http_request_ctx" | "http_request_ctx_bytes" => self.code.push(Op::HttpRequestCtx(name == "http_request_ctx_bytes")),
                    "http_req_context" => self.code.push(Op::HttpReqContext),
                    "tcp_connect" => self.code.push(Op::TcpConnect),
                    "tcp_read" => self.code.push(Op::TcpRead),
                    "tcp_read_bytes" => self.code.push(Op::TcpReadBytes),
                    "tcp_write" => self.code.push(Op::TcpWrite),
                    "tcp_write_bytes" => self.code.push(Op::TcpWriteBytes),
                    "tcp_set_timeout" => self.code.push(Op::TcpSetTimeout),
                    "tcp_close" => self.code.push(Op::TcpClose),
                    "http_respond" => self.code.push(Op::HttpRespond),
                    "http_listen" => self.code.push(Op::HttpListen),
                    "http_local_port" => self.code.push(Op::HttpLocalPort),
                    "http_accept" => self.code.push(Op::HttpAccept),
                    "http_shards" => {
                        self.code.push(Op::Pop);
                        self.code.push(Op::PushInt(1));
                    }
                    "http_accept_timeout" => {
                        if args.len() == 3 {
                            self.code.push(Op::Pop);
                        }
                        self.code.push(Op::HttpAcceptTimeout);
                    }
                    "http_next" => self.code.push(Op::HttpNext),
                    "http_listen_config" => self.code.push(Op::HttpListenConfig),
                    "http_serve_start" => self.code.push(Op::HttpServeStart),
                    "http_shutdown" => self.code.push(Op::HttpShutdown),
                    "http_req_method" => self.code.push(Op::HttpReqMethod),
                    "http_req_path" => self.code.push(Op::HttpReqPath),
                    "http_req_query" => self.code.push(Op::HttpReqQuery),
                    "http_req_body" => self.code.push(Op::HttpReqBody),
                    "http_req_body_bytes" => self.code.push(Op::HttpReqBodyBytes),
                    "http_req_header" => self.code.push(Op::HttpReqHeader),
                    "http_req_headers" => self.code.push(Op::HttpReqHeaders),
                    "http_respond_text" => self.code.push(Op::HttpRespondText),
                    "http_respond_bytes" => self.code.push(Op::HttpRespondBytes),
                    "http_respond_full" => self.code.push(Op::HttpRespondHeaders),
                    "http_req_upgrade" => self.code.push(Op::HttpReqUpgrade),
                    "http_stream_start" => self.code.push(Op::HttpStreamStart(false)),
                    "http_stream_start_keep_alive" => self.code.push(Op::HttpStreamStart(true)),
                    "http_stream_write" => self.code.push(Op::HttpStreamWrite),
                    "http_stream_write_bytes" => self.code.push(Op::HttpStreamWriteBytes),
                    "http_stream_end" | "http_stream_finish" => self.code.push(Op::HttpStreamEnd),
                    "http_close" => self.code.push(Op::HttpClose),
                    "http_get" => self.code.push(Op::HttpGet),
                    "http_post" => self.code.push(Op::HttpPost),
                    "http_request" => self.code.push(Op::HttpRequest),
                    "http_request_timeout" => self.code.push(Op::HttpRequestTimeout),
                    "http_client_open" | "http_client_open_bytes" => self.code.push(Op::HttpClientOpen(name == "http_client_open_bytes")),
                    "http_client_read" => self.code.push(Op::HttpClientRead),
                    "http_client_close" => self.code.push(Op::HttpClientClose),
                    "signal_should_stop" => self.code.push(Op::SignalShouldStop),
                    "json_valid" => self.code.push(Op::JsonValid),
                    "json_get_str" => self.code.push(Op::JsonGetStr),
                    "json_get_i64" => self.code.push(Op::JsonGetI64),
                    "json_get_bool" => self.code.push(Op::JsonGetBool),
                    "json_get_raw" => self.code.push(Op::JsonGetRaw),
                    "json_array_items" => self.code.push(Op::JsonArrayItems),
                    "json_escape" => self.code.push(Op::JsonEscape),
                    "json_parse_str" => self.code.push(Op::JsonParseStr),
                    "json_encode" => self.code.push(Op::JsonEncode(Box::new(args[0].ty.clone()))),
                    "json_decode" => {
                        let Type::Result(ok_ty, _) = &expr.ty else {
                            self.code.push(Op::Unsupported("json_decode".into()));
                            return;
                        };
                        self.code.push(Op::JsonDecode(ok_ty.clone()));
                    }
                    "sha256_bytes" => self.code.push(Op::Sha256Bytes),
                    "sha256_hex" => self.code.push(Op::Sha256Hex),
                    "sha512_bytes" => self.code.push(Op::Sha512Bytes),
                    "sha512_hex" => self.code.push(Op::Sha512Hex),
                    "argon2id_hash" | "argon2id_hash_ex" | "argon2id_verify" => self.code.push(Op::Argon2id {
                        extended: name == "argon2id_hash_ex", verify: name == "argon2id_verify",
                    }),
                    "hmac_sha256" => self.code.push(Op::HmacSha256),
                    "hmac_sha256_hex" => self.code.push(Op::HmacSha256Hex),
                    "const_time_eq" => self.code.push(Op::ConstTimeEq),
                    "ed25519_public_key" => self.code.push(Op::Ed25519PublicKey),
                    "ed25519_sign" => self.code.push(Op::Ed25519Sign),
                    "ed25519_verify" => self.code.push(Op::Ed25519Verify),
                    "hex_encode" => self.code.push(Op::HexEncode),
                    "hex_decode" => self.code.push(Op::HexDecode),
                    "base64_encode" => self.code.push(Op::Base64Encode),
                    "base64_decode" => self.code.push(Op::Base64Decode),
                    "base64url_encode" => self.code.push(Op::Base64UrlEncode),
                    "base64url_decode" => self.code.push(Op::Base64UrlDecode),
                    "url_encode" => self.code.push(Op::UrlEncode),
                    "url_decode" => self.code.push(Op::UrlDecode),
                    "set_rand_seed" => self.code.push(Op::SetRandSeed),
                    "rand_bytes" => self.code.push(Op::RandBytes),
                    "rand_u64" => self.code.push(Op::RandU64),
                    "fs_mkdir_all" => self.code.push(Op::FsMkdirAll),
                    "fs_list_dir" => self.code.push(Op::FsListDir),
                    "fs_is_dir" => self.code.push(Op::FsIsDir),
                    "fs_stat_size" => self.code.push(Op::FsStatSize),
                    "fs_chmod" => self.code.push(Op::FsChmod),
                    "fs_create_private" => self.code.push(Op::FsCreatePrivate),
                    "fs_write_atomic" => self.code.push(Op::FsWriteAtomic),
                    "exec_run" => self.code.push(Op::ExecRun),
                    "exec_run_ex" => self.code.push(Op::ExecRunEx),
                    "exec_run_ctx" => self.code.push(Op::ExecRunCtx),
                    "proc_exec_kill" => self.code.push(Op::ProcExecKill),
                    "exec_spawn" => self.code.push(Op::ExecSpawn),
                    "exec_kill" => self.code.push(Op::ExecKill),
                    "exec_wait" => self.code.push(Op::ExecWait),
                    other => self.code.push(Op::Unsupported(other.to_string())),
                }
            }
        }
    }
}

pub fn disasm(m: &BytecodeModule) {
    for chunk in &m.chunks {
        println!("fn {} (params={}, locals={}, ops={}):", chunk.name, chunk.params, chunk.locals, chunk.code.len());
        for (ip, op) in chunk.code.iter().enumerate() {
            println!("  {:04}  {op:?}", ip);
        }
    }
}

fn compare_bool_slices(a: &[bool], b: &[bool], metered: bool) -> (bool, usize) {
    if a.len() != b.len() {
        return (false, 0);
    }
    if !metered {
        return (a == b, 0);
    }
    match a.iter().zip(b.iter()).position(|(x, y)| x != y) {
        Some(i) => (false, i + 1),
        None => (true, a.len()),
    }
}

fn val_eq(a: &Val, b: &Val, rt: &mut RuntimeCtx) -> Result<bool, RuntimeTrap> {
    let mut pending: Vec<(Val, Val)> = vec![(a.clone(), b.clone())];
    while let Some((left, right)) = pending.pop() {
        rt.charge_fuel(1)?;
        if let (Val::View(a), Val::View(b)) = (&left, &right) {
            rt.charge_fuel(a.len().min(b.len()) as u64)?;
            if !a.equal(b, &rt.arena)? {
                return Ok(false);
            }
        } else if let (Val::BoolList(a), Val::BoolList(b)) = (&left, &right) {
            if Arc::ptr_eq(a, b) {
                continue;
            }
            let pa = Arc::as_ptr(a) as usize;
            let pb = Arc::as_ptr(b) as usize;
            let metered = rt.fuel_limit.is_some();
            let (same, compared) = if pa < pb {
                let ga = a.lock().unwrap_or_else(|e| e.into_inner());
                let gb = b.lock().unwrap_or_else(|e| e.into_inner());
                compare_bool_slices(&ga, &gb, metered)
            } else {
                let gb = b.lock().unwrap_or_else(|e| e.into_inner());
                let ga = a.lock().unwrap_or_else(|e| e.into_inner());
                compare_bool_slices(&ga, &gb, metered)
            };
            if compared > 0 {
                rt.charge_fuel(compared as u64)?;
            }
            if !same {
                return Ok(false);
            }
        } else if matches!(
            (&left, &right),
            (Val::ArenaList(_), Val::ArenaList(_))
                | (Val::ArenaList(_), Val::List(_))
                | (Val::List(_), Val::ArenaList(_))
                | (Val::BoolList(_), Val::List(_))
                | (Val::List(_), Val::BoolList(_))
                | (Val::BoolList(_), Val::ArenaList(_))
                | (Val::ArenaList(_), Val::BoolList(_))
        ) {
            let lv = rt.list_snapshot(left)?;
            let rv = rt.list_snapshot(right)?;
            if lv.len() != rv.len() {
                return Ok(false);
            }
            rt.charge_fuel(lv.len() as u64)?;
            for (l, r) in lv.into_iter().zip(rv).rev() {
                pending.push((l, r));
            }
        } else if !compare_values(&left, &right, &mut pending) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn compare_values(a: &Val, b: &Val, pending: &mut Vec<(Val, Val)>) -> bool {
    match (a, b) {
        (Val::I8(x), Val::I8(y)) => x == y,
        (Val::I16(x), Val::I16(y)) => x == y,
        (Val::I32(x), Val::I32(y)) => x == y,
        (Val::Int(x), Val::Int(y)) => x == y,
        (Val::U8(x), Val::U8(y)) => x == y,
        (Val::U16(x), Val::U16(y)) => x == y,
        (Val::U32(x), Val::U32(y)) => x == y,
        (Val::U64(x), Val::U64(y)) => x == y,
        (Val::F32(x), Val::F32(y)) => x == y,
        (Val::F64(x), Val::F64(y)) => x == y,
        (Val::SimdU8x16(x), Val::SimdU8x16(y)) => x == y,
        (Val::SimdU8x32(x), Val::SimdU8x32(y)) => x == y,
        (Val::SimdI64x4(x), Val::SimdI64x4(y)) => x == y,
        (Val::SimdF32x4(x), Val::SimdF32x4(y)) => x == y,
        (Val::SimdF32x8(x), Val::SimdF32x8(y)) => x == y,
        (Val::SimdF64x2(x), Val::SimdF64x2(y)) => x == y,
        (Val::Mask(w1, b1), Val::Mask(w2, b2)) => w1 == w2 && b1 == b2,
        (Val::Bool(x), Val::Bool(y)) => x == y,
        (Val::ArenaRef(x), Val::ArenaRef(y)) => x == y,
        (Val::Str(x), Val::Str(y)) => x == y,
        (Val::Bytes(a, x), Val::Bytes(b, y)) => a[x.clone()] == b[y.clone()],
        (Val::Enum(e1, v1, _), Val::Enum(e2, v2, _)) if e1 != e2 || v1 != v2 => false,
        (Val::Enum(_, _, x), Val::Enum(_, _, y)) | (Val::Struct(x), Val::Struct(y)) => {
            if x.values.len() != y.values.len() {
                return false;
            }
            for (l, r) in x.values.iter().zip(&y.values).rev() {
                pending.push((l.clone(), r.clone()));
            }
            true
        }
        (Val::Ok(x), Val::Ok(y)) | (Val::Err(x), Val::Err(y)) | (Val::Some(x), Val::Some(y)) => {
            pending.push(((**x).clone(), (**y).clone()));
            true
        }
        (Val::None, Val::None) => true,
        (Val::Array(a), Val::Array(b)) => {
            if a.len() != b.len() {
                return false;
            }
            pending.extend(a.iter().cloned().zip(b.iter().cloned()));
            true
        }
        (Val::List(a), Val::List(b)) => {
            if Arc::ptr_eq(a, b) {
                return true;
            }
            let pa = Arc::as_ptr(a) as usize;
            let pb = Arc::as_ptr(b) as usize;
            let (va, vb) = if pa < pb {
                let ga = a.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let gb = b.lock().unwrap_or_else(|e| e.into_inner()).clone();
                (ga, gb)
            } else {
                let gb = b.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let ga = a.lock().unwrap_or_else(|e| e.into_inner()).clone();
                (ga, gb)
            };
            if va.len() != vb.len() {
                return false;
            }
            for (l, r) in va.into_iter().zip(vb).rev() {
                pending.push((l, r));
            }
            true
        }
        (Val::Table(a), Val::Table(b)) => {
            if Arc::ptr_eq(a, b) {
                return true;
            }
            let pa = Arc::as_ptr(a) as usize;
            let pb = Arc::as_ptr(b) as usize;
            let (va, vb) = if pa < pb {
                let ga = a.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let gb = b.lock().unwrap_or_else(|e| e.into_inner()).clone();
                (ga, gb)
            } else {
                let gb = b.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let ga = a.lock().unwrap_or_else(|e| e.into_inner()).clone();
                (ga, gb)
            };
            if va.len() != vb.len() {
                return false;
            }
            for (l, r) in va.into_iter().zip(vb).rev() {
                pending.push((l, r));
            }
            true
        }
        (Val::Pool(a), Val::Pool(b)) => Arc::ptr_eq(a, b),
        (Val::Map(a), Val::Map(b)) => Arc::ptr_eq(a, b),
        (Val::Set(a), Val::Set(b)) => {
            if Arc::ptr_eq(a, b) {
                return true;
            }
            let pa = Arc::as_ptr(a) as usize;
            let pb = Arc::as_ptr(b) as usize;
            if pa < pb {
                let ga = a.lock().unwrap_or_else(|e| e.into_inner());
                let gb = b.lock().unwrap_or_else(|e| e.into_inner());
                *ga == *gb
            } else {
                let gb = b.lock().unwrap_or_else(|e| e.into_inner());
                let ga = a.lock().unwrap_or_else(|e| e.into_inner());
                *ga == *gb
            }
        }
        (Val::StrBuf(a), Val::StrBuf(b)) => Arc::ptr_eq(a, b),
        (Val::File(a), Val::File(b)) => Arc::ptr_eq(a, b),
        (Val::Context(a), Val::Context(b)) => a.same(b),
        (Val::Chan(a), Val::Chan(b)) => Arc::ptr_eq(a, b),
        (Val::Mutex(a), Val::Mutex(b)) => Arc::ptr_eq(a, b),
        (Val::Id(i1, g1), Val::Id(i2, g2)) => i1 == i2 && g1 == g2,
        (Val::Idx(i1), Val::Idx(i2)) => i1 == i2,
        (Val::Void, Val::Void) => true,
        _ => false,
    }
}

pub fn call_callback(m: &Arc<BytecodeModule>, cb: &Val, arg: Val, allow_io: bool, rt: &mut RuntimeCtx) -> Val {
    match cb {
        Val::FnRef(fi) => exec_func_ctx(m, *fi, &[arg], allow_io, rt),
        Val::Closure(fi, caps) => {
            let mut full = Vec::with_capacity(caps.len() + 1);
            full.extend_from_slice(caps);
            full.push(arg);
            exec_func_ctx(m, *fi, &full, allow_io, rt)
        }
        _ => {
            rt.trap = Some(RuntimeTrap::error("expected function or closure"));
            Val::Void
        }
    }
}

fn pop_context(stack: &mut Vec<Val>) -> Result<Context, RuntimeTrap> {
    match pop(stack)? {
        Val::Context(context) => Ok(context),
        _ => Err(RuntimeTrap::error("expected Context")),
    }
}

fn context_result(result: Result<Val, &'static str>) -> Val {
    match result {
        Ok(val) => Val::Ok(Box::new(val)),
        Err(error) => Val::Err(Box::new(Val::Str(error.into()))),
    }
}

fn pop(stack: &mut Vec<Val>) -> Result<Val, RuntimeTrap> {
    stack.pop().ok_or_else(|| RuntimeTrap::error("missing operand"))
}

fn reserve_values(count: usize) -> Result<Vec<Val>, RuntimeTrap> {
    let mut values = Vec::new();
    values.try_reserve_exact(count).map_err(|_| RuntimeTrap::ArenaOom(format!("cannot allocate {count} values")))?;
    Ok(values)
}

fn extract_u8_list(items: &Arc<Mutex<Vec<Val>>>) -> Result<Vec<u8>, RuntimeTrap> {
    let g = items.lock().unwrap();
    let mut out = Vec::with_capacity(g.len());
    for item in g.iter() {
        let Val::U8(b) = *item else { return Err(RuntimeTrap::error("expected [u8]")) };
        out.push(b);
    }
    Ok(out)
}

fn pop_http_headers(stack: &mut Vec<Val>) -> Result<Vec<(String, String)>, RuntimeTrap> {
    let Val::Map(headers) = pop(stack)? else { return Err(RuntimeTrap::error("expected map")) };
    let headers = headers.lock().unwrap();
    let mut out = Vec::with_capacity(headers.entries.len());
    for (key, value) in headers.iter() {
        let MapKey::Str(key) = key else { return Err(RuntimeTrap::error("expected Map<str, str>")) };
        out.push((key.to_string(), value.as_str()?.to_string()));
    }
    Ok(out)
}

fn pop_u8_list(stack: &mut Vec<Val>) -> Result<Vec<u8>, RuntimeTrap> {
    let Val::List(items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [u8]")) };
    extract_u8_list(&items)
}

fn make_u8_list(raw: &[u8], rt: &mut RuntimeCtx) -> Result<Val, RuntimeTrap> {
    rt.charge_heap(raw.len())?;
    rt.charge_fuel(raw.len() as u64)?;
    let mut elems = reserve_values(raw.len())?;
    for &b in raw {
        elems.push(Val::U8(b));
    }
    Ok(Val::List(Arc::new(Mutex::new(elems))))
}

fn exec_common_op(
    op: &Op,
    m: &Arc<BytecodeModule>,
    locals: &mut [Val],
    stack: &mut Vec<Val>,
    allow_io: bool,
    rt: &mut RuntimeCtx,
) -> Option<usize> {
    let result = match op {
        Op::ListMap | Op::ListFilter | Op::ListAny => exec_list_callback(op, m, stack, allow_io, rt),
        Op::ParallelMap if rt.fuel_limit.is_some() => exec_list_callback(op, m, stack, false, rt),
        Op::ParallelSum if rt.fuel_limit.is_some() => exec_isolate_sum(m, stack, rt),
        Op::ParallelMapWith if rt.fuel_limit.is_some() => exec_isolate_map_with(m, stack, rt),
        _ => try_op(op, m, locals, stack, allow_io, rt),
    };
    match result {
        Ok(next) => next,
        Err(err) => {
            rt.trap = Some(err);
            None
        }
    }
}

fn exec_isolate_sum(
    m: &Arc<BytecodeModule>,
    stack: &mut Vec<Val>,
    rt: &mut RuntimeCtx,
) -> Result<Option<usize>, RuntimeTrap> {
    let cb = pop(stack)?;
    let count = pop(stack)?.as_i64()?;
    let mut sum = 0i64;
    for i in 0..count {
        rt.charge_fuel(1)?;
        let v = call_callback(m, &cb, Val::Int(i), false, rt);
        if rt.trap.is_some() {
            return Ok(None);
        }
        sum = sum.checked_add(v.as_i64()?).ok_or_else(|| RuntimeTrap::error("integer overflow in `parallel_sum`"))?;
    }
    stack.push(Val::Int(sum));
    Ok(None)
}

fn exec_isolate_map_with(
    m: &Arc<BytecodeModule>,
    stack: &mut Vec<Val>,
    rt: &mut RuntimeCtx,
) -> Result<Option<usize>, RuntimeTrap> {
    let cb = pop(stack)?;
    let workers = pop(stack)?.as_i64()?;
    let snapshot: Vec<Val> = rt.list_snapshot(pop(stack)?)?;
    if workers < 1 {
        return Err(RuntimeTrap::RuntimeError("workers must be >= 1".into()));
    }
    let mut out = Vec::with_capacity(snapshot.len());
    for x in snapshot {
        rt.charge_fuel(1)?;
        let v = call_callback(m, &cb, x, false, rt);
        if rt.trap.is_some() {
            return Ok(None);
        }
        out.push(v);
    }
    stack.push(Val::List(Arc::new(Mutex::new(out))));
    Ok(None)
}

fn exec_list_callback(
    op: &Op,
    m: &Arc<BytecodeModule>,
    stack: &mut Vec<Val>,
    allow_io: bool,
    rt: &mut RuntimeCtx,
) -> Result<Option<usize>, RuntimeTrap> {
    let cb = pop(stack)?;
    let snapshot = rt.list_snapshot(pop(stack)?)?;
    let mut out = Vec::new();
    for x in snapshot {
        rt.charge_fuel(1)?;
        let original = matches!(op, Op::ListFilter).then(|| x.clone());
        let v = call_callback(m, &cb, x, allow_io, rt);
        if rt.trap.is_some() {
            return Ok(None);
        }
        if let Some(x) = original {
            if v.as_bool()? {
                out.push(x);
            }
        } else if matches!(op, Op::ListAny) {
            if v.as_bool()? {
                stack.push(Val::Bool(true));
                return Ok(None);
            }
        } else {
            out.push(v);
        }
    }
    if matches!(op, Op::ListAny) {
        stack.push(Val::Bool(false));
    } else {
        rt.charge_heap(out.len().saturating_mul(16))?;
        stack.push(Val::List(Arc::new(Mutex::new(out))));
    }
    Ok(None)
}

fn add_values(a: Val, b: Val) -> Result<Val, RuntimeTrap> {
    let res = match (a, b) {
        (Val::I8(x), Val::I8(y)) => x.checked_add(y).map(Val::I8),
        (Val::I16(x), Val::I16(y)) => x.checked_add(y).map(Val::I16),
        (Val::I32(x), Val::I32(y)) => x.checked_add(y).map(Val::I32),
        (Val::U8(x), Val::U8(y)) => x.checked_add(y).map(Val::U8),
        (Val::U16(x), Val::U16(y)) => x.checked_add(y).map(Val::U16),
        (Val::U32(x), Val::U32(y)) => x.checked_add(y).map(Val::U32),
        (Val::U64(x), Val::U64(y)) => x.checked_add(y).map(Val::U64),
        (Val::F32(x), Val::F32(y)) => Some(Val::F32(x + y)),
        (Val::F64(x), Val::F64(y)) => Some(Val::F64(x + y)),
        (x, y) => x.as_i64()?.checked_add(y.as_i64()?).map(Val::Int),
    };
    res.ok_or_else(|| RuntimeTrap::error("integer overflow in `+`"))
}

fn try_op(
    op: &Op,
    m: &Arc<BytecodeModule>,
    locals: &mut [Val],
    stack: &mut Vec<Val>,
    allow_io: bool,
    rt: &mut RuntimeCtx,
) -> Result<Option<usize>, RuntimeTrap> {
    match op {
        Op::Unsupported(name) => return Err(RuntimeTrap::RuntimeError(format!("unsupported VM operation `{name}`"))),
        Op::PushInt(n) => stack.push(Val::Int(*n)),
        Op::PushTypedInt(n, nk) => {
            let v = match nk {
                NumKind::I8 => Val::I8(*n as i8),
                NumKind::I16 => Val::I16(*n as i16),
                NumKind::I32 => Val::I32(*n as i32),
                NumKind::I64 => Val::Int(*n as i64),
                NumKind::U8 => Val::U8(*n as u8),
                NumKind::U16 => Val::U16(*n as u16),
                NumKind::U32 => Val::U32(*n as u32),
                NumKind::U64 => Val::U64(*n as u64),
                NumKind::F32 => Val::F32(*n as f32),
                NumKind::F64 => Val::F64(*n as f64),
            };
            stack.push(v);
        }
        Op::PushFloat(x) => stack.push(Val::F64(*x)),
        Op::PushF32(x) => stack.push(Val::F32(*x)),
        Op::PushBool(b) => stack.push(Val::Bool(*b)),
        Op::PushVoid => stack.push(Val::Void),
        Op::PushStr(s) => stack.push(Val::Str(s.clone())),
        Op::PushBytes(data) => stack.push(Val::Bytes(Arc::clone(data), 0..data.len())),
        Op::PushFn(fi) => stack.push(Val::FnRef(*fi)),
        Op::MakeClosure(fi, ncaps) => {
            let start = stack.len().checked_sub(*ncaps).ok_or_else(|| RuntimeTrap::error("missing operands"))?;
            let caps: Vec<Val> = stack.drain(start..).collect();
            stack.push(Val::Closure(*fi, caps));
        }
        Op::Load(slot) => stack.push(locals[*slot].clone()),
        Op::Store(slot) => locals[*slot] = pop(stack)?,
        Op::Dup => {
            let top = stack.last().ok_or_else(|| RuntimeTrap::error("empty operand stack"))?.clone();
            stack.push(top);
        }
        Op::Add => {
            let b = pop(stack)?;
            let a = pop(stack)?;
            stack.push(add_values(a, b)?);
        }
        Op::Sub => {
            let b = pop(stack)?;
            let a = pop(stack)?;
            let res = match (a, b) {
                (Val::I8(x), Val::I8(y)) => x.checked_sub(y).map(Val::I8),
                (Val::I16(x), Val::I16(y)) => x.checked_sub(y).map(Val::I16),
                (Val::I32(x), Val::I32(y)) => x.checked_sub(y).map(Val::I32),
                (Val::U8(x), Val::U8(y)) => x.checked_sub(y).map(Val::U8),
                (Val::U16(x), Val::U16(y)) => x.checked_sub(y).map(Val::U16),
                (Val::U32(x), Val::U32(y)) => x.checked_sub(y).map(Val::U32),
                (Val::U64(x), Val::U64(y)) => x.checked_sub(y).map(Val::U64),
                (Val::F32(x), Val::F32(y)) => Some(Val::F32(x - y)),
                (Val::F64(x), Val::F64(y)) => Some(Val::F64(x - y)),
                (x, y) => x.as_i64()?.checked_sub(y.as_i64()?).map(Val::Int),
            };
            stack.push(res.ok_or_else(|| RuntimeTrap::error("integer underflow in `-`"))?);
        }
        Op::Mul => {
            let b = pop(stack)?;
            let a = pop(stack)?;
            let res = match (a, b) {
                (Val::I8(x), Val::I8(y)) => x.checked_mul(y).map(Val::I8),
                (Val::I16(x), Val::I16(y)) => x.checked_mul(y).map(Val::I16),
                (Val::I32(x), Val::I32(y)) => x.checked_mul(y).map(Val::I32),
                (Val::U8(x), Val::U8(y)) => x.checked_mul(y).map(Val::U8),
                (Val::U16(x), Val::U16(y)) => x.checked_mul(y).map(Val::U16),
                (Val::U32(x), Val::U32(y)) => x.checked_mul(y).map(Val::U32),
                (Val::U64(x), Val::U64(y)) => x.checked_mul(y).map(Val::U64),
                (Val::F32(x), Val::F32(y)) => Some(Val::F32(x * y)),
                (Val::F64(x), Val::F64(y)) => Some(Val::F64(x * y)),
                (x, y) => x.as_i64()?.checked_mul(y.as_i64()?).map(Val::Int),
            };
            stack.push(res.ok_or_else(|| RuntimeTrap::error("integer overflow in `*`"))?);
        }
        Op::Div => {
            let b = pop(stack)?;
            let a = pop(stack)?;
            let res = match (a, b) {
                (Val::I8(x), Val::I8(y)) => x.checked_div(y).map(Val::I8),
                (Val::I16(x), Val::I16(y)) => x.checked_div(y).map(Val::I16),
                (Val::I32(x), Val::I32(y)) => x.checked_div(y).map(Val::I32),
                (Val::U8(x), Val::U8(y)) => x.checked_div(y).map(Val::U8),
                (Val::U16(x), Val::U16(y)) => x.checked_div(y).map(Val::U16),
                (Val::U32(x), Val::U32(y)) => x.checked_div(y).map(Val::U32),
                (Val::U64(x), Val::U64(y)) => x.checked_div(y).map(Val::U64),
                (Val::F32(x), Val::F32(y)) => Some(Val::F32(x / y)),
                (Val::F64(x), Val::F64(y)) => Some(Val::F64(x / y)),
                (x, y) => x.as_i64()?.checked_div(y.as_i64()?).map(Val::Int),
            };
            stack.push(res.ok_or_else(|| RuntimeTrap::error("division by zero or overflow"))?);
        }
        Op::Mod => {
            let b = pop(stack)?;
            let a = pop(stack)?;
            let res = match (a, b) {
                (Val::I8(x), Val::I8(y)) => x.checked_rem(y).map(Val::I8),
                (Val::I16(x), Val::I16(y)) => x.checked_rem(y).map(Val::I16),
                (Val::I32(x), Val::I32(y)) => x.checked_rem(y).map(Val::I32),
                (Val::U8(x), Val::U8(y)) => x.checked_rem(y).map(Val::U8),
                (Val::U16(x), Val::U16(y)) => x.checked_rem(y).map(Val::U16),
                (Val::U32(x), Val::U32(y)) => x.checked_rem(y).map(Val::U32),
                (Val::U64(x), Val::U64(y)) => x.checked_rem(y).map(Val::U64),
                (x, y) => x.as_i64()?.checked_rem(y.as_i64()?).map(Val::Int),
            };
            stack.push(res.ok_or_else(|| RuntimeTrap::error("modulo by zero or overflow"))?);
        }
        Op::BitAnd => {
            let b = pop(stack)?;
            let a = pop(stack)?;
            let v = match (a, b) {
                (Val::I8(x), Val::I8(y)) => Val::I8(x & y),
                (Val::I16(x), Val::I16(y)) => Val::I16(x & y),
                (Val::I32(x), Val::I32(y)) => Val::I32(x & y),
                (Val::U8(x), Val::U8(y)) => Val::U8(x & y),
                (Val::U16(x), Val::U16(y)) => Val::U16(x & y),
                (Val::U32(x), Val::U32(y)) => Val::U32(x & y),
                (Val::U64(x), Val::U64(y)) => Val::U64(x & y),
                (x, y) => Val::Int(x.as_i64()? & y.as_i64()?),
            };
            stack.push(v);
        }
        Op::BitOr => {
            let b = pop(stack)?;
            let a = pop(stack)?;
            let v = match (a, b) {
                (Val::I8(x), Val::I8(y)) => Val::I8(x | y),
                (Val::I16(x), Val::I16(y)) => Val::I16(x | y),
                (Val::I32(x), Val::I32(y)) => Val::I32(x | y),
                (Val::U8(x), Val::U8(y)) => Val::U8(x | y),
                (Val::U16(x), Val::U16(y)) => Val::U16(x | y),
                (Val::U32(x), Val::U32(y)) => Val::U32(x | y),
                (Val::U64(x), Val::U64(y)) => Val::U64(x | y),
                (x, y) => Val::Int(x.as_i64()? | y.as_i64()?),
            };
            stack.push(v);
        }
        Op::BitXor => {
            let b = pop(stack)?;
            let a = pop(stack)?;
            let v = match (a, b) {
                (Val::I8(x), Val::I8(y)) => Val::I8(x ^ y),
                (Val::I16(x), Val::I16(y)) => Val::I16(x ^ y),
                (Val::I32(x), Val::I32(y)) => Val::I32(x ^ y),
                (Val::U8(x), Val::U8(y)) => Val::U8(x ^ y),
                (Val::U16(x), Val::U16(y)) => Val::U16(x ^ y),
                (Val::U32(x), Val::U32(y)) => Val::U32(x ^ y),
                (Val::U64(x), Val::U64(y)) => Val::U64(x ^ y),
                (x, y) => Val::Int(x.as_i64()? ^ y.as_i64()?),
            };
            stack.push(v);
        }
        Op::Shl => {
            let b = pop(stack)?;
            let a = pop(stack)?;
            let v = match (a, b) {
                (Val::I8(x), Val::I8(y)) if (0..8).contains(&y) => Some(Val::I8(x.wrapping_shl(y as u32))),
                (Val::I16(x), Val::I16(y)) if (0..16).contains(&y) => Some(Val::I16(x.wrapping_shl(y as u32))),
                (Val::I32(x), Val::I32(y)) if (0..32).contains(&y) => Some(Val::I32(x.wrapping_shl(y as u32))),
                (Val::Int(x), Val::Int(y)) if (0..64).contains(&y) => Some(Val::Int(x.wrapping_shl(y as u32))),
                (Val::U8(x), Val::U8(y)) if y < 8 => Some(Val::U8(x.wrapping_shl(y as u32))),
                (Val::U16(x), Val::U16(y)) if y < 16 => Some(Val::U16(x.wrapping_shl(y as u32))),
                (Val::U32(x), Val::U32(y)) if y < 32 => Some(Val::U32(x.wrapping_shl(y as u32))),
                (Val::U64(x), Val::U64(y)) if y < 64 => Some(Val::U64(x.wrapping_shl(y as u32))),
                _ => None,
            };
            stack.push(v.ok_or_else(|| RuntimeTrap::error("shift amount out of range"))?);
        }
        Op::Shr => {
            let b = pop(stack)?;
            let a = pop(stack)?;
            let v = match (a, b) {
                (Val::I8(x), Val::I8(y)) if (0..8).contains(&y) => Some(Val::I8(x.wrapping_shr(y as u32))),
                (Val::I16(x), Val::I16(y)) if (0..16).contains(&y) => Some(Val::I16(x.wrapping_shr(y as u32))),
                (Val::I32(x), Val::I32(y)) if (0..32).contains(&y) => Some(Val::I32(x.wrapping_shr(y as u32))),
                (Val::Int(x), Val::Int(y)) if (0..64).contains(&y) => Some(Val::Int(x.wrapping_shr(y as u32))),
                (Val::U8(x), Val::U8(y)) if y < 8 => Some(Val::U8(x.wrapping_shr(y as u32))),
                (Val::U16(x), Val::U16(y)) if y < 16 => Some(Val::U16(x.wrapping_shr(y as u32))),
                (Val::U32(x), Val::U32(y)) if y < 32 => Some(Val::U32(x.wrapping_shr(y as u32))),
                (Val::U64(x), Val::U64(y)) if y < 64 => Some(Val::U64(x.wrapping_shr(y as u32))),
                _ => None,
            };
            stack.push(v.ok_or_else(|| RuntimeTrap::error("shift amount out of range"))?);
        }
        Op::Eq => { let b = pop(stack)?; let a = pop(stack)?; stack.push(Val::Bool(val_eq(&a, &b, rt)?)); }
        Op::Ne => { let b = pop(stack)?; let a = pop(stack)?; stack.push(Val::Bool(!val_eq(&a, &b, rt)?)); }
        Op::Lt => {
            let b = pop(stack)?;
            let a = pop(stack)?;
            let r = match (a, b) {
                (Val::I8(x), Val::I8(y)) => x < y,
                (Val::I16(x), Val::I16(y)) => x < y,
                (Val::I32(x), Val::I32(y)) => x < y,
                (Val::U8(x), Val::U8(y)) => x < y,
                (Val::U16(x), Val::U16(y)) => x < y,
                (Val::U32(x), Val::U32(y)) => x < y,
                (Val::U64(x), Val::U64(y)) => x < y,
                (Val::F32(x), Val::F32(y)) => x < y,
                (Val::F64(x), Val::F64(y)) => x < y,
                (x, y) => x.as_i64()? < y.as_i64()?,
            };
            stack.push(Val::Bool(r));
        }
        Op::Le => {
            let b = pop(stack)?;
            let a = pop(stack)?;
            let r = match (a, b) {
                (Val::I8(x), Val::I8(y)) => x <= y,
                (Val::I16(x), Val::I16(y)) => x <= y,
                (Val::I32(x), Val::I32(y)) => x <= y,
                (Val::U8(x), Val::U8(y)) => x <= y,
                (Val::U16(x), Val::U16(y)) => x <= y,
                (Val::U32(x), Val::U32(y)) => x <= y,
                (Val::U64(x), Val::U64(y)) => x <= y,
                (Val::F32(x), Val::F32(y)) => x <= y,
                (Val::F64(x), Val::F64(y)) => x <= y,
                (x, y) => x.as_i64()? <= y.as_i64()?,
            };
            stack.push(Val::Bool(r));
        }
        Op::Gt => {
            let b = pop(stack)?;
            let a = pop(stack)?;
            let r = match (a, b) {
                (Val::I8(x), Val::I8(y)) => x > y,
                (Val::I16(x), Val::I16(y)) => x > y,
                (Val::I32(x), Val::I32(y)) => x > y,
                (Val::U8(x), Val::U8(y)) => x > y,
                (Val::U16(x), Val::U16(y)) => x > y,
                (Val::U32(x), Val::U32(y)) => x > y,
                (Val::U64(x), Val::U64(y)) => x > y,
                (Val::F32(x), Val::F32(y)) => x > y,
                (Val::F64(x), Val::F64(y)) => x > y,
                (x, y) => x.as_i64()? > y.as_i64()?,
            };
            stack.push(Val::Bool(r));
        }
        Op::Ge => {
            let b = pop(stack)?;
            let a = pop(stack)?;
            let r = match (a, b) {
                (Val::I8(x), Val::I8(y)) => x >= y,
                (Val::I16(x), Val::I16(y)) => x >= y,
                (Val::I32(x), Val::I32(y)) => x >= y,
                (Val::U8(x), Val::U8(y)) => x >= y,
                (Val::U16(x), Val::U16(y)) => x >= y,
                (Val::U32(x), Val::U32(y)) => x >= y,
                (Val::U64(x), Val::U64(y)) => x >= y,
                (Val::F32(x), Val::F32(y)) => x >= y,
                (Val::F64(x), Val::F64(y)) => x >= y,
                (x, y) => x.as_i64()? >= y.as_i64()?,
            };
            stack.push(Val::Bool(r));
        }
        Op::Not => { let a = pop(stack)?.as_bool()?; stack.push(Val::Bool(!a)); }
        Op::Neg => {
            let a = pop(stack)?;
            let res = match a {
                Val::I8(x) => x.checked_neg().map(Val::I8),
                Val::I16(x) => x.checked_neg().map(Val::I16),
                Val::I32(x) => x.checked_neg().map(Val::I32),
                Val::F32(x) => Some(Val::F32(-x)),
                Val::F64(x) => Some(Val::F64(-x)),
                x => x.as_i64()?.checked_neg().map(Val::Int),
            };
            stack.push(res.ok_or_else(|| RuntimeTrap::error("integer overflow in unary `-`"))?);
        }
        Op::Min => {
            let b = pop(stack)?;
            let a = pop(stack)?;
            let v = match (a, b) {
                (Val::I8(x), Val::I8(y)) => Val::I8(x.min(y)),
                (Val::I16(x), Val::I16(y)) => Val::I16(x.min(y)),
                (Val::I32(x), Val::I32(y)) => Val::I32(x.min(y)),
                (Val::U8(x), Val::U8(y)) => Val::U8(x.min(y)),
                (Val::U16(x), Val::U16(y)) => Val::U16(x.min(y)),
                (Val::U32(x), Val::U32(y)) => Val::U32(x.min(y)),
                (Val::U64(x), Val::U64(y)) => Val::U64(x.min(y)),
                (Val::F32(x), Val::F32(y)) => {
                    let v = if x == y { f32::from_bits(x.to_bits() | y.to_bits()) } else { x.min(y) };
                    Val::F32(v)
                }
                (Val::F64(x), Val::F64(y)) => {
                    let v = if x == y { f64::from_bits(x.to_bits() | y.to_bits()) } else { x.min(y) };
                    Val::F64(v)
                }
                (x, y) => Val::Int(x.as_i64()?.min(y.as_i64()?)),
            };
            stack.push(v);
        }
        Op::Max => {
            let b = pop(stack)?;
            let a = pop(stack)?;
            let v = match (a, b) {
                (Val::I8(x), Val::I8(y)) => Val::I8(x.max(y)),
                (Val::I16(x), Val::I16(y)) => Val::I16(x.max(y)),
                (Val::I32(x), Val::I32(y)) => Val::I32(x.max(y)),
                (Val::U8(x), Val::U8(y)) => Val::U8(x.max(y)),
                (Val::U16(x), Val::U16(y)) => Val::U16(x.max(y)),
                (Val::U32(x), Val::U32(y)) => Val::U32(x.max(y)),
                (Val::U64(x), Val::U64(y)) => Val::U64(x.max(y)),
                (Val::F32(x), Val::F32(y)) => {
                    let v = if x == y { f32::from_bits(x.to_bits() & y.to_bits()) } else { x.max(y) };
                    Val::F32(v)
                }
                (Val::F64(x), Val::F64(y)) => {
                    let v = if x == y { f64::from_bits(x.to_bits() & y.to_bits()) } else { x.max(y) };
                    Val::F64(v)
                }
                (x, y) => Val::Int(x.as_i64()?.max(y.as_i64()?)),
            };
            stack.push(v);
        }
        Op::Clamp => {
            let hi = pop(stack)?;
            let lo = pop(stack)?;
            let x = pop(stack)?;
            let v = match (x, lo, hi) {
                (Val::I8(a), Val::I8(b), Val::I8(c)) => Val::I8(a.max(b).min(c)),
                (Val::I16(a), Val::I16(b), Val::I16(c)) => Val::I16(a.max(b).min(c)),
                (Val::I32(a), Val::I32(b), Val::I32(c)) => Val::I32(a.max(b).min(c)),
                (Val::U8(a), Val::U8(b), Val::U8(c)) => Val::U8(a.max(b).min(c)),
                (Val::U16(a), Val::U16(b), Val::U16(c)) => Val::U16(a.max(b).min(c)),
                (Val::U32(a), Val::U32(b), Val::U32(c)) => Val::U32(a.max(b).min(c)),
                (Val::U64(a), Val::U64(b), Val::U64(c)) => Val::U64(a.max(b).min(c)),
                (Val::F32(a), Val::F32(b), Val::F32(c)) => {
                    let m = if a == b { f32::from_bits(a.to_bits() & b.to_bits()) } else { a.max(b) };
                    let r = if m == c { f32::from_bits(m.to_bits() | c.to_bits()) } else { m.min(c) };
                    Val::F32(r)
                }
                (Val::F64(a), Val::F64(b), Val::F64(c)) => {
                    let m = if a == b { f64::from_bits(a.to_bits() & b.to_bits()) } else { a.max(b) };
                    let r = if m == c { f64::from_bits(m.to_bits() | c.to_bits()) } else { m.min(c) };
                    Val::F64(r)
                }
                (a, b, c) => Val::Int(a.as_i64()?.max(b.as_i64()?).min(c.as_i64()?)),
            };
            stack.push(v);
        }
        Op::Sin => {
            let a = pop(stack)?;
            match a {
                Val::F64(x) => stack.push(Val::F64(x.sin())),
                _ => return Err(RuntimeTrap::error("sin expects f64")),
            }
        }
        Op::Cos => {
            let a = pop(stack)?;
            match a {
                Val::F64(x) => stack.push(Val::F64(x.cos())),
                _ => return Err(RuntimeTrap::error("cos expects f64")),
            }
        }
        Op::Sqrt => {
            let a = pop(stack)?;
            let v = match a {
                Val::F32(x) => Val::F32(x.sqrt()),
                Val::F64(x) => Val::F64(x.sqrt()),
                _ => return Err(RuntimeTrap::error("sqrt expects float")),
            };
            stack.push(v);
        }
        Op::Abs => {
            let a = pop(stack)?;
            let v = match a {
                Val::I8(x) => x.checked_abs().map(Val::I8),
                Val::I16(x) => x.checked_abs().map(Val::I16),
                Val::I32(x) => x.checked_abs().map(Val::I32),
                Val::Int(x) => x.checked_abs().map(Val::Int),
                Val::F32(x) => Some(Val::F32(x.abs())),
                Val::F64(x) => Some(Val::F64(x.abs())),
                _ => return Err(RuntimeTrap::error("abs expects signed int or float")),
            };
            stack.push(v.ok_or_else(|| RuntimeTrap::error("integer overflow in abs"))?);
        }
        Op::Cast(kind) => {
            let a = pop(stack)?;
            stack.push(a.cast_num(*kind)?);
        }
        Op::MakeStruct(n) => {
            let start = stack.len().checked_sub(*n).ok_or_else(|| RuntimeTrap::error("missing operands"))?;
            let fields = rt.fields(stack.drain(start..).collect())?;
            stack.push(Val::Struct(fields));
        }
        Op::GetField(idx) => {
            let value = match pop(stack)? {
                Val::Struct(fields) => fields.values.get(*idx).cloned().ok_or_else(|| RuntimeTrap::error("invalid field access"))?,
                _ => return Err(RuntimeTrap::error("expected struct")),
            };
            stack.push(value);
        }
        Op::GetArenaField(layout, offset) => {
            let Val::ArenaRef(handle) = pop(stack)? else {
                return Err(RuntimeTrap::error("expected arena reference"));
            };
            stack.push(rt.arena.read_field(handle, *offset, layout)?);
        }
        Op::SetField(idx) => {
            let Val::Struct(fields) = pop(stack)? else { return Err(RuntimeTrap::error("expected struct")) };
            let val = pop(stack)?;
            let mut values = fields.values.clone();
            *values.get_mut(*idx).ok_or_else(|| RuntimeTrap::error("invalid field assignment"))? = val;
            stack.push(Val::Struct(rt.fields(values)?));
        }
        Op::MakeEnum(ei, vi, arity) => {
            let start = stack.len().checked_sub(*arity).ok_or_else(|| RuntimeTrap::error("missing operands"))?;
            let fields = rt.fields(stack.drain(start..).collect())?;
            stack.push(Val::Enum(*ei, *vi, fields));
        }
        Op::CheckVariant(ei, vi, target) => {
            let v = pop(stack)?;
            let matched = matches!(v, Val::Enum(e, tag, _) if e == *ei && tag == *vi);
            if !matched {
                return Ok(Some(*target));
            }
        }
        Op::ExtractVariantField(idx) => {
            let Val::Enum(_, _, fields) = pop(stack)? else { return Err(RuntimeTrap::error("expected enum")) };
            let value = fields.values.get(*idx).ok_or_else(|| RuntimeTrap::error("invalid field access"))?;
            stack.push(value.clone());
        }
        Op::MakeOk => {
            let v = pop(stack)?;
            stack.push(Val::Ok(Box::new(v)));
        }
        Op::MakeErr => {
            let v = pop(stack)?;
            stack.push(Val::Err(Box::new(v)));
        }
        Op::MakeSome => {
            let v = pop(stack)?;
            stack.push(Val::Some(Box::new(v)));
        }
        Op::MakeNone => stack.push(Val::None),
        Op::CheckOk(target) => {
            if !matches!(pop(stack)?, Val::Ok(_)) {
                return Ok(Some(*target));
            }
        }
        Op::CheckErr(target) => {
            if !matches!(pop(stack)?, Val::Err(_)) {
                return Ok(Some(*target));
            }
        }
        Op::CheckSome(target) => {
            if !matches!(pop(stack)?, Val::Some(_)) {
                return Ok(Some(*target));
            }
        }
        Op::CheckNone(target) => {
            if !matches!(pop(stack)?, Val::None) {
                return Ok(Some(*target));
            }
        }
        Op::UnwrapPayload => {
            let inner = match pop(stack)? {
                Val::Ok(v) | Val::Err(v) | Val::Some(v) => *v,
                _ => return Err(RuntimeTrap::error("expected Ok, Err, or Some")),
            };
            stack.push(inner);
        }
        Op::TryUnwrap(target) => {
            match pop(stack)? {
                Val::Ok(v) | Val::Some(v) => stack.push(*v),
                err @ Val::Err(_) => {
                    stack.push(err);
                    return Ok(Some(*target));
                }
                Val::None => {
                    stack.push(Val::None);
                    return Ok(Some(*target));
                }
                _ => return Err(RuntimeTrap::error("expected Result or Option in `?`")),
            }
        }
        Op::IsOk => {
            let b = matches!(pop(stack)?, Val::Ok(_));
            stack.push(Val::Bool(b));
        }
        Op::IsErr => {
            let b = matches!(pop(stack)?, Val::Err(_));
            stack.push(Val::Bool(b));
        }
        Op::IsSome => {
            let b = matches!(pop(stack)?, Val::Some(_));
            stack.push(Val::Bool(b));
        }
        Op::IsNone => {
            let b = matches!(pop(stack)?, Val::None);
            stack.push(Val::Bool(b));
        }
        Op::CheckInt(n, target) => {
            if pop(stack)?.as_i64()? != *n {
                return Ok(Some(*target));
            }
        }
        Op::CheckBool(b, target) => {
            if pop(stack)?.as_bool()? != *b {
                return Ok(Some(*target));
            }
        }
        Op::View(op) => op.run(stack, rt)?,
        Op::Simd(op) => op.run(stack, &mut rt.arena)?,
        Op::ArenaObject(layout_id, Some(count)) => {
            let start = stack.len().checked_sub(*count).ok_or_else(|| RuntimeTrap::error("missing operands"))?;
            let layout = &m.arena_layouts[*layout_id as usize];
            let value = rt.arena.object(*layout_id, layout, &stack[start..])?;
            stack.truncate(start);
            stack.push(value);
        }
        Op::ArenaObject(layout_id, None) => {
            let Val::Struct(fields) = pop(stack)? else {
                return Err(RuntimeTrap::error("expected struct"));
            };
            let layout = &m.arena_layouts[*layout_id as usize];
            stack.push(rt.arena.object(*layout_id, layout, &fields.values)?);
        }
        Op::ArenaList(layout) => {
            let cap = pop(stack)?.as_i64()?;
            stack.push(rt.arena.new_list(cap, layout)?);
        }
        Op::MakeArray(n) => {
            rt.charge_heap(n.saturating_mul(16))?;
            let start = stack.len().checked_sub(*n).ok_or_else(|| RuntimeTrap::error("missing operands"))?;
            let items = stack.drain(start..).collect();
            stack.push(Val::Array(Arc::new(items)));
        }
        Op::RepeatArray(n) => {
            let value = pop(stack)?;
            rt.charge_heap(n.saturating_mul(16))?;
            stack.push(Val::Array(Arc::new(vec![value; *n])));
        }
        Op::MakeList(n) => {
            rt.charge_heap(n.saturating_mul(16))?;
            let start = stack.len().checked_sub(*n).ok_or_else(|| RuntimeTrap::error("missing operands"))?;
            let items: Vec<Val> = stack.drain(start..).collect();
            stack.push(Val::List(Arc::new(Mutex::new(items))));
        }
        Op::MakeBoolList(n) => {
            rt.charge_heap(*n)?;
            let start = stack.len().checked_sub(*n).ok_or_else(|| RuntimeTrap::error("missing operands"))?;
            let mut items = Vec::with_capacity(*n);
            for v in stack.drain(start..) {
                items.push(v.as_bool()?);
            }
            stack.push(Val::BoolList(Arc::new(Mutex::new(items))));
        }
        Op::MakeMap(n) => {
            let start = stack.len().checked_sub(*n * 2).ok_or_else(|| RuntimeTrap::error("missing operands"))?;
            let pairs: Vec<Val> = stack.drain(start..).collect();
            rt.charge_heap(n.saturating_mul(64))?;
            let mut map = VmMap::new();
            let capacity = map.capacity_for(*n as i64).ok_or_else(|| RuntimeTrap::error("map capacity overflow"))?;
            rt.charge_heap(map.additional_bytes(capacity))?;
            map.try_reserve(capacity).map_err(|_| RuntimeTrap::error("out of memory"))?;
            let mut it = pairs.into_iter();
            while let (Some(k), Some(v)) = (it.next(), it.next()) {
                map.insert(MapKey::from_val(&k)?, v);
            }
            stack.push(Val::Map(Arc::new(Mutex::new(map))));
        }
        Op::MapSet => {
            let val = pop(stack)?;
            let key = pop(stack)?;
            let Val::Map(map) = pop(stack)? else { return Err(RuntimeTrap::error("expected map")) };
            let mk = MapKey::from_val(&key)?;
            let mut g = map.lock().unwrap();
            if !g.entries.contains_key(&mk) {
                g.reserve_for_insert(rt)?;
            }
            g.insert(mk, val);
            stack.push(Val::Void);
        }
        Op::MapAdd => {
            let delta = pop(stack)?;
            let key = pop(stack)?;
            let Val::Map(map) = pop(stack)? else { return Err(RuntimeTrap::error("expected map")) };
            let mk = MapKey::from_val(&key)?;
            let mut g = map.lock().unwrap();
            if let Some(existing) = g.entries.get_mut(&mk) {
                *existing = add_values(existing.clone(), delta)?;
            } else {
                g.reserve_for_insert(rt)?;
                g.insert(mk, delta);
            }
            stack.push(Val::Void);
        }
        Op::MapGet => {
            let key = pop(stack)?;
            let Val::Map(map) = pop(stack)? else { return Err(RuntimeTrap::error("expected map")) };
            let mk = MapKey::from_val(&key)?;
            let out = match map.lock().unwrap().entries.get(&mk) {
                Some(v) => Val::Some(Box::new(v.clone())),
                None => Val::None,
            };
            stack.push(out);
        }
        Op::MapContains => {
            let key = pop(stack)?;
            let Val::Map(map) = pop(stack)? else { return Err(RuntimeTrap::error("expected map")) };
            let mk = MapKey::from_val(&key)?;
            let found = map.lock().unwrap().entries.contains_key(&mk);
            stack.push(Val::Bool(found));
        }
        Op::MapRemove => {
            let key = pop(stack)?;
            let Val::Map(map) = pop(stack)? else { return Err(RuntimeTrap::error("expected map")) };
            let mk = MapKey::from_val(&key)?;
            map.lock().unwrap().entries.remove(&mk);
            stack.push(Val::Void);
        }
        Op::MapKeys => {
            let Val::Map(map) = pop(stack)? else { return Err(RuntimeTrap::error("expected map")) };
            let g = map.lock().unwrap();
            rt.charge_heap(g.entries.len().saturating_mul(16))?;
            rt.charge_fuel(g.entries.len() as u64)?;
            let keys = g.iter().map(|(k, _)| k.to_val()).collect();
            stack.push(Val::List(Arc::new(Mutex::new(keys))));
        }
        Op::MapValues => {
            let Val::Map(map) = pop(stack)? else { return Err(RuntimeTrap::error("expected map")) };
            let g = map.lock().unwrap();
            rt.charge_heap(g.entries.len().saturating_mul(16))?;
            rt.charge_fuel(g.entries.len() as u64)?;
            let vals = g.iter().map(|(_, v)| v.clone()).collect();
            stack.push(Val::List(Arc::new(Mutex::new(vals))));
        }
        Op::MapCopy => {
            let Val::Map(map) = pop(stack)? else { return Err(RuntimeTrap::error("expected map")) };
            let map = map.lock().unwrap();
            let capacity = if map.entries.is_empty() { 0 } else { map.capacity };
            rt.charge_heap(size_of::<VmMap>().saturating_add(VmMap::new().additional_bytes(capacity)))?;
            let cloned = if capacity == 0 { VmMap::new() } else { map.clone() };
            rt.charge_fuel(cloned.entries.len() as u64)?;
            stack.push(Val::Map(Arc::new(Mutex::new(cloned))));
        }
        Op::MapReserve => {
            let total = pop(stack)?.as_i64()?;
            let Val::Map(map) = pop(stack)? else { return Err(RuntimeTrap::error("expected map")) };
            let mut map = map.lock().unwrap();
            let error = if let Some(capacity) = map.capacity_for(total) {
                let bytes = map.additional_bytes(capacity);
                rt.check_growth(bytes)?;
                match map.try_reserve(capacity) {
                    Ok(()) => {
                        rt.charge_heap(bytes)?;
                        None
                    }
                    Err(_) => Some("out of memory"),
                }
            } else {
                Some("invalid map capacity")
            };
            stack.push(match error {
                Some(message) => Val::Err(Box::new(Val::Str(message.into()))),
                None => Val::Ok(Box::new(Val::Bool(true))),
            });
        }
        Op::MapCapacity => {
            let Val::Map(map) = pop(stack)? else { return Err(RuntimeTrap::error("expected map")) };
            stack.push(Val::Int(map.lock().unwrap().capacity as i64));
        }
        Op::SetNew => {
            rt.charge_heap(size_of::<BTreeSet<MapKey>>())?;
            stack.push(Val::Set(Arc::new(Mutex::new(BTreeSet::new()))));
        }
        Op::SetInsert => {
            let key = pop(stack)?;
            let Val::Set(set) = pop(stack)? else { return Err(RuntimeTrap::error("expected set")) };
            let mk = MapKey::from_val(&key)?;
            let inserted = set.lock().unwrap().insert(mk);
            if inserted {
                rt.charge_heap(32)?;
            }
            stack.push(Val::Bool(inserted));
        }
        Op::SetContains => {
            let key = pop(stack)?;
            let Val::Set(set) = pop(stack)? else { return Err(RuntimeTrap::error("expected set")) };
            let mk = MapKey::from_val(&key)?;
            let found = set.lock().unwrap().contains(&mk);
            stack.push(Val::Bool(found));
        }
        Op::SetRemove => {
            let key = pop(stack)?;
            let Val::Set(set) = pop(stack)? else { return Err(RuntimeTrap::error("expected set")) };
            let mk = MapKey::from_val(&key)?;
            let removed = set.lock().unwrap().remove(&mk);
            stack.push(Val::Bool(removed));
        }
        Op::SetItems => {
            let Val::Set(set) = pop(stack)? else { return Err(RuntimeTrap::error("expected set")) };
            let g = set.lock().unwrap();
            rt.charge_heap(g.len().saturating_mul(16))?;
            rt.charge_fuel(g.len() as u64)?;
            let items = g.iter().map(MapKey::to_val).collect();
            stack.push(Val::List(Arc::new(Mutex::new(items))));
        }
        Op::SetCopy => {
            let Val::Set(set) = pop(stack)? else { return Err(RuntimeTrap::error("expected set")) };
            let cloned = set.lock().unwrap().clone();
            rt.charge_heap(size_of::<BTreeSet<MapKey>>().saturating_add(cloned.len().saturating_mul(32)))?;
            rt.charge_fuel(cloned.len() as u64)?;
            stack.push(Val::Set(Arc::new(Mutex::new(cloned))));
        }
        Op::TableNew => {
            rt.charge_heap(size_of::<Vec<Val>>())?;
            stack.push(Val::Table(Arc::new(Mutex::new(Vec::new()))));
        }
        Op::TableAdd => {
            let val = pop(stack)?;
            let Val::Table(items) = pop(stack)? else { return Err(RuntimeTrap::error("expected Table")) };
            let mut g = items.lock().unwrap();
            if g.len() >= u32::MAX as usize {
                return Err(RuntimeTrap::error("table capacity overflow"));
            }
            let idx = g.len() as u32;
            rt.charge_heap(size_of::<Val>())?;
            g.push(val);
            stack.push(Val::Idx(idx));
        }
        Op::TableCopy => {
            let Val::Table(items) = pop(stack)? else { return Err(RuntimeTrap::error("expected Table")) };
            let cloned = items.lock().unwrap().clone();
            rt.charge_heap(size_of::<Vec<Val>>().saturating_add(cloned.len().saturating_mul(size_of::<Val>())))?;
            rt.charge_fuel(cloned.len() as u64)?;
            stack.push(Val::Table(Arc::new(Mutex::new(cloned))));
        }
        Op::IdxRaw => {
            let Val::Idx(n) = pop(stack)? else { return Err(RuntimeTrap::error("expected Idx")) };
            stack.push(Val::U32(n));
        }
        Op::ViewCheck => {
            let end = pop(stack)?.as_i64()?;
            let start = pop(stack)?.as_i64()?;
            let len = match pop(stack)? {
                Val::List(items) => items.lock().unwrap().len(),
                Val::BoolList(items) => items.lock().unwrap().len(),
                Val::ArenaList(list) => list.len(&rt.arena),
                _ => return Err(RuntimeTrap::error("expected list")),
            };
            let len_i64 = len as i64;
            if start < 0 || start > len_i64 {
                return Err(RuntimeTrap::invalid_access(start, len));
            }
            if end < start || end > len_i64 {
                return Err(RuntimeTrap::invalid_access(end, len));
            }
            stack.push(Val::Void);
        }
        Op::Index => {
            let index = pop(stack)?.as_i64()?;
            let idx = usize::try_from(index).unwrap_or(usize::MAX);
            match pop(stack)? {
                Val::List(items) | Val::Table(items) => {
                    let g = items.lock().unwrap();
                    match g.get(idx) {
                        Some(v) => stack.push(v.clone()),
                        None => return Err(RuntimeTrap::invalid_access(index, g.len())),
                    }
                }
                Val::BoolList(items) => {
                    let g = items.lock().unwrap();
                    match g.get(idx) {
                        Some(&v) => stack.push(Val::Bool(v)),
                        None => return Err(RuntimeTrap::invalid_access(index, g.len())),
                    }
                }
                Val::ArenaList(list) => {
                    stack.push(rt.arena.list_get(&list, index)?);
                }
                Val::Array(items) => {
                    let value = items.get(idx).ok_or_else(|| RuntimeTrap::invalid_access(index, items.len()))?;
                    stack.push(value.clone());
                }
                Val::View(view) => stack.push(Val::U8(view.get(index, &rt.arena)?)),
                Val::Bytes(data, range) => {
                    match data[range.clone()].get(idx) {
                        Some(&v) => stack.push(Val::Int(i64::from(v))),
                        None => return Err(RuntimeTrap::invalid_access(index, range.len())),
                    }
                }
                _ => return Err(RuntimeTrap::error("expected list, table, or bytes")),
            }
        }
        Op::IndexSet | Op::IndexReplace => {
            let val = pop(stack)?;
            let index = pop(stack)?.as_i64()?;
            let mut seq = pop(stack)?;
            let idx = usize::try_from(index).unwrap_or(usize::MAX);
            match &mut seq {
                Val::List(items) | Val::Table(items) => {
                    let mut slots = items.lock().unwrap();
                    if idx >= slots.len() {
                        return Err(RuntimeTrap::invalid_access(index, slots.len()));
                    }
                    slots[idx] = val;
                }
                Val::BoolList(items) => {
                    let b = val.as_bool()?;
                    let mut slots = items.lock().unwrap();
                    if idx >= slots.len() {
                        return Err(RuntimeTrap::invalid_access(index, slots.len()));
                    }
                    slots[idx] = b;
                }
                Val::ArenaList(list) => {
                    let index = Arena::list_index(list, &rt.arena, index)?;
                    list.write(&mut rt.arena, index, &val);
                }
                Val::Array(items) if matches!(op, Op::IndexReplace) => {
                    if idx >= items.len() {
                        return Err(RuntimeTrap::invalid_access(index, items.len()));
                    }
                    if Arc::strong_count(items) > 1 {
                        rt.charge_heap(items.len().saturating_mul(16))?;
                    }
                    Arc::make_mut(items)[idx] = val;
                }
                _ => return Err(RuntimeTrap::error("expected list, fixed array, or table")),
            }
            if matches!(op, Op::IndexReplace) {
                stack.push(seq);
            }
        }
        Op::ListSlice => {
            let end = pop(stack)?.as_i64()?;
            let start = pop(stack)?.as_i64()?;
            let value = rt.list_slice(pop(stack)?, start, end)?;
            stack.push(value);
        }
        Op::ArenaSlice(elem_bytes) => {
            let init = pop(stack)?;
            let raw_n = pop(stack)?.as_i64()?;
            if raw_n < 0 {
                return Err(RuntimeTrap::ArenaOom(format!("negative arena slice length: {raw_n}")));
            }
            let n = raw_n as usize;
            let bytes = match n.checked_mul(*elem_bytes) {
                Some(b) => b,
                None => {
                    return Err(RuntimeTrap::ArenaOom(format!("arena slice overflow for {n} elements")));
                }
            };
            rt.arena.charge(bytes, *elem_bytes).map_err(RuntimeTrap::ArenaOom)?;
            rt.charge_fuel(n as u64)?;
            let mut values = reserve_values(n)?;
            values.resize(n, init);
            stack.push(Val::List(Arc::new(Mutex::new(values))));
        }
        Op::PoolNew(elem_bytes) => {
            let raw_cap = pop(stack)?.as_i64()?;
            let cap = u32::try_from(raw_cap)
                .map_err(|_| RuntimeTrap::ArenaOom(format!("invalid Pool capacity: {raw_cap}")))? as usize;
            let per_slot = elem_bytes.saturating_add(9);
            let bytes = match cap.checked_mul(per_slot).and_then(|b| b.checked_add(32)) {
                Some(b) => b,
                None => {
                    return Err(RuntimeTrap::ArenaOom(format!("Pool capacity overflow for {cap} slots")));
                }
            };
            rt.charge_heap(bytes)?;
            rt.charge_fuel(cap as u64)?;
            let mut slots = reserve_values(cap)?;
            slots.resize(cap, Val::Void);
            let inner = PoolInner {
                slots,
                gens: vec![1u32; cap],
                occupied: vec![false; cap],
                free_list: Vec::new(),
                bump: 0,
                len: 0,
                cap,
            };
            stack.push(Val::Pool(Arc::new(Mutex::new(inner))));
        }
        Op::PoolInsert => {
            let val = pop(stack)?;
            let Val::Pool(pool) = pop(stack)? else { return Err(RuntimeTrap::error("expected Pool")) };
            let mut g = pool.lock().unwrap();
            if g.len >= g.cap {
                stack.push(Val::None);
            } else {
                let idx = if let Some(f) = g.free_list.pop() {
                    f as usize
                } else {
                    let b = g.bump;
                    g.bump += 1;
                    b
                };
                g.slots[idx] = val;
                g.occupied[idx] = true;
                let generation = g.gens[idx];
                g.len += 1;
                stack.push(Val::Some(Box::new(Val::Id(idx as u32, generation))));
            }
        }
        Op::PoolGet => {
            let Val::Id(idx, generation) = pop(stack)? else { return Err(RuntimeTrap::error("expected Id")) };
            let Val::Pool(pool) = pop(stack)? else { return Err(RuntimeTrap::error("expected Pool")) };
            let g = pool.lock().unwrap();
            let i = idx as usize;
            if i < g.cap && g.occupied[i] && g.gens[i] == generation {
                stack.push(Val::Some(Box::new(g.slots[i].clone())));
            } else {
                stack.push(Val::None);
            }
        }
        Op::PoolSet => {
            let val = pop(stack)?;
            let Val::Id(idx, generation) = pop(stack)? else { return Err(RuntimeTrap::error("expected Id")) };
            let Val::Pool(pool) = pop(stack)? else { return Err(RuntimeTrap::error("expected Pool")) };
            let mut g = pool.lock().unwrap();
            let i = idx as usize;
            if i < g.cap && g.occupied[i] && g.gens[i] == generation {
                g.slots[i] = val;
                stack.push(Val::Bool(true));
            } else {
                stack.push(Val::Bool(false));
            }
        }
        Op::PoolRemove => {
            let Val::Id(idx, generation) = pop(stack)? else { return Err(RuntimeTrap::error("expected Id")) };
            let Val::Pool(pool) = pop(stack)? else { return Err(RuntimeTrap::error("expected Pool")) };
            let mut g = pool.lock().unwrap();
            let i = idx as usize;
            if i < g.cap && g.occupied[i] && g.gens[i] == generation {
                let removed = std::mem::replace(&mut g.slots[i], Val::Void);
                g.occupied[i] = false;
                let next_gen = g.gens[i].wrapping_add(1);
                g.gens[i] = if next_gen == 0 { 1 } else { next_gen };
                g.free_list.push(idx);
                g.len -= 1;
                stack.push(Val::Some(Box::new(removed)));
            } else {
                stack.push(Val::None);
            }
        }
        Op::PoolLen => {
            let Val::Pool(pool) = pop(stack)? else { return Err(RuntimeTrap::error("expected Pool")) };
            let len = pool.lock().unwrap().len as i64;
            stack.push(Val::Int(len));
        }
        Op::PoolCap => {
            let Val::Pool(pool) = pop(stack)? else { return Err(RuntimeTrap::error("expected Pool")) };
            let cap = pool.lock().unwrap().cap as i64;
            stack.push(Val::Int(cap));
        }
        Op::IdIndex => {
            let Val::Id(idx, _) = pop(stack)? else { return Err(RuntimeTrap::error("expected Id")) };
            stack.push(Val::Int(idx as i64));
        }
        Op::IdGen => {
            let Val::Id(_, generation) = pop(stack)? else { return Err(RuntimeTrap::error("expected Id")) };
            stack.push(Val::Int(generation as i64));
        }
        Op::HostLog => {
            let v = pop(stack)?.as_i64()?;
            if rt.captured_output.is_some() {
                let text = v.to_string();
                rt.charge_heap(text.len())?;
                if let Some(output) = &mut rt.captured_output {
                    output.push(text);
                }
            } else if allow_io {
                println!("{v}");
            }
            stack.push(Val::Void);
        }
        Op::Len => {
            let n = match pop(stack)? {
                Val::List(items) | Val::Table(items) => items.lock().unwrap().len() as i64,
                Val::BoolList(items) => items.lock().unwrap().len() as i64,
                Val::ArenaList(list) => list.len(&rt.arena) as i64,
                Val::Map(map) => map.lock().unwrap().entries.len() as i64,
                Val::Set(set) => set.lock().unwrap().len() as i64,
                Val::Bytes(_, range) => range.len() as i64,
                Val::Str(s) => s.len() as i64,
                Val::StrBuf(sb) => sb.lock().unwrap().len() as i64,
                _ => return Err(RuntimeTrap::error("expected a collection for len")),
            };
            stack.push(Val::Int(n));
        }
        Op::ListPush => {
            let val = pop(stack)?;
            match pop(stack)? {
                Val::List(items) => {
                    rt.charge_heap(16)?;
                    items.lock().unwrap().push(val);
                }
                Val::BoolList(items) => {
                    rt.charge_heap(1)?;
                    items.lock().unwrap().push(val.as_bool()?);
                }
                Val::ArenaList(list) => rt.arena.list_push(&list, &val)?,
                _ => return Err(RuntimeTrap::error("expected list")),
            }
            stack.push(Val::Void);
        }
        Op::ListPop => {
            let popped = match pop(stack)? {
                Val::List(items) => items.lock().unwrap().pop(),
                Val::BoolList(items) => items.lock().unwrap().pop().map(Val::Bool),
                Val::ArenaList(list) => rt.arena.list_pop(&list)?,
                _ => return Err(RuntimeTrap::error("expected list")),
            };
            stack.push(match popped {
                Some(v) => Val::Some(Box::new(v)),
                None => Val::None,
            });
        }
        Op::ListCopy => {
            match pop(stack)? {
                Val::BoolList(items) => {
                    let cloned = items.lock().unwrap().clone();
                    rt.charge_heap(cloned.len())?;
                    rt.charge_fuel(cloned.len() as u64)?;
                    stack.push(Val::BoolList(Arc::new(Mutex::new(cloned))));
                }
                other => {
                    let cloned = rt.list_snapshot(other)?;
                    rt.charge_heap(cloned.len().saturating_mul(16))?;
                    rt.charge_fuel(cloned.len() as u64)?;
                    stack.push(Val::List(Arc::new(Mutex::new(cloned))));
                }
            }
        }
        Op::ListExtend => {
            let other = pop(stack)?;
            match pop(stack)? {
                Val::ArenaList(list) => rt.extend_arena_list(&list, other)?,
                Val::BoolList(items) => match other {
                    Val::BoolList(other) if Arc::ptr_eq(&items, &other) => {
                        let mut values = items.lock().unwrap();
                        let n = values.len();
                        rt.charge_heap(n)?;
                        rt.charge_fuel(n as u64)?;
                        values.extend_from_within(..n);
                    }
                    Val::BoolList(other) => {
                        let snapshot = other.lock().unwrap().clone();
                        rt.charge_heap(snapshot.len())?;
                        rt.charge_fuel(snapshot.len() as u64)?;
                        items.lock().unwrap().extend_from_slice(&snapshot);
                    }
                    other => {
                        let snapshot = rt.list_snapshot(other)?;
                        rt.charge_heap(snapshot.len())?;
                        rt.charge_fuel(snapshot.len() as u64)?;
                        let mut bools = Vec::with_capacity(snapshot.len());
                        for v in snapshot {
                            bools.push(v.as_bool()?);
                        }
                        items.lock().unwrap().extend_from_slice(&bools);
                    }
                },
                Val::List(items) => match other {
                    Val::List(other) if Arc::ptr_eq(&items, &other) => {
                        let mut values = items.lock().unwrap();
                        let n = values.len();
                        rt.charge_heap(n.saturating_mul(16))?;
                        rt.charge_fuel(n as u64)?;
                        values.reserve(n);
                        for i in 0..n {
                            let value = values[i].clone();
                            values.push(value);
                        }
                    }
                    other => {
                        let snapshot = rt.list_snapshot(other)?;
                        rt.charge_heap(snapshot.len().saturating_mul(16))?;
                        rt.charge_fuel(snapshot.len() as u64)?;
                        items.lock().unwrap().extend(snapshot);
                    }
                },
                _ => return Err(RuntimeTrap::error("expected list")),
            }
            stack.push(Val::Void);
        }
        Op::ToLeBytes => {
            let v = pop(stack)?;
            let bytes: Vec<Val> = match v {
                Val::U32(x) => x.to_le_bytes().into_iter().map(Val::U8).collect(),
                Val::U64(x) => x.to_le_bytes().into_iter().map(Val::U8).collect(),
                Val::I32(x) => x.to_le_bytes().into_iter().map(Val::U8).collect(),
                Val::Int(x) => x.to_le_bytes().into_iter().map(Val::U8).collect(),
                Val::F32(x) => x.to_le_bytes().into_iter().map(Val::U8).collect(),
                Val::F64(x) => x.to_le_bytes().into_iter().map(Val::U8).collect(),
                _ => return Err(RuntimeTrap::error("expected numeric value for to_le_bytes")),
            };
            rt.charge_heap(bytes.len().saturating_mul(8))?;
            stack.push(Val::List(Arc::new(Mutex::new(bytes))));
        }
        Op::F32ToBits => {
            let Val::F32(x) = pop(stack)? else { return Err(RuntimeTrap::error("expected f32")) };
            stack.push(Val::U32(x.to_bits()));
        }
        Op::F64ToBits => {
            let Val::F64(x) = pop(stack)? else { return Err(RuntimeTrap::error("expected f64")) };
            stack.push(Val::U64(x.to_bits()));
        }
        Op::F32FromBits => {
            let Val::U32(b) = pop(stack)? else { return Err(RuntimeTrap::error("expected u32")) };
            stack.push(Val::F32(f32::from_bits(b)));
        }
        Op::F64FromBits => {
            let Val::U64(b) = pop(stack)? else { return Err(RuntimeTrap::error("expected u64")) };
            stack.push(Val::F64(f64::from_bits(b)));
        }
        Op::ListSum => {
            let items = rt.list_snapshot(pop(stack)?)?;
            rt.charge_fuel(items.len() as u64)?;
            rt.charge_fuel(items.len() as u64)?;
            let total = items.iter().try_fold(0i64, |a, b| {
                a.checked_add(b.as_i64()?).ok_or_else(|| RuntimeTrap::error("integer overflow in `sum`"))
            })?;
            stack.push(Val::Int(total));
        }
        Op::Range(has_start) => {
            let end = pop(stack)?.as_i64()?;
            let start = if *has_start { pop(stack)?.as_i64()? } else { 0 };
            let count = end.saturating_sub(start).max(0) as usize;
            rt.charge_fuel(count as u64)?;
            rt.charge_heap(count.saturating_mul(16))?;
            let mut items = reserve_values(count)?;
            items.extend((start..end).map(Val::Int));
            stack.push(Val::List(Arc::new(Mutex::new(items))));
        }
        Op::BytesFromStr | Op::ArenaBytes => {
            let s = pop(stack)?;
            let bytes = s.as_str()?.as_bytes();
            if matches!(op, Op::ArenaBytes) {
                rt.arena.charge(bytes.len(), 1).map_err(RuntimeTrap::ArenaOom)?;
            } else {
                rt.charge_heap(bytes.len())?;
            }
            stack.push(Val::Bytes(Arc::from(bytes), 0..bytes.len()));
        }
        Op::ArenaEnter => rt.arena.enter(),
        Op::ArenaExit => rt.arena.exit(),
        Op::Slice => {
            let end = pop(stack)?.as_i64()?.max(0) as usize;
            let start = pop(stack)?.as_i64()?.max(0) as usize;
            let Val::Bytes(data, range) = pop(stack)? else { return Err(RuntimeTrap::error("expected bytes")) };
            let a = range.start + start.min(range.len());
            let b = range.start + end.min(range.len());
            stack.push(Val::Bytes(data, a..b.max(a)));
        }
        Op::FindByte(has_from) => {
            let from = if *has_from { pop(stack)?.as_i64()?.max(0) as usize } else { 0 };
            let needle = pop(stack)?.as_i64()? as u8;
            let Val::Bytes(data, range) = pop(stack)? else { return Err(RuntimeTrap::error("expected bytes")) };
            let slice = &data[range];
            let found = if from >= slice.len() {
                -1
            } else {
                slice[from..]
                    .iter()
                    .position(|&b| b == needle)
                    .map(|p| (from + p) as i64)
                    .unwrap_or(-1)
            };
            stack.push(Val::Int(found));
        }
        Op::BytesToStr => {
            match pop(stack)? {
                Val::Bytes(data, range) => {
                    let s = String::from_utf8_lossy(&data[range]).into_owned();
                    stack.push(Val::Str(s.into()));
                }
                Val::List(items) => {
                    let guard = items.lock().unwrap();
                    let mut bytes = Vec::with_capacity(guard.len());
                    for item in guard.iter() {
                        let Val::U8(b) = *item else {
                            return Err(RuntimeTrap::error("expected [u8]"));
                        };
                        bytes.push(b);
                    }
                    drop(guard);
                    rt.charge_heap(bytes.len())?;
                    match String::from_utf8(bytes) {
                        Ok(s) => stack.push(Val::Ok(Box::new(Val::Str(s.into())))),
                        Err(_) => stack.push(Val::Err(Box::new(Val::Str("invalid utf-8".into())))),
                    }
                }
                Val::ArenaList(list) => {
                    let len = list.len(&rt.arena);
                    let mut bytes = Vec::with_capacity(len);
                    for i in 0..len {
                        let Val::U8(b) = rt.arena.list_get(&list, i as i64)? else {
                            return Err(RuntimeTrap::error("expected [u8]"));
                        };
                        bytes.push(b);
                    }
                    rt.charge_heap(bytes.len())?;
                    match String::from_utf8(bytes) {
                        Ok(s) => stack.push(Val::Ok(Box::new(Val::Str(s.into())))),
                        Err(_) => stack.push(Val::Err(Box::new(Val::Str("invalid utf-8".into())))),
                    }
                }
                _ => return Err(RuntimeTrap::error("expected [u8]")),
            }
        }
        Op::StrToBytes => {
            let s = pop(stack)?;
            let raw = s.as_str()?.as_bytes();
            rt.charge_heap(raw.len())?;
            let mut items = reserve_values(raw.len())?;
            for &b in raw {
                items.push(Val::U8(b));
            }
            stack.push(Val::List(Arc::new(Mutex::new(items))));
        }
        Op::ArenaPos => stack.push(Val::Int(rt.arena.pos as i64)),
        Op::ArenaResets => stack.push(Val::Int(rt.arena.resets)),
        Op::ArenaHeapAllocs => stack.push(Val::Int(rt.arena.heap_allocs)),
        Op::ChanNew => {
            let cap = pop(stack)?.as_i64()?.max(0) as usize;
            rt.charge_heap(size_of::<Channel>().saturating_add(cap.saturating_mul(size_of::<Val>())))?;
            let channel = Channel::new(cap);
            if rt.fuel_limit.is_some() {
                rt.channels.push(Arc::downgrade(&channel));
            }
            stack.push(Val::Chan(channel));
        }
        Op::MutexNew => {
            let val = pop(stack)?;
            rt.charge_heap(size_of::<VmMutex>())?;
            stack.push(Val::Mutex(VmMutex::new(val)));
        }
        Op::DeepClone => {
            let val = pop(stack)?;
            let cloned = deep_clone_val(&val, rt, 0)?;
            stack.push(cloned);
        }
        Op::ScopeEnter => {
            rt.ensure_sched(m)?;
            rt.scopes.push(ScopeState::new());
        }
        Op::ScopeExit => {
            if let Some(scope) = rt.scopes.pop() {
                if rt.fuel_limit.is_some() {
                    let sched = rt.ensure_sched(m)?;
                    while scope.pending() {
                        rt.run_next_task(m, &sched)?;
                    }
                } else {
                    rt.trap = scope.wait_until(rt.deadline.map(|dl| (dl, rt.timeout_ms)));
                }
            }
        }
        Op::Spawn(fi, argc) => {
            let start = stack.len().checked_sub(*argc).ok_or_else(|| RuntimeTrap::error("missing operands"))?;
            let call_args: Vec<Val> = stack.drain(start..).collect();
            let sched = rt.ensure_sched(m)?;
            let Some(scope) = rt.scopes.last().cloned() else {
                return Err(RuntimeTrap::RuntimeError("spawn outside scope".into()));
            };
            rt.charge_heap(task_bytes(m.chunks[*fi].locals))?;
            sched.spawn_in_scope(m, *fi, call_args, allow_io, &scope);
        }
        Op::ParallelMap => {
            let cb = pop(stack)?;
            let snapshot: Vec<Val> = rt.list_snapshot(pop(stack)?)?;
            let vals = sched::parallel_map_vm(m, &snapshot, &cb)?;
            stack.push(Val::List(Arc::new(Mutex::new(vals))));
        }
        Op::ParallelMapWith => {
            let cb = pop(stack)?;
            let workers = pop(stack)?.as_i64()?;
            let snapshot: Vec<Val> = rt.list_snapshot(pop(stack)?)?;
            let vals = sched::parallel_map_with_vm(m, &snapshot, workers, &cb)?;
            stack.push(Val::List(Arc::new(Mutex::new(vals))));
        }
        Op::ParallelSum => {
            let cb = pop(stack)?;
            let n = pop(stack)?.as_i64()?;
            stack.push(Val::Int(sched::parallel_sum_vm(m, n, &cb)?));
        }
        Op::SchedExecuted => {
            let n = rt.sched.as_ref().map_or(0, |s| s.stats_executed());
            stack.push(Val::Int(n));
        }
        Op::SchedStolen => {
            let n = rt.sched.as_ref().map_or(0, |s| s.stats_stolen());
            stack.push(Val::Int(n));
        }
        Op::SchedWorkers => {
            let n = rt.sched.as_ref().map_or_else(sched::scheduler_width, |s| s.stats_workers());
            stack.push(Val::Int(n));
        }
        Op::CpuThreads => stack.push(Val::Int(sched::cpu_threads() as i64)),
        Op::ClockUs => stack.push(Val::Int(rt.start_time.elapsed().as_micros() as i64)),
        Op::NowMs => {
            let ms = match rt.fake_clock_ms {
                Some(t) => t,
                None => std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0),
            };
            stack.push(Val::Int(ms));
        }
        Op::SleepMs => {
            let ms = pop(stack)?.as_i64()?;
            if ms > 0 {
                if let Some(ref mut t) = rt.fake_clock_ms {
                    *t = t.saturating_add(ms);
                } else if let Some(deadline) = rt.deadline {
                    let dur = std::time::Duration::from_millis(ms as u64);
                    let now = Instant::now();
                    if now >= deadline {
                        return Err(RuntimeTrap::Timeout(rt.timeout_ms));
                    }
                    let rem = deadline.saturating_duration_since(now);
                    if dur >= rem {
                        std::thread::sleep(rem);
                        return Err(RuntimeTrap::Timeout(rt.timeout_ms));
                    }
                    std::thread::sleep(dur);
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(ms as u64));
                }
            }
            stack.push(Val::Void);
        }
        Op::AdvanceClock => {
            let delta = pop(stack)?.as_i64()?;
            if let Some(ref mut t) = rt.fake_clock_ms {
                if let Some(next) = t.checked_add(delta) {
                    *t = next;
                } else {
                    rt.trap = Some(RuntimeTrap::RuntimeError("clock overflow".into()));
                }
            }
            stack.push(Val::Void);
        }
        Op::CapturedOutput => {
            let joined = rt
                .captured_output
                .as_ref()
                .map(|lines| lines.join("\n"))
                .unwrap_or_default();
            stack.push(Val::Str(joined.into()));
        }
        Op::RuntimeStats => {
            let stats = format!(
                "{{\"rss_kb\":0,\"peak_rss_kb\":0,\"cpu_user_ms\":{},\"cpu_sys_ms\":0,\"open_fds\":0,\"fd_limit\":0,\"disk_free_mb\":0,\"disk_total_mb\":0,\"fibers_spawned\":0,\"fibers_done\":{},\"alloc_calls\":{},\"net_reqs\":0,\"lat_p50_us\":0,\"lat_p99_us\":0}}",
                rt.start_time.elapsed().as_millis(),
                rt.sched.as_ref().map_or(0, |s| s.stats_executed()),
                rt.sched.as_ref().map_or(0, |s| s.stats_workers()),
            );
            stack.push(Val::Str(stats.into()));
        }
        Op::FuzzInt => {
            let hi = pop(stack)?.as_i64()?;
            let lo = pop(stack)?.as_i64()?;
            if lo > hi {
                return Err(RuntimeTrap::RuntimeError(format!("fuzz_int invalid range {lo}..{hi}")));
            }
            let Some(rng) = rt.fuzz_rng.as_mut() else {
                return Err(RuntimeTrap::error("fuzz_int requires fuzz context"));
            };
            stack.push(Val::Int(rng.range_i64(lo, hi)));
        }
        Op::FuzzSlice => {
            let hi = pop(stack)?.as_i64()?;
            let lo = pop(stack)?.as_i64()?;
            let len = pop(stack)?.as_i64()?;
            if len < 0 {
                return Err(RuntimeTrap::RuntimeError(format!("fuzz_slice negative length {len}")));
            }
            if lo > hi {
                return Err(RuntimeTrap::RuntimeError(format!("fuzz_slice invalid range {lo}..{hi}")));
            }
            let Some(rng) = rt.fuzz_rng.as_mut() else {
                return Err(RuntimeTrap::error("fuzz_slice requires fuzz context"));
            };
            let count = len as usize;
            let mut items = Vec::with_capacity(count);
            for _ in 0..count {
                items.push(Val::Int(rng.range_i64(lo, hi)));
            }
            stack.push(Val::List(Arc::new(Mutex::new(items))));
        }
        Op::StrConcat => {
            let b = pop(stack)?;
            let a = pop(stack)?;
            let mut out = String::new();
            rt.reserve_string(&mut out, a.as_str()?.len() + b.as_str()?.len())?;
            out.push_str(a.as_str()?);
            out.push_str(b.as_str()?);
            stack.push(Val::Str(out.into()));
        }
        Op::StrStartsWith => {
            let prefix = pop(stack)?;
            let s = pop(stack)?;
            stack.push(Val::Bool(s.as_str()?.starts_with(prefix.as_str()?)));
        }
        Op::StrSlice => {
            let end = pop(stack)?.as_i64()?.max(0) as usize;
            let start = pop(stack)?.as_i64()?.max(0) as usize;
            let s = pop(stack)?;
            let Val::Str(text) = s else { return Err(RuntimeTrap::error("expected str")) };
            let a = start.min(text.len());
            let b = end.min(text.len()).max(a);
            if let Some(view) = text.view(a..b) {
                stack.push(Val::Str(view));
            } else {
                let part = String::from_utf8_lossy(&text.as_bytes()[a..b]);
                rt.charge_heap(part.len())?;
                stack.push(Val::Str(part.as_ref().into()));
            }
        }
        Op::StrCompare => {
            let right = pop(stack)?;
            let left = pop(stack)?;
            stack.push(Val::Int(left.as_str()?.cmp(right.as_str()?) as i64));
        }
        Op::StrFind => {
            let needle = pop(stack)?;
            let s = pop(stack)?;
            let pos = s.as_str()?.find(needle.as_str()?).map(|p| p as i64).unwrap_or(-1);
            stack.push(Val::Int(pos));
        }
        Op::StrTrim => {
            let s = pop(stack)?;
            let Val::Str(text) = s else { return Err(RuntimeTrap::error("expected str")) };
            let tail = text.trim_start();
            let start = text.len() - tail.len();
            let end = start + tail.trim_end().len();
            let view = text.view(start..end).ok_or_else(|| RuntimeTrap::error("invalid string boundary"))?;
            stack.push(Val::Str(view));
        }
        Op::StrToLower => {
            let s = pop(stack)?;
            let out = s.as_str()?.to_ascii_lowercase();
            rt.charge_heap(out.len())?;
            stack.push(Val::Str(out.into()));
        }
        Op::StrToUpper => {
            let s = pop(stack)?;
            let out = s.as_str()?.to_ascii_uppercase();
            rt.charge_heap(out.len())?;
            stack.push(Val::Str(out.into()));
        }
        Op::StrReplace => {
            let to = pop(stack)?;
            let from = pop(stack)?;
            let s = pop(stack)?;
            let from_s = from.as_str()?;
            if from_s.is_empty() {
                stack.push(s);
            } else {
                let out = s.as_str()?.replace(from_s, to.as_str()?);
                rt.charge_heap(out.len())?;
                stack.push(Val::Str(out.into()));
            }
        }
        Op::StrRepeat => {
            let n = pop(stack)?.as_i64()?;
            let s = pop(stack)?;
            let text = s.as_str()?;
            if n <= 0 || text.is_empty() {
                stack.push(Val::Str("".into()));
            } else {
                let count = n as usize;
                let total = text
                    .len()
                    .checked_mul(count)
                    .filter(|&len| len <= i64::MAX as usize)
                    .ok_or_else(|| RuntimeTrap::error("repeat length overflow"))?;
                rt.charge_heap(total)?;
                let mut out = String::new();
                if out.try_reserve(total).is_err() {
                    return Err(RuntimeTrap::error("repeat allocation failed"));
                }
                for _ in 0..count {
                    out.push_str(text);
                }
                stack.push(Val::Str(out.into()));
            }
        }
        Op::WrapAdd => {
            let b = pop(stack)?;
            let a = pop(stack)?;
            let v = match (a, b) {
                (Val::I32(x), Val::I32(y)) => Val::I32(x.wrapping_add(y)),
                (Val::Int(x), Val::Int(y)) => Val::Int(x.wrapping_add(y)),
                (Val::U32(x), Val::U32(y)) => Val::U32(x.wrapping_add(y)),
                (Val::U64(x), Val::U64(y)) => Val::U64(x.wrapping_add(y)),
                (Val::U8(x), Val::U8(y)) => Val::U8(x.wrapping_add(y)),
                _ => return Err(RuntimeTrap::error("wrapping_add expects matching i32/i64/u32/u64/u8")),
            };
            stack.push(v);
        }
        Op::WrapSub => {
            let b = pop(stack)?;
            let a = pop(stack)?;
            let v = match (a, b) {
                (Val::I32(x), Val::I32(y)) => Val::I32(x.wrapping_sub(y)),
                (Val::Int(x), Val::Int(y)) => Val::Int(x.wrapping_sub(y)),
                (Val::U32(x), Val::U32(y)) => Val::U32(x.wrapping_sub(y)),
                (Val::U64(x), Val::U64(y)) => Val::U64(x.wrapping_sub(y)),
                (Val::U8(x), Val::U8(y)) => Val::U8(x.wrapping_sub(y)),
                _ => return Err(RuntimeTrap::error("wrapping_sub expects matching i32/i64/u32/u64/u8")),
            };
            stack.push(v);
        }
        Op::WrapMul => {
            let b = pop(stack)?;
            let a = pop(stack)?;
            let v = match (a, b) {
                (Val::I32(x), Val::I32(y)) => Val::I32(x.wrapping_mul(y)),
                (Val::Int(x), Val::Int(y)) => Val::Int(x.wrapping_mul(y)),
                (Val::U32(x), Val::U32(y)) => Val::U32(x.wrapping_mul(y)),
                (Val::U64(x), Val::U64(y)) => Val::U64(x.wrapping_mul(y)),
                (Val::U8(x), Val::U8(y)) => Val::U8(x.wrapping_mul(y)),
                _ => return Err(RuntimeTrap::error("wrapping_mul expects matching i32/i64/u32/u64/u8")),
            };
            stack.push(v);
        }
        Op::ToStr => {
            let v = pop(stack)?;
            let limit = rt.arena.cap_limit.unwrap_or(usize::MAX);
            let text = v.display_in_arena(m, &mut rt.arena, limit)?;
            rt.charge_heap(text.len())?;
            stack.push(Val::Str(text.into()));
        }
        Op::ParseI64 => {
            let s = pop(stack)?;
            let bytes = s.as_str()?.as_bytes();
            let mut i = 0usize;
            let mut neg = false;
            if i < bytes.len() && bytes[i] == b'-' {
                neg = true;
                i += 1;
            }
            let mut acc: i64 = 0;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                acc = acc.wrapping_mul(10).wrapping_add((bytes[i] - b'0') as i64);
                i += 1;
            }
            stack.push(Val::Int(if neg { acc.wrapping_neg() } else { acc }));
        }
        Op::StrParseF64 => {
            let s = pop(stack)?;
            let text = s.as_str()?;
            let bytes = text.as_bytes();
            let mut i = 0usize;
            if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
                i += 1;
            }
            let mut sig_digits = 0usize;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                sig_digits += 1;
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'.' {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    sig_digits += 1;
                    i += 1;
                }
            }
            let mut valid = sig_digits > 0;
            if valid && i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
                i += 1;
                if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
                    i += 1;
                }
                let mut exp_digits = 0usize;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    exp_digits += 1;
                    i += 1;
                }
                valid = exp_digits > 0;
            }
            if valid && i == bytes.len() {
                match text.parse::<f64>() {
                    Ok(v) if v.is_finite() => stack.push(Val::Some(Box::new(Val::F64(v)))),
                    _ => stack.push(Val::None),
                }
            } else {
                stack.push(Val::None);
            }
        }
        Op::StrByteAt => {
            let idx = pop(stack)?.as_i64()?;
            let s = pop(stack)?;
            let bytes = s.as_str()?.as_bytes();
            let b = if idx >= 0 && (idx as usize) < bytes.len() {
                bytes[idx as usize] as i64
            } else {
                -1
            };
            stack.push(Val::Int(b));
        }
        Op::StrFindByte => {
            let start = pop(stack)?.as_i64()?.max(0) as usize;
            let needle = pop(stack)?.as_i64()? as u8;
            let s = pop(stack)?;
            let bytes = s.as_str()?.as_bytes();
            let pos = if start >= bytes.len() {
                -1
            } else {
                bytes[start..]
                    .iter()
                    .position(|&b| b == needle)
                    .map(|p| (start + p) as i64)
                    .unwrap_or(-1)
            };
            stack.push(Val::Int(pos));
        }
        Op::FmtF64 => {
            let prec = pop(stack)?.as_i64()?.clamp(0, 20) as usize;
            let x = match pop(stack)? {
                Val::F64(v) => v,
                Val::F32(v) => v as f64,
                other => other.as_i64()? as f64,
            };
            stack.push(Val::Str(format!("{x:.prec$}").into()));
        }
        Op::StrBufNew => {
            let cap = pop(stack)?.as_i64()?.max(0) as usize;
            let mut buf = String::new();
            rt.reserve_string(&mut buf, cap)?;
            stack.push(Val::StrBuf(Arc::new(Mutex::new(buf))));
        }
        Op::StrBufPush | Op::StrBufPushI64 | Op::StrBufPushByte => {
            let val = pop(stack)?;
            let Val::StrBuf(sb) = pop(stack)? else { return Err(RuntimeTrap::error("expected StrBuf")) };
            let text: std::borrow::Cow<'_, str> = match &val {
                Val::Str(s) => std::borrow::Cow::Borrowed(s),
                n if matches!(op, Op::StrBufPushByte) => (n.as_i64()? as u8 as char).to_string().into(),
                n => n.as_i64()?.to_string().into(),
            };
            let mut buf = sb.lock().unwrap();
            rt.reserve_string(&mut buf, text.len())?;
            buf.push_str(&text);
            stack.push(Val::Void);
        }
        Op::StrBufToStr => {
            let Val::StrBuf(sb) = pop(stack)? else { return Err(RuntimeTrap::error("expected StrBuf")) };
            let buf = sb.lock().unwrap();
            rt.charge_heap(buf.len())?;
            stack.push(Val::Str(buf.as_str().into()));
        }
        Op::Command(op) => {
            let result = command::execute(*op, stack, rt, m.program_stdio)?;
            stack.push(result);
        }
        Op::FsOpenWrite => {
            let path = pop(stack)?;
            match std::fs::File::create(path.as_str()?) {
                Ok(f) => stack.push(Val::File(Arc::new(Mutex::new(Some(f))))),
                Err(e) => {
                    return Err(RuntimeTrap::RuntimeError(format!("fs_open_write failed for `{}`: {e}", path.as_str()?)));
                }
            }
        }
        Op::FsOpenRead => {
            let path = pop(stack)?;
            match std::fs::File::open(path.as_str()?) {
                Ok(f) => stack.push(Val::File(Arc::new(Mutex::new(Some(f))))),
                Err(e) => {
                    return Err(RuntimeTrap::RuntimeError(format!("fs_open_read failed for `{}`: {e}", path.as_str()?)));
                }
            }
        }
        Op::FsOpenRw => {
            let path = pop(stack)?;
            let pstr = path.as_str()?;
            if pstr.as_bytes().contains(&0) {
                stack.push(Val::Err(Box::new(Val::Str("invalid path".into()))));
            } else {
                match std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(pstr) {
                    Ok(f) => stack.push(Val::Ok(Box::new(Val::File(Arc::new(Mutex::new(Some(f))))))),
                    Err(e) => stack.push(Val::Err(Box::new(Val::Str(format!("cannot open file: {e}").into())))),
                }
            }
        }
        Op::FsPread => {
            let len = pop(stack)?.as_i64()?;
            let offset = pop(stack)?.as_i64()?;
            let Val::File(farc) = pop(stack)? else { return Err(RuntimeTrap::error("expected File")) };
            if offset < 0 || len < 0 {
                stack.push(Val::Err(Box::new(Val::Str("invalid offset or length".into()))));
            } else {
                let want = len as usize;
                rt.charge_heap(want)?;
                let mut raw = vec![0u8; want];
                let mut got = 0usize;
                let mut err_msg: Option<&'static str> = None;
                {
                    let g_file = farc.lock().unwrap();
                    if let Some(ref f) = *g_file {
                        while got < want {
                            let Some(pos) = (offset as u64).checked_add(got as u64) else {
                                err_msg = Some("pread failed");
                                break;
                            };
                            match f.read_at(&mut raw[got..], pos) {
                                Ok(0) => break,
                                Ok(n) => got += n,
                                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                                Err(_) => {
                                    err_msg = Some("pread failed");
                                    break;
                                }
                            }
                        }
                    } else {
                        err_msg = Some("file is closed");
                    }
                }
                if let Some(msg) = err_msg {
                    stack.push(Val::Err(Box::new(Val::Str(msg.into()))));
                } else {
                    let mut items = reserve_values(got)?;
                    for &b in &raw[..got] {
                        items.push(Val::U8(b));
                    }
                    stack.push(Val::Ok(Box::new(Val::List(Arc::new(Mutex::new(items))))));
                }
            }
        }
        Op::FsPwrite => {
            let Val::List(buf) = pop(stack)? else { return Err(RuntimeTrap::error("expected [u8]")) };
            let offset = pop(stack)?.as_i64()?;
            let Val::File(farc) = pop(stack)? else { return Err(RuntimeTrap::error("expected File")) };
            if offset < 0 {
                stack.push(Val::Err(Box::new(Val::Str("invalid offset".into()))));
            } else {
                let g_buf = buf.lock().unwrap();
                let mut raw = Vec::with_capacity(g_buf.len());
                for item in g_buf.iter() {
                    let Val::U8(b) = *item else { return Err(RuntimeTrap::error("expected [u8]")) };
                    raw.push(b);
                }
                drop(g_buf);
                let g_file = farc.lock().unwrap();
                if let Some(ref f) = *g_file {
                    let mut written = 0usize;
                    let mut err_msg: Option<&'static str> = None;
                    while written < raw.len() {
                        let Some(pos) = (offset as u64).checked_add(written as u64) else {
                            err_msg = Some("pwrite failed");
                            break;
                        };
                        match f.write_at(&raw[written..], pos) {
                            Ok(0) => {
                                err_msg = Some("pwrite failed");
                                break;
                            }
                            Ok(n) => written += n,
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                            Err(_) => {
                                err_msg = Some("pwrite failed");
                                break;
                            }
                        }
                    }
                    if let Some(msg) = err_msg {
                        stack.push(Val::Err(Box::new(Val::Str(msg.into()))));
                    } else {
                        stack.push(Val::Ok(Box::new(Val::Int(written as i64))));
                    }
                } else {
                    stack.push(Val::Err(Box::new(Val::Str("file is closed".into()))));
                }
            }
        }
        Op::FsSize => {
            let Val::File(farc) = pop(stack)? else { return Err(RuntimeTrap::error("expected File")) };
            let g_file = farc.lock().unwrap();
            if let Some(ref f) = *g_file {
                match f.metadata() {
                    Ok(meta) => stack.push(Val::Ok(Box::new(Val::Int(meta.len() as i64)))),
                    Err(_) => stack.push(Val::Err(Box::new(Val::Str("fstat failed".into())))),
                }
            } else {
                stack.push(Val::Err(Box::new(Val::Str("file is closed".into()))));
            }
        }
        Op::FsReadBytes => {
            let path = pop(stack)?;
            let pstr = path.as_str()?;
            match std::fs::read(pstr) {
                Ok(raw) => {
                    rt.charge_heap(raw.len())?;
                    rt.charge_fuel(raw.len() as u64)?;
                    let mut elems = reserve_values(raw.len())?;
                    for b in raw {
                        elems.push(Val::U8(b));
                    }
                    stack.push(Val::Ok(Box::new(Val::List(Arc::new(Mutex::new(elems))))));
                }
                Err(_) => stack.push(Val::Err(Box::new(Val::Str("cannot open file".into())))),
            }
        }
        Op::FsWriteBytes => {
            let Val::List(items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [u8]")) };
            let path = pop(stack)?;
            let pstr = path.as_str()?;
            let raw: Vec<u8> = {
                let g = items.lock().unwrap();
                let mut buf = Vec::with_capacity(g.len());
                for item in g.iter() {
                    let Val::U8(b) = *item else { return Err(RuntimeTrap::error("expected [u8]")) };
                    buf.push(b);
                }
                buf
            };
            match std::fs::write(pstr, &raw) {
                Ok(()) => stack.push(Val::Ok(Box::new(Val::Int(raw.len() as i64)))),
                Err(_) => stack.push(Val::Err(Box::new(Val::Str("cannot write file".into())))),
            }
        }
        Op::EnvGet => {
            let key = pop(stack)?;
            let kstr = key.as_str()?;
            if kstr.as_bytes().contains(&0) {
                stack.push(Val::None);
            } else {
                match std::env::var(kstr) {
                    Ok(val) => {
                        rt.charge_heap(val.len())?;
                        stack.push(Val::Some(Box::new(Val::Str(val.into()))));
                    }
                    Err(_) => stack.push(Val::None),
                }
            }
        }
        Op::FsWriteI64Buf => {
            let count = pop(stack)?.as_i64()?.max(0) as usize;
            let Val::List(buf) = pop(stack)? else { return Err(RuntimeTrap::error("expected [i64]")) };
            let Val::File(farc) = pop(stack)? else { return Err(RuntimeTrap::error("expected File")) };
            let g_buf = buf.lock().unwrap();
            let n = count.min(g_buf.len());
            let mut raw = Vec::with_capacity(n * 8);
            for item in &g_buf[..n] {
                raw.extend_from_slice(&item.as_i64()?.to_le_bytes());
            }
            drop(g_buf);
            let mut g_file = farc.lock().unwrap();
            if let Some(ref mut f) = *g_file {
                match f.write_all(&raw) {
                    Ok(()) => stack.push(Val::Int(n as i64)),
                    Err(e) => {
                        return Err(RuntimeTrap::RuntimeError(format!("fs_write_i64_buf failed: {e}")));
                    }
                }
            } else {
                return Err(RuntimeTrap::RuntimeError("fs_write_i64_buf on closed file".into()));
            }
        }
        Op::FsReadI64Buf => {
            let max_count = pop(stack)?.as_i64()?.max(0) as usize;
            let Val::List(buf) = pop(stack)? else { return Err(RuntimeTrap::error("expected [i64]")) };
            let Val::File(farc) = pop(stack)? else { return Err(RuntimeTrap::error("expected File")) };
            let cap = buf.lock().unwrap().len();
            let n = max_count.min(cap);
            let mut raw = vec![0u8; n * 8];
            let mut total = 0usize;
            {
                let mut g_file = farc.lock().unwrap();
                if let Some(ref mut f) = *g_file {
                    while total < raw.len() {
                        match f.read(&mut raw[total..]) {
                            Ok(0) => break,
                            Ok(k) => total += k,
                            Err(e) => {
                                return Err(RuntimeTrap::RuntimeError(format!("fs_read_i64_buf failed: {e}")));
                            }
                        }
                    }
                } else {
                    return Err(RuntimeTrap::RuntimeError("fs_read_i64_buf on closed file".into()));
                }
            }
            let read_i64s = total / 8;
            let mut g_buf = buf.lock().unwrap();
            for i in 0..read_i64s {
                let b = &raw[i * 8..i * 8 + 8];
                g_buf[i] = Val::Int(i64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]));
            }
            stack.push(Val::Int(read_i64s as i64));
        }
        Op::FsSync => {
            let Val::File(farc) = pop(stack)? else { return Err(RuntimeTrap::error("expected File")) };
            let g_file = farc.lock().unwrap();
            let rc = match *g_file {
                Some(ref f) => if f.sync_all().is_ok() { 0 } else { -1 },
                None => -1,
            };
            stack.push(Val::Int(rc));
        }
        Op::FsClose => {
            let Val::File(farc) = pop(stack)? else { return Err(RuntimeTrap::error("expected File")) };
            *farc.lock().unwrap() = None;
            stack.push(Val::Void);
        }
        Op::FsRemove => {
            let path = pop(stack)?;
            let rc = if std::fs::remove_file(path.as_str()?).is_ok() { 0 } else { -1 };
            stack.push(Val::Int(rc));
        }
        Op::TcpListen => {
            let port = pop(stack)?.as_i64()?;
            stack.push(Val::Int(rt.tcp.listen(port)));
        }
        Op::TcpLocalPort => {
            let listener = pop(stack)?.as_i64()?;
            stack.push(context_result(rt.tcp.local_port(listener).map(Val::Int)));
        }
        Op::TcpAccept => {
            let listener = pop(stack)?.as_i64()?;
            stack.push(Val::Int(rt.tcp.accept(listener)));
        }
        Op::CtxBackground => stack.push(Val::Context(Context::default())),
        Op::CtxChild(timed) => {
            let ms = if *timed { Some(pop(stack)?.as_i64()?) } else { None };
            let ctx = pop_context(stack)?;
            stack.push(Val::Context(ctx.child(ms)));
        }
        Op::CtxCancel => {
            pop_context(stack)?.cancel();
            stack.push(Val::Void);
        }
        Op::CtxDone => {
            let ctx = pop_context(stack)?;
            stack.push(Val::Bool(ctx.error().is_some()));
        }
        Op::CtxErr => {
            let ctx = pop_context(stack)?;
            stack.push(ctx.error().map_or(Val::None, |error| Val::Some(Box::new(Val::Str(error.into())))));
        }
        Op::CtxRemaining => {
            let ctx = pop_context(stack)?;
            stack.push(Val::Int(ctx.remaining()));
        }
        Op::SleepCtx => {
            let ms = pop(stack)?.as_i64()?;
            let ctx = pop_context(stack)?;
            stack.push(context_result(ctx.sleep(ms).map(|_| Val::Bool(true))));
        }
        Op::ChanCtx(send) => {
            let val = if *send { Some(pop(stack)?) } else { None };
            let Val::Chan(ch) = pop(stack)? else { return Err(RuntimeTrap::error("expected channel")) };
            let ctx = pop_context(stack)?;
            let result = if let Some(error) = ctx.error() {
                Err(error)
            } else {
                let value = val.as_ref().map(|val| deep_clone_val(val, rt, 0)).transpose()?;
                ch.transfer_ctx(ctx, value, rt.ensure_sched(m)?.as_ref())
            };
            stack.push(context_result(result));
        }
        Op::TcpConnectCtx => {
            let addr = pop(stack)?;
            let ctx = pop_context(stack)?;
            stack.push(net::tcp_connect_ctx(&rt.tcp, &ctx, addr.as_str()?));
        }
        Op::TcpReadCtx => {
            let max = pop(stack)?.as_i64()?;
            let conn = pop(stack)?.as_i64()?;
            let ctx = pop_context(stack)?;
            stack.push(net::tcp_read_ctx(&ctx, conn, max, rt)?);
        }
        Op::HttpReqContext => {
            let conn = pop(stack)?.as_i64()?;
            stack.push(Val::Context(net::http_req_context(conn)));
        }
        Op::TcpConnect => {
            let addr = pop(stack)?;
            stack.push(net::tcp_connect(&rt.tcp, addr.as_str()?));
        }
        Op::TcpRead => {
            let conn = pop(stack)?.as_i64()?;
            stack.push(Val::Str(rt.tcp.read_text(conn).into()));
        }
        Op::TcpReadBytes => {
            let max_bytes = pop(stack)?.as_i64()?;
            let conn = pop(stack)?.as_i64()?;
            stack.push(net::tcp_read_bytes(conn, max_bytes, rt)?);
        }
        Op::TcpWrite => {
            let data = pop(stack)?;
            let conn = pop(stack)?.as_i64()?;
            let written = rt.tcp.write(conn, data.as_str()?.as_bytes()).unwrap_or(-1);
            stack.push(Val::Int(written));
        }
        Op::TcpWriteBytes => {
            let Val::List(items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [u8]")) };
            let conn = pop(stack)?.as_i64()?;
            let bytes = extract_u8_list(&items)?;
            stack.push(context_result(rt.tcp.write(conn, &bytes).map(Val::Int)));
        }
        Op::TcpSetTimeout => {
            let ms = pop(stack)?.as_i64()?;
            let conn = pop(stack)?.as_i64()?;
            stack.push(context_result(rt.tcp.set_timeout(conn, ms).map(|()| Val::Bool(true))));
        }
        Op::TcpClose => {
            let handle = pop(stack)?.as_i64()?;
            rt.tcp.close(handle);
            stack.push(Val::Void);
        }
        Op::HttpRespond => {
            let body = pop(stack)?;
            let status = pop(stack)?.as_i64()?;
            let conn = pop(stack)?.as_i64()?;
            rt.tcp.respond(conn, status, body.as_str()?);
            stack.push(Val::Void);
        }
        Op::HttpListen => {
            let addr = pop(stack)?;
            let val = net::http_listen(addr.as_str()?, rt);
            stack.push(val);
        }
        Op::HttpLocalPort => {
            let srv = pop(stack)?.as_i64()?;
            let val = net::http_local_port(srv, rt);
            stack.push(val);
        }
        Op::HttpAccept => {
            let srv = pop(stack)?.as_i64()?;
            let val = net::http_accept(srv, rt);
            stack.push(val);
        }
        Op::HttpNext => {
            let srv = pop(stack)?.as_i64()?;
            stack.push(net::http_next(srv));
        }
        Op::HttpListenConfig => {
            let workers = pop(stack)?.as_i64()?;
            let max_connections = pop(stack)?.as_i64()?;
            let idle = pop(stack)?.as_i64()?;
            let write = pop(stack)?.as_i64()?;
            let read = pop(stack)?.as_i64()?;
            let max_body = pop(stack)?.as_i64()?;
            let addr = pop(stack)?;
            stack.push(net::http_listen_config(addr.as_str()?, [max_body, read, write, idle, max_connections], workers));
        }
        Op::HttpServeStart => {
            let workers = pop(stack)?.as_i64()?;
            let srv = pop(stack)?.as_i64()?;
            stack.push(net::http_serve_start(srv, workers));
        }
        Op::HttpShutdown => {
            let grace = pop(stack)?.as_i64()?;
            let srv = pop(stack)?.as_i64()?;
            stack.push(net::http_shutdown(srv, grace));
        }
        Op::HttpAcceptTimeout => {
            let timeout_ms = pop(stack)?.as_i64()?;
            let srv = pop(stack)?.as_i64()?;
            let val = net::http_accept_timeout(srv, timeout_ms, rt);
            stack.push(val);
        }
        Op::HttpReqMethod => {
            let conn = pop(stack)?.as_i64()?;
            stack.push(net::http_req_method(conn, rt));
        }
        Op::HttpReqPath => {
            let conn = pop(stack)?.as_i64()?;
            stack.push(net::http_req_path(conn, rt));
        }
        Op::HttpReqQuery => {
            let conn = pop(stack)?.as_i64()?;
            stack.push(net::http_req_query(conn, rt));
        }
        Op::HttpReqBody => {
            let conn = pop(stack)?.as_i64()?;
            stack.push(net::http_req_body(conn, rt));
        }
        Op::HttpReqBodyBytes => {
            let conn = pop(stack)?.as_i64()?;
            let val = net::http_req_body_bytes(conn, rt)?;
            stack.push(val);
        }
        Op::HttpReqHeader => {
            let name = pop(stack)?;
            let conn = pop(stack)?.as_i64()?;
            stack.push(net::http_req_header(conn, name.as_str()?, rt));
        }
        Op::HttpReqHeaders => {
            let conn = pop(stack)?.as_i64()?;
            let val = net::http_req_headers(conn, rt)?;
            stack.push(val);
        }
        Op::HttpRespondText => {
            let body = pop(stack)?;
            let ct = pop(stack)?;
            let status = pop(stack)?.as_i64()?;
            let conn = pop(stack)?.as_i64()?;
            let val = net::http_respond_text(conn, status, ct.as_str()?, body.as_str()?, rt);
            stack.push(val);
        }
        Op::HttpRespondBytes => {
            let Val::List(items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [u8]")) };
            let ct = pop(stack)?;
            let status = pop(stack)?.as_i64()?;
            let conn = pop(stack)?.as_i64()?;
            let raw: Vec<u8> = {
                let g = items.lock().unwrap();
                let mut buf = Vec::with_capacity(g.len());
                for item in g.iter() {
                    let Val::U8(b) = *item else { return Err(RuntimeTrap::error("expected [u8]")) };
                    buf.push(b);
                }
                buf
            };
            let val = net::http_respond_bytes(conn, status, ct.as_str()?, &raw, rt);
            stack.push(val);
        }
        Op::HttpRespondHeaders => {
            let Val::List(items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [u8]")) };
            let headers = pop_http_headers(stack)?;
            let status = pop(stack)?.as_i64()?;
            let conn = pop(stack)?.as_i64()?;
            let raw = extract_u8_list(&items)?;
            stack.push(net::http_respond_with_headers(conn, status, &headers, &raw));
        }
        Op::HttpReqUpgrade => {
            let headers = pop_http_headers(stack)?;
            let conn = pop(stack)?.as_i64()?;
            stack.push(net::http_req_upgrade(conn, &headers, &rt.tcp));
        }
        Op::HttpStreamStart(keep_alive) => {
            let ct = pop(stack)?;
            let status = pop(stack)?.as_i64()?;
            let conn = pop(stack)?.as_i64()?;
            stack.push(net::http_stream_start(conn, status, ct.as_str()?, *keep_alive));
        }
        Op::HttpStreamWrite => {
            let chunk = pop(stack)?;
            let conn = pop(stack)?.as_i64()?;
            stack.push(net::http_stream_write(conn, chunk.as_str()?.as_bytes(), false));
        }
        Op::HttpStreamWriteBytes => {
            let Val::List(items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [u8]")) };
            let conn = pop(stack)?.as_i64()?;
            let bytes = extract_u8_list(&items)?;
            stack.push(net::http_stream_write(conn, &bytes, true));
        }
        Op::HttpStreamEnd => {
            let conn = pop(stack)?.as_i64()?;
            net::http_stream_end(conn);
            stack.push(Val::Void);
        }
        Op::HttpClose => {
            let srv = pop(stack)?.as_i64()?;
            net::http_close(srv, rt);
            stack.push(Val::Void);
        }
        Op::HttpGet => {
            let url = pop(stack)?;
            let val = net::http_request("GET", url.as_str()?, None, "", rt)?;
            stack.push(val);
        }
        Op::HttpPost => {
            let body = pop(stack)?;
            let ct = pop(stack)?;
            let url = pop(stack)?;
            let val = net::http_request("POST", url.as_str()?, Some(ct.as_str()?), body.as_str()?, rt)?;
            stack.push(val);
        }
        Op::HttpRequest | Op::HttpRequestTimeout | Op::HttpRequestCtx(_) | Op::HttpClientOpen(_) => {
            let streaming = matches!(op, Op::HttpClientOpen(_));
            let binary = matches!(op, Op::HttpRequestCtx(true) | Op::HttpClientOpen(true));
            let timeout_ms = if streaming || matches!(op, Op::HttpRequestTimeout) { pop(stack)?.as_i64()? } else { 30_000 };
            let body = pop(stack)?;
            let Val::Map(hmap) = pop(stack)? else { return Err(RuntimeTrap::error("expected map")) };
            let url = pop(stack)?;
            let method = pop(stack)?;
            let context = if matches!(op, Op::HttpRequestCtx(_)) { Some(pop_context(stack)?) } else { None };
            let headers: Vec<(String, String)> = {
                let g = hmap.lock().unwrap();
                let mut out = Vec::with_capacity(g.entries.len());
                for (k, v) in g.iter() {
                    let MapKey::Str(ks) = k else { return Err(RuntimeTrap::error("expected Map<str, str>")) };
                    out.push((ks.to_string(), v.as_str()?.to_string()));
                }
                out
            };
            let bytes;
            let body = if binary {
                let Val::List(items) = body else { return Err(RuntimeTrap::error("expected [u8]")) };
                bytes = extract_u8_list(&items)?;
                net::HttpBody::Bytes(&bytes)
            } else {
                net::HttpBody::Text(body.as_str()?)
            };
            let method = method.as_str()?;
            let url = url.as_str()?;
            let result = if streaming {
                net::http_client_open(method, url, &headers, body, timeout_ms, rt)?
            } else {
                net::http_request_with_context(method, url, &headers, body, timeout_ms, context.as_ref(), rt)?
            };
            stack.push(result);
        }
        Op::HttpClientRead => {
            let timeout_ms = pop(stack)?.as_i64()?;
            let max_bytes = pop(stack)?.as_i64()?;
            let handle = pop(stack)?.as_i64()?;
            let val = net::http_client_read(handle, max_bytes, timeout_ms, rt)?;
            stack.push(val);
        }
        Op::HttpClientClose => {
            let handle = pop(stack)?.as_i64()?;
            net::http_client_close(handle);
            stack.push(Val::Void);
        }
        Op::SignalShouldStop => {
            stack.push(Val::Bool(net::signal_should_stop()));
        }
        Op::JsonValid => {
            let s = pop(stack)?;
            stack.push(Val::Bool(json::is_valid(s.as_str()?)));
        }
        Op::JsonGetStr => {
            let key = pop(stack)?;
            let obj = pop(stack)?;
            let val = json::get_str(obj.as_str()?, key.as_str()?, rt)?;
            stack.push(val);
        }
        Op::JsonGetI64 => {
            let key = pop(stack)?;
            let obj = pop(stack)?;
            stack.push(json::get_i64(obj.as_str()?, key.as_str()?));
        }
        Op::JsonGetBool => {
            let key = pop(stack)?;
            let obj = pop(stack)?;
            stack.push(json::get_bool(obj.as_str()?, key.as_str()?));
        }
        Op::JsonGetRaw => {
            let key = pop(stack)?;
            let obj = pop(stack)?;
            let val = json::get_raw(obj.as_str()?, key.as_str()?, rt)?;
            stack.push(val);
        }
        Op::JsonArrayItems => {
            let arr = pop(stack)?;
            let val = json::array_items(arr.as_str()?, rt)?;
            stack.push(val);
        }
        Op::JsonEscape => {
            let s = pop(stack)?;
            let val = json::escape(s.as_str()?, rt)?;
            stack.push(val);
        }
        Op::JsonParseStr => {
            let s = pop(stack)?;
            let val = json::parse_str(s.as_str()?, rt)?;
            stack.push(val);
        }
        Op::JsonEncode(ty) => {
            let v = pop(stack)?;
            let val = json::encode(&v, ty, &m.json_structs, &m.json_enums, rt)?;
            stack.push(val);
        }
        Op::JsonDecode(ty) => {
            let s = pop(stack)?;
            let val = json::decode(s.as_str()?, ty, m, allow_io, rt)?;
            stack.push(val);
        }
        Op::Sha256Bytes => {
            let Val::List(items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [u8]")) };
            let raw = extract_u8_list(&items)?;
            rt.charge_fuel(raw.len() as u64)?;
            let digest = crypto::sha256_raw(&raw);
            stack.push(make_u8_list(&digest, rt)?);
        }
        Op::Sha256Hex => {
            let s = pop(stack)?;
            let bytes = s.as_str()?.as_bytes();
            rt.charge_fuel(bytes.len() as u64)?;
            let hex = crypto::hex_encode(&crypto::sha256_raw(bytes));
            rt.charge_heap(hex.len())?;
            stack.push(Val::Str(hex.into()));
        }
        Op::Sha512Bytes => {
            let raw = pop_u8_list(stack)?;
            rt.charge_fuel(raw.len() as u64)?;
            stack.push(make_u8_list(&crypto::sha512_raw(&raw), rt)?);
        }
        Op::Sha512Hex => {
            let value = pop(stack)?;
            let bytes = value.as_str()?.as_bytes();
            rt.charge_fuel(bytes.len() as u64)?;
            let hex = crypto::hex_encode(&crypto::sha512_raw(bytes));
            rt.charge_heap(hex.len())?;
            stack.push(Val::Str(hex.into()));
        }
        Op::Argon2id { extended, verify } => {
            let (expected, tag_len) = if *verify {
                let expected = pop_u8_list(stack)?;
                let len = expected.len() as i64;
                (Some(expected), len)
            } else {
                (None, pop(stack)?.as_i64()?)
            };
            let lanes = pop(stack)?.as_i64()?;
            let passes = pop(stack)?.as_i64()?;
            let memory = pop(stack)?.as_i64()?;
            let (secret, ad) = if *extended {
                let ad = pop_u8_list(stack)?;
                (pop_u8_list(stack)?, ad)
            } else {
                (Vec::new(), Vec::new())
            };
            let salt = pop_u8_list(stack)?;
            let password = pop(stack)?;
            let inputs = [password.as_str()?.as_bytes(), salt.as_slice(), secret.as_slice(), ad.as_slice()];
            let output = match argon2::Params::new(memory, passes, lanes, tag_len, inputs) {
                Ok(params) => {
                    if let Some(bytes) = params.allocation() {
                        rt.charge_fuel(params.work())?;
                        rt.check_growth(bytes)?;
                        params.hash(inputs)
                    } else {
                        Err("out of memory")
                    }
                }
                Err(error) => Err(error),
            };
            let result = match output {
                Ok(mut tag) => {
                    let value = if let Some(expected) = expected {
                        let equal = crypto::const_time_eq(&tag, &expected);
                        for byte in &mut tag {
                            unsafe { std::ptr::write_volatile(byte, 0) };
                        }
                        Val::Bool(equal)
                    } else {
                        make_u8_list(&tag, rt)?
                    };
                    Ok(value)
                }
                Err(error) => Err(error),
            };
            stack.push(context_result(result));
        }
        Op::HmacSha256 => {
            let Val::List(msg_items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [u8]")) };
            let Val::List(key_items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [u8]")) };
            let msg = extract_u8_list(&msg_items)?;
            let key = extract_u8_list(&key_items)?;
            rt.charge_fuel((key.len() + msg.len()) as u64)?;
            let mac = crypto::hmac_sha256_raw(&key, &msg);
            stack.push(make_u8_list(&mac, rt)?);
        }
        Op::HmacSha256Hex => {
            let msg = pop(stack)?;
            let key = pop(stack)?;
            let kb = key.as_str()?.as_bytes();
            let mb = msg.as_str()?.as_bytes();
            rt.charge_fuel((kb.len() + mb.len()) as u64)?;
            let hex = crypto::hex_encode(&crypto::hmac_sha256_raw(kb, mb));
            rt.charge_heap(hex.len())?;
            stack.push(Val::Str(hex.into()));
        }
        Op::ConstTimeEq => {
            let b = pop(stack)?;
            let a = pop(stack)?;
            let ab = a.as_str()?.as_bytes();
            let bb = b.as_str()?.as_bytes();
            rt.charge_fuel(ab.len().min(bb.len()) as u64)?;
            stack.push(Val::Bool(crypto::const_time_eq(ab, bb)));
        }
        Op::HexEncode => {
            let Val::List(items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [u8]")) };
            let raw = extract_u8_list(&items)?;
            rt.charge_fuel(raw.len() as u64)?;
            let hex = crypto::hex_encode(&raw);
            rt.charge_heap(hex.len())?;
            stack.push(Val::Str(hex.into()));
        }
        Op::HexDecode => {
            let s = pop(stack)?;
            let text = s.as_str()?;
            rt.charge_fuel(text.len() as u64)?;
            match crypto::hex_decode(text) {
                Ok(raw) => stack.push(Val::Ok(Box::new(make_u8_list(&raw, rt)?))),
                Err(e) => stack.push(Val::Err(Box::new(Val::Str(e.into())))),
            }
        }
        Op::Base64Encode => {
            let Val::List(items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [u8]")) };
            let raw = extract_u8_list(&items)?;
            rt.charge_fuel(raw.len() as u64)?;
            let enc = crypto::base64_encode(&raw);
            rt.charge_heap(enc.len())?;
            stack.push(Val::Str(enc.into()));
        }
        Op::Base64Decode => {
            let s = pop(stack)?;
            let text = s.as_str()?;
            rt.charge_fuel(text.len() as u64)?;
            match crypto::base64_decode(text) {
                Ok(raw) => stack.push(Val::Ok(Box::new(make_u8_list(&raw, rt)?))),
                Err(e) => stack.push(Val::Err(Box::new(Val::Str(e.into())))),
            }
        }
        Op::Base64UrlEncode => {
            let Val::List(items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [u8]")) };
            let raw = extract_u8_list(&items)?;
            rt.charge_fuel(raw.len() as u64)?;
            let enc = crypto::base64url_encode(&raw);
            rt.charge_heap(enc.len())?;
            stack.push(Val::Str(enc.into()));
        }
        Op::Base64UrlDecode => {
            let s = pop(stack)?;
            let text = s.as_str()?;
            rt.charge_fuel(text.len() as u64)?;
            match crypto::base64url_decode(text) {
                Ok(raw) => stack.push(Val::Ok(Box::new(make_u8_list(&raw, rt)?))),
                Err(e) => stack.push(Val::Err(Box::new(Val::Str(e.into())))),
            }
        }
        Op::UrlEncode => {
            let s = pop(stack)?;
            let text = s.as_str()?;
            rt.charge_fuel(text.len() as u64)?;
            let enc = crypto::url_encode(text);
            rt.charge_heap(enc.len())?;
            stack.push(Val::Str(enc.into()));
        }
        Op::UrlDecode => {
            let s = pop(stack)?;
            let text = s.as_str()?;
            rt.charge_fuel(text.len() as u64)?;
            match crypto::url_decode(text) {
                Ok(dec) => {
                    rt.charge_heap(dec.len())?;
                    stack.push(Val::Ok(Box::new(Val::Str(dec.into()))));
                }
                Err(e) => stack.push(Val::Err(Box::new(Val::Str(e.into())))),
            }
        }
        Op::SetRandSeed => {
            let seed = pop(stack)?.as_i64()?;
            rt.rand_rng = Some(SplitMix64::new(seed as u64));
        }
        Op::RandBytes => {
            let n = pop(stack)?.as_i64()?;
            if !(0..=1_048_576).contains(&n) {
                stack.push(Val::Err(Box::new(Val::Str("rand_bytes length out of range (0..=1048576)".into()))));
            } else {
                let len = n as usize;
                let res = if let Some(ref mut rng) = rt.rand_rng {
                    let mut out = vec![0u8; len];
                    let mut i = 0;
                    while i < len {
                        let w = rng.next_u64().to_le_bytes();
                        let take = (len - i).min(8);
                        out[i..i + take].copy_from_slice(&w[..take]);
                        i += take;
                    }
                    Ok(out)
                } else {
                    crypto::os_rand_bytes(len)
                };
                match res {
                    Ok(raw) => stack.push(Val::Ok(Box::new(make_u8_list(&raw, rt)?))),
                    Err(e) => stack.push(Val::Err(Box::new(Val::Str(e.into())))),
                }
            }
        }
        Op::RandU64 => {
            let v = if let Some(ref mut rng) = rt.rand_rng {
                rng.next_u64()
            } else {
                let raw = crypto::os_rand_bytes(8).map_err(RuntimeTrap::RuntimeError)?;
                u64::from_le_bytes([raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7]])
            };
            stack.push(Val::U64(v));
        }
        Op::FsMkdirAll => {
            let p = pop(stack)?;
            match crypto::fs_mkdir_all(p.as_str()?) {
                Ok(b) => stack.push(Val::Ok(Box::new(Val::Bool(b)))),
                Err(e) => stack.push(Val::Err(Box::new(Val::Str(e.into())))),
            }
        }
        Op::FsListDir => {
            let p = pop(stack)?;
            match crypto::fs_list_dir(p.as_str()?) {
                Ok(names) => {
                    let mut total = 0usize;
                    for n in &names {
                        total = total.saturating_add(n.len());
                    }
                    rt.charge_heap(total)?;
                    rt.charge_fuel(names.len() as u64)?;
                    let mut elems = reserve_values(names.len())?;
                    for n in names {
                        elems.push(Val::Str(n.into()));
                    }
                    stack.push(Val::Ok(Box::new(Val::List(Arc::new(Mutex::new(elems))))));
                }
                Err(e) => stack.push(Val::Err(Box::new(Val::Str(e.into())))),
            }
        }
        Op::FsIsDir => {
            let p = pop(stack)?;
            stack.push(Val::Bool(crypto::fs_is_dir(p.as_str()?)));
        }
        Op::FsStatSize => {
            let p = pop(stack)?;
            match crypto::fs_stat_size(p.as_str()?) {
                Ok(sz) => stack.push(Val::Ok(Box::new(Val::Int(sz)))),
                Err(e) => stack.push(Val::Err(Box::new(Val::Str(e.into())))),
            }
        }
        Op::FsChmod => {
            let mode = pop(stack)?.as_i64()?;
            let p = pop(stack)?;
            match crypto::fs_chmod(p.as_str()?, mode) {
                Ok(ok) => stack.push(Val::Ok(Box::new(Val::Bool(ok)))),
                Err(e) => stack.push(Val::Err(Box::new(Val::Str(e.into())))),
            }
        }
        Op::FsCreatePrivate => {
            let Val::List(items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [u8]")) };
            let p = pop(stack)?;
            let raw: Vec<u8> = {
                let g = items.lock().unwrap();
                let mut buf = Vec::with_capacity(g.len());
                for item in g.iter() {
                    let Val::U8(b) = *item else { return Err(RuntimeTrap::error("expected [u8]")) };
                    buf.push(b);
                }
                buf
            };
            match crypto::fs_create_private(p.as_str()?, &raw) {
                Ok(n) => stack.push(Val::Ok(Box::new(Val::Int(n)))),
                Err(e) => stack.push(Val::Err(Box::new(Val::Str(e.into())))),
            }
        }
        Op::FsWriteAtomic => {
            let Val::List(items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [u8]")) };
            let p = pop(stack)?;
            let raw: Vec<u8> = {
                let g = items.lock().unwrap();
                let mut buf = Vec::with_capacity(g.len());
                for item in g.iter() {
                    let Val::U8(b) = *item else { return Err(RuntimeTrap::error("expected [u8]")) };
                    buf.push(b);
                }
                buf
            };
            match crypto::fs_write_atomic(p.as_str()?, &raw) {
                Ok(n) => stack.push(Val::Ok(Box::new(Val::Int(n)))),
                Err(e) => stack.push(Val::Err(Box::new(Val::Str(e.into())))),
            }
        }
        Op::ExecRun => {
            let timeout_ms = pop(stack)?.as_i64()?;
            let stdin_val = pop(stack)?;
            let Val::List(arg_items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [str]")) };
            let cmd_val = pop(stack)?;
            let cmd = cmd_val.as_str()?;
            let stdin_text = stdin_val.as_str()?;
            let args: Vec<String> = {
                let g = arg_items.lock().unwrap();
                let mut out = Vec::with_capacity(g.len());
                for item in g.iter() {
                    out.push(item.as_str()?.to_string());
                }
                out
            };
            match crypto::exec_run(cmd, &args, stdin_text, timeout_ms) {
                Ok((code, stdout_s, stderr_s)) => {
                    rt.charge_heap(stdout_s.len().saturating_add(stderr_s.len()))?;
                    let tup = Val::Struct(rt.fields(vec![
                        Val::Int(code),
                        Val::Str(stdout_s.into()),
                        Val::Str(stderr_s.into()),
                    ])?);
                    stack.push(Val::Ok(Box::new(tup)));
                }
                Err(e) => stack.push(Val::Err(Box::new(Val::Str(e.into())))),
            }
        }
        Op::ExternUnsupported(name) => {
            return Err(RuntimeTrap::RuntimeError(format!(
                "cannot call `extern \"C\"` function `{name}` on the VM; build natively with `magic build --dev` or `magic build --release`"
            )));
        }
        Op::ExecRunEx | Op::ExecRunCtx => {
            let timeout_ms = if matches!(op, Op::ExecRunEx) { Some(pop(stack)?.as_i64()?) } else { None };
            let stdin_val = pop(stack)?;
            let Val::Map(env_map) = pop(stack)? else { return Err(RuntimeTrap::error("expected map")) };
            let cwd_val = pop(stack)?;
            let Val::List(arg_items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [str]")) };
            let cmd_val = pop(stack)?;
            let cmd = cmd_val.as_str()?;
            let cwd = cwd_val.as_str()?;
            let stdin_text = stdin_val.as_str()?;
            let args: Vec<String> = {
                let g = arg_items.lock().unwrap();
                let mut out = Vec::with_capacity(g.len());
                for item in g.iter() {
                    out.push(item.as_str()?.to_string());
                }
                out
            };
            let env_pairs: Vec<(String, String)> = {
                let g = env_map.lock().unwrap();
                let mut out = Vec::with_capacity(g.entries.len());
                for (k, v) in g.iter() {
                    let MapKey::Str(ks) = k else { return Err(RuntimeTrap::error("expected Map<str, str>")) };
                    out.push((ks.to_string(), v.as_str()?.to_string()));
                }
                out
            };
            let output = if let Some(timeout_ms) = timeout_ms {
                crypto::exec_run_ex(cmd, &args, cwd, &env_pairs, stdin_text, timeout_ms)
            } else {
                crypto::exec_run_ctx(&pop_context(stack)?, cmd, &args, cwd, &env_pairs, stdin_text)
            };
            match output {
                Ok((code, stdout_s, stderr_s)) => {
                    rt.charge_heap(stdout_s.len().saturating_add(stderr_s.len()))?;
                    let tup = Val::Struct(rt.fields(vec![
                        Val::Int(code),
                        Val::Str(stdout_s.into()),
                        Val::Str(stderr_s.into()),
                    ])?);
                    stack.push(Val::Ok(Box::new(tup)));
                }
                Err(e) => stack.push(Val::Err(Box::new(Val::Str(e.into())))),
            }
        }
        Op::ExecSpawn => {
            let stdin_val = pop(stack)?;
            let clean_env = pop(stack)?.as_bool()?;
            let Val::Map(env_map) = pop(stack)? else { return Err(RuntimeTrap::error("expected map")) };
            let cwd_val = pop(stack)?;
            let Val::List(arg_items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [str]")) };
            let cmd_val = pop(stack)?;
            let cmd = cmd_val.as_str()?;
            let cwd = cwd_val.as_str()?;
            let stdin_text = stdin_val.as_str()?;
            let args: Vec<String> = {
                let g = arg_items.lock().unwrap();
                let mut out = Vec::with_capacity(g.len());
                for item in g.iter() {
                    out.push(item.as_str()?.to_string());
                }
                out
            };
            let env_pairs: Vec<(String, String)> = {
                let g = env_map.lock().unwrap();
                let mut out = Vec::with_capacity(g.entries.len());
                for (k, v) in g.iter() {
                    let MapKey::Str(ks) = k else { return Err(RuntimeTrap::error("expected Map<str, str>")) };
                    out.push((ks.to_string(), v.as_str()?.to_string()));
                }
                out
            };
            match crypto::exec_spawn(cmd, &args, cwd, &env_pairs, clean_env, stdin_text) {
                Ok(handle) => stack.push(Val::Ok(Box::new(Val::Int(handle)))),
                Err(e) => stack.push(Val::Err(Box::new(Val::Str(e.into())))),
            }
        }
        Op::ExecKill => {
            let handle = pop(stack)?.as_i64()?;
            stack.push(Val::Bool(crypto::exec_kill(handle)));
        }
        Op::ProcExecKill => {
            let handle = pop(stack)?.as_i64()?;
            stack.push(Val::Ok(Box::new(Val::Bool(crypto::proc_exec_kill(handle)))));
        }
        Op::ExecWait => {
            let max_bytes = pop(stack)?.as_i64()?;
            let timeout_ms = pop(stack)?.as_i64()?;
            let handle = pop(stack)?.as_i64()?;
            match crypto::exec_wait(handle, timeout_ms, max_bytes) {
                Ok((code, stdout_s, stderr_s)) => {
                    rt.charge_heap(stdout_s.len().saturating_add(stderr_s.len()))?;
                    let tup = Val::Struct(rt.fields(vec![
                        Val::Int(code),
                        Val::Str(stdout_s.into()),
                        Val::Str(stderr_s.into()),
                    ])?);
                    stack.push(Val::Ok(Box::new(tup)));
                }
                Err(e) => stack.push(Val::Err(Box::new(Val::Str(e.into())))),
            }
        }
        Op::Ed25519PublicKey => {
            let Val::List(items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [u8]")) };
            let seed: Vec<u8> = {
                let g = items.lock().unwrap();
                let mut buf = Vec::with_capacity(g.len());
                for item in g.iter() {
                    let Val::U8(b) = *item else { return Err(RuntimeTrap::error("expected [u8]")) };
                    buf.push(b);
                }
                buf
            };
            match crypto::ed25519_public_key(&seed) {
                Ok(pk) => {
                    rt.charge_heap(pk.len())?;
                    let elems: Vec<Val> = pk.into_iter().map(Val::U8).collect();
                    stack.push(Val::Ok(Box::new(Val::List(Arc::new(Mutex::new(elems))))));
                }
                Err(e) => stack.push(Val::Err(Box::new(Val::Str(e.into())))),
            }
        }
        Op::Ed25519Sign => {
            let Val::List(msg_items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [u8]")) };
            let Val::List(seed_items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [u8]")) };
            let seed: Vec<u8> = {
                let g = seed_items.lock().unwrap();
                let mut buf = Vec::with_capacity(g.len());
                for item in g.iter() {
                    let Val::U8(b) = *item else { return Err(RuntimeTrap::error("expected [u8]")) };
                    buf.push(b);
                }
                buf
            };
            let msg: Vec<u8> = {
                let g = msg_items.lock().unwrap();
                let mut buf = Vec::with_capacity(g.len());
                for item in g.iter() {
                    let Val::U8(b) = *item else { return Err(RuntimeTrap::error("expected [u8]")) };
                    buf.push(b);
                }
                buf
            };
            match crypto::ed25519_sign(&seed, &msg) {
                Ok(sig) => {
                    rt.charge_heap(sig.len())?;
                    let elems: Vec<Val> = sig.into_iter().map(Val::U8).collect();
                    stack.push(Val::Ok(Box::new(Val::List(Arc::new(Mutex::new(elems))))));
                }
                Err(e) => stack.push(Val::Err(Box::new(Val::Str(e.into())))),
            }
        }
        Op::Ed25519Verify => {
            let Val::List(sig_items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [u8]")) };
            let Val::List(msg_items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [u8]")) };
            let Val::List(pk_items) = pop(stack)? else { return Err(RuntimeTrap::error("expected [u8]")) };
            let extract = |items: Arc<Mutex<Vec<Val>>>| -> Result<Vec<u8>, RuntimeTrap> {
                let g = items.lock().unwrap();
                let mut buf = Vec::with_capacity(g.len());
                for item in g.iter() {
                    let Val::U8(b) = *item else { return Err(RuntimeTrap::error("expected [u8]")) };
                    buf.push(b);
                }
                Ok(buf)
            };
            let pk = extract(pk_items)?;
            let msg = extract(msg_items)?;
            let sig = extract(sig_items)?;
            stack.push(Val::Bool(crypto::ed25519_verify(&pk, &msg, &sig)));
        }
        Op::Assert(line, text) => {
            if !pop(stack)?.as_bool()? {
                rt.trap = Some(RuntimeTrap::AssertFailed(format!("assertion failed at line {line}: {text}")));
            }
        }
        Op::JumpIfFalse(target) => {
            if !pop(stack)?.as_bool()? {
                return Ok(Some(*target));
            }
        }
        Op::Jump(target) => return Ok(Some(*target)),
        Op::Print(argc) => {
            let start = stack.len().checked_sub(*argc).ok_or_else(|| RuntimeTrap::error("missing operands"))?;
            let items: Vec<Val> = stack.drain(start..).collect();
            if rt.captured_output.is_some() || allow_io {
                let mut text = String::new();
                let limit = rt.arena.cap_limit.unwrap_or(usize::MAX);
                for (i, value) in items.iter().enumerate() {
                    if i > 0 { text.push(' '); }
                    value.write_value(m, Some(&mut rt.arena), &mut text, limit, 0)?;
                }
                if rt.captured_output.is_some() {
                    rt.charge_heap(text.len())?;
                }
                if let Some(output) = &mut rt.captured_output {
                    output.push(text);
                } else {
                    println!("{text}");
                }
            }
            stack.push(Val::Void);
        }
        Op::Pop => {
            stack.pop();
        }
        Op::Call(_, _) | Op::Send(_) | Op::Recv | Op::RecvTimeout | Op::MutexLock(_) | Op::MutexUnlock(_) | Op::Ret
        | Op::ListMap | Op::ListFilter | Op::ListAny => unreachable!(),
    }
    Ok(None)
}

fn format_trap(t: RuntimeTrap) -> String {
    match t {
        RuntimeTrap::FuelExhausted => "[fuel_exhausted] CPU fuel exhausted".into(),
        RuntimeTrap::Timeout(ms) => format!("timed out after {ms} ms"),
        RuntimeTrap::ArenaOom(msg) => format!("[arena_oom] {msg}"),
        RuntimeTrap::Exit(status) => format!("program requested exit({status})"),
        RuntimeTrap::AssertFailed(msg) => msg,
        RuntimeTrap::RuntimeError(msg) => msg,
    }
}

pub fn exec_program(mut m: BytecodeModule, fi: usize, args: Vec<OsString>) -> Result<u8, String> {
    m.program_stdio = true;
    let m = Arc::new(m);
    let mut rt = RuntimeCtx::new_host();
    rt.program_args = Some(args);
    exec_func_ctx(&m, fi, &[], true, &mut rt);
    match rt.trap.take() {
        None => Ok(0),
        Some(RuntimeTrap::Exit(status)) => Ok(status),
        Some(err) => Err(format_trap(err)),
    }
}

pub fn exec_func_checked(m: &Arc<BytecodeModule>, fi: usize, args: &[Val], allow_io: bool) -> Result<Val, String> {
    let mut rt = RuntimeCtx::new_host();
    let v = exec_func_ctx(m, fi, args, allow_io, &mut rt);
    if let Some(err) = rt.trap.take() {
        Err(format_trap(err))
    } else {
        Ok(v)
    }
}

pub enum TestOutcome {
    Pass,
    Fail(String),
    Timeout(u64),
}

pub enum FuzzOutcome {
    Pass(usize),
    Fail(FuzzFailure),
    Timeout(u64),
}

pub fn exec_test(m: &Arc<BytecodeModule>, test: &CompiledTest, timeout_ms: u64) -> TestOutcome {
    let mut rt = RuntimeCtx::new_test(test.fake_clock_ms);
    if timeout_ms > 0 {
        rt.timeout_ms = timeout_ms;
        rt.deadline = Some(Instant::now() + std::time::Duration::from_millis(timeout_ms));
    }
    let val = exec_func_ctx(m, test.chunk_idx, &[], true, &mut rt);
    match rt.trap.take() {
        Some(RuntimeTrap::Timeout(ms)) => TestOutcome::Timeout(ms),
        Some(err) => TestOutcome::Fail(format_trap(err)),
        None => match val {
            Val::Err(e) => {
                let s = e.display(m, usize::MAX).unwrap_or_else(|_| format!("{e:?}"));
                TestOutcome::Fail(format!("`?` failed with Err({s})"))
            }
            Val::None => TestOutcome::Fail("`?` failed with None".into()),
            _ => TestOutcome::Pass,
        },
    }
}

pub struct FuzzFailure {
    pub run_index: usize,
    pub seed: u64,
    pub shrunk_args: Vec<(String, String)>,
    pub error: String,
}

fn make_fuzz_int(ty: &Type, n: i64) -> Val {
    match ty {
        Type::I32 => Val::I32(n as i32),
        _ => Val::Int(n),
    }
}

fn format_fuzz_val(v: &Val) -> String {
    match v {
        Val::I32(n) => n.to_string(),
        Val::Int(n) => n.to_string(),
        Val::Bool(b) => b.to_string(),
        _ => format!("{v:?}"),
    }
}

fn param_boundaries(p: &CompiledFuzzParam) -> Vec<Val> {
    match p.ty {
        Type::Bool => vec![Val::Bool(false), Val::Bool(true)],
        Type::I64 | Type::I32 => {
            let (lo, hi) = p.range.unwrap_or((0, 0));
            let mut vals = Vec::new();
            for c in [lo, hi, 0, -1, 1] {
                if c >= lo && c <= hi && !vals.contains(&c) {
                    vals.push(c);
                }
            }
            vals.into_iter().map(|v| make_fuzz_int(&p.ty, v)).collect()
        }
        _ => vec![Val::Int(0)],
    }
}

fn param_default_zero(p: &CompiledFuzzParam) -> Val {
    match p.ty {
        Type::Bool => Val::Bool(false),
        Type::I64 | Type::I32 => {
            let (lo, hi) = p.range.unwrap_or((0, 0));
            make_fuzz_int(&p.ty, 0i64.clamp(lo, hi))
        }
        _ => Val::Int(0),
    }
}

fn build_boundary_cases(params: &[CompiledFuzzParam], max_cases: usize) -> Vec<Vec<Val>> {
    if params.is_empty() || max_cases == 0 {
        return Vec::new();
    }
    let per_param: Vec<Vec<Val>> = params.iter().map(param_boundaries).collect();
    let product: usize = per_param
        .iter()
        .fold(1usize, |acc, v| acc.saturating_mul(v.len()));
    let cap = max_cases.min(64);
    if product <= cap {
        let mut out = vec![Vec::with_capacity(params.len())];
        for choices in &per_param {
            let mut next = Vec::with_capacity(out.len() * choices.len());
            for prefix in &out {
                for ch in choices {
                    let mut row = prefix.clone();
                    row.push(ch.clone());
                    next.push(row);
                }
            }
            out = next;
        }
        return out;
    }
    let mut cases: Vec<Vec<Val>> = Vec::new();
    let base: Vec<Val> = params.iter().map(param_default_zero).collect();
    let all_lo: Vec<Val> = per_param.iter().map(|v| v[0].clone()).collect();
    let all_hi: Vec<Val> = per_param
        .iter()
        .map(|v| v.get(1).cloned().unwrap_or_else(|| v[0].clone()))
        .collect();
    cases.push(all_lo);
    if cases.len() < cap {
        cases.push(all_hi);
    }
    if cases.len() < cap {
        cases.push(base.clone());
    }
    for (idx, choices) in per_param.iter().enumerate() {
        for ch in choices {
            if cases.len() >= cap {
                return cases;
            }
            let mut row = base.clone();
            row[idx] = ch.clone();
            cases.push(row);
        }
    }
    cases
}

fn draw_random_args(params: &[CompiledFuzzParam], rng: &mut SplitMix64) -> Vec<Val> {
    params
        .iter()
        .map(|p| match p.ty {
            Type::Bool => Val::Bool(rng.next_bool()),
            Type::I64 | Type::I32 => {
                let (lo, hi) = p.range.unwrap_or((0, 0));
                make_fuzz_int(&p.ty, rng.range_i64(lo, hi))
            }
            _ => Val::Int(0),
        })
        .collect()
}

fn derive_fuzz_body_seed(seed: u64, run_index: usize) -> u64 {
    let mixed = seed ^ ((run_index as u64).wrapping_add(1).wrapping_mul(0x9e3779b97f4a7c15));
    SplitMix64::new(mixed ^ 0xd1b54a32d192ed03).next_u64()
}

fn exec_fuzz_once(
    m: &Arc<BytecodeModule>,
    fuzz: &CompiledFuzz,
    args: &[Val],
    body_seed: u64,
    deadline: Option<(Instant, u64)>,
) -> TestOutcome {
    let mut rt = RuntimeCtx::new_test(None);
    rt.fuzz_rng = Some(SplitMix64::new(body_seed));
    if let Some((dl, ms)) = deadline {
        if Instant::now() >= dl {
            return TestOutcome::Timeout(ms);
        }
        rt.deadline = Some(dl);
        rt.timeout_ms = ms;
    }
    let _ = exec_func_ctx(m, fuzz.chunk_idx, args, true, &mut rt);
    match rt.trap.take() {
        Some(RuntimeTrap::Timeout(ms)) => TestOutcome::Timeout(ms),
        Some(err) => TestOutcome::Fail(format_trap(err)),
        None => TestOutcome::Pass,
    }
}

fn shrink_fuzz_args(
    m: &Arc<BytecodeModule>,
    fuzz: &CompiledFuzz,
    mut args: Vec<Val>,
    body_seed: u64,
    mut err: String,
    deadline: Option<(Instant, u64)>,
) -> (Vec<Val>, String) {
    for _ in 0..8 {
        if let Some((dl, _)) = deadline {
            if Instant::now() >= dl {
                break;
            }
        }
        let mut changed = false;
        for (idx, param) in fuzz.params.iter().enumerate() {
            match param.ty {
                Type::Bool => {
                    if matches!(args[idx], Val::Bool(true)) {
                        let mut cand = args.clone();
                        cand[idx] = Val::Bool(false);
                        if let TestOutcome::Fail(e) = exec_fuzz_once(m, fuzz, &cand, body_seed, deadline) {
                            args = cand;
                            err = e;
                            changed = true;
                        }
                    }
                }
                Type::I64 | Type::I32 => {
                    let (lo, hi) = param.range.unwrap_or((0, 0));
                    let target = 0i128.clamp(lo as i128, hi as i128);
                    let mut fail_val = args[idx].as_i64().unwrap_or(0) as i128;
                    if fail_val == target {
                        continue;
                    }
                    let mut cand = args.clone();
                    cand[idx] = make_fuzz_int(&param.ty, target as i64);
                    if let TestOutcome::Fail(e) = exec_fuzz_once(m, fuzz, &cand, body_seed, deadline) {
                        args = cand;
                        err = e;
                        changed = true;
                        continue;
                    }
                    let mut ok_val = target;
                    while (fail_val - ok_val).abs() > 1 {
                        let mid = ok_val + (fail_val - ok_val) / 2;
                        let mut try_args = args.clone();
                        try_args[idx] = make_fuzz_int(&param.ty, mid as i64);
                        if let TestOutcome::Fail(e) = exec_fuzz_once(m, fuzz, &try_args, body_seed, deadline) {
                            fail_val = mid;
                            args = try_args;
                            err = e;
                            changed = true;
                        } else {
                            ok_val = mid;
                        }
                    }
                }
                _ => {}
            }
        }
        if !changed {
            break;
        }
    }
    (args, err)
}

pub fn exec_fuzz(
    m: &Arc<BytecodeModule>,
    fuzz: &CompiledFuzz,
    seed: u64,
    runs: usize,
    timeout_ms: u64,
) -> FuzzOutcome {
    let deadline = (timeout_ms > 0).then(|| (Instant::now() + std::time::Duration::from_millis(timeout_ms), timeout_ms));
    let boundaries = build_boundary_cases(&fuzz.params, runs);
    let mut rng = SplitMix64::new(seed);
    for run_index in 0..runs {
        if let Some((dl, ms)) = deadline {
            if Instant::now() >= dl {
                return FuzzOutcome::Timeout(ms);
            }
        }
        let args = if run_index < boundaries.len() {
            boundaries[run_index].clone()
        } else {
            draw_random_args(&fuzz.params, &mut rng)
        };
        let body_seed = derive_fuzz_body_seed(seed, run_index);
        match exec_fuzz_once(m, fuzz, &args, body_seed, deadline) {
            TestOutcome::Pass => {}
            TestOutcome::Timeout(ms) => return FuzzOutcome::Timeout(ms),
            TestOutcome::Fail(err) => {
                let (shrunk, shrunk_err) = shrink_fuzz_args(m, fuzz, args, body_seed, err, deadline);
                let shrunk_args = fuzz
                    .params
                    .iter()
                    .zip(&shrunk)
                    .map(|(p, v)| (p.name.clone(), format_fuzz_val(v)))
                    .collect();
                return FuzzOutcome::Fail(FuzzFailure {
                    run_index,
                    seed,
                    shrunk_args,
                    error: shrunk_err,
                });
            }
        }
    }
    FuzzOutcome::Pass(runs)
}

pub fn exec_isolate(
    m: &Arc<BytecodeModule>,
    fi: usize,
    fuel_limit: u64,
    mem_limit_bytes: usize,
    allow_io: bool,
) -> IsolateOutcome {
    let mut rt = RuntimeCtx::new_isolate(fuel_limit, mem_limit_bytes, allow_io);
    let val = exec_func_ctx(m, fi, &[], allow_io, &mut rt);
    let result = match rt.trap.take() {
        Some(t) => Err(t),
        None => val.display(m, mem_limit_bytes.max(32)),
    };
    let captured_output = rt.captured_output.take().unwrap_or_default();
    IsolateOutcome {
        result,
        fuel_used: rt.fuel_used,
        fuel_limit,
        peak_arena_bytes: rt.arena.peak_pos,
        mem_limit_bytes,
        captured_output,
    }
}

pub fn exec_func_ctx(m: &Arc<BytecodeModule>, fi: usize, args: &[Val], allow_io: bool, rt: &mut RuntimeCtx) -> Val {
    exec_func_ctx_muts(m, fi, args, allow_io, rt).0
}

fn trace_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("MAGIC_VM_TRACE_UNBOXED").is_some_and(|v| v == "1"))
}

fn try_exec_scalar(m: &BytecodeModule, fi: usize, args: &[Val], rt: &mut RuntimeCtx) -> Option<Val> {
    let sig = &m.scalar_chunk(fi)?.signature;
    if sig.params.len() != args.len() {
        return None;
    }
    if !sig.params.iter().zip(args).all(|(kind, arg)| kind.unpack(arg).is_some()) {
        return None;
    }
    let func = FastFunc::get(m, fi)?;
    let depth = MAX_CALL_DEPTH - rt.call_depth;
    let slots = func.max_frame_slots(m, fi)?.checked_mul(depth)?;
    if slots > MAX_SCALAR_STACK_SLOTS {
        return None;
    }
    if rt.scalar_frames.len() < slots {
        rt.scalar_frames.resize(slots, 0);
    }
    for ((slot, kind), arg) in rt.scalar_frames.iter_mut().zip(&sig.params).zip(args) {
        *slot = kind.unpack(arg)?;
    }
    let trace = trace_enabled();
    Some(match func.run(m, depth, &mut rt.scalar_frames[..slots]) {
        Ok(value) => {
            if trace {
                eprintln!("unboxed scalar");
            }
            sig.ret.pack(value)
        }
        Err(error) => {
            rt.trap = Some(RuntimeTrap::error(error));
            Val::Void
        }
    })
}

fn exec_func_ctx_muts(
    m: &Arc<BytecodeModule>,
    fi: usize,
    args: &[Val],
    allow_io: bool,
    rt: &mut RuntimeCtx,
) -> (Val, Vec<Val>) {
    let chunk = &m.chunks[fi];
    if args.len() != chunk.params {
        rt.trap = Some(RuntimeTrap::RuntimeError(format!(
            "wrong argument count for `{}` (expected {}, got {})", chunk.name, chunk.params, args.len()
        )));
        return (Val::Void, Vec::new());
    }
    if rt.call_depth >= MAX_CALL_DEPTH {
        rt.trap = Some(if rt.fuel_limit.is_some() {
            RuntimeTrap::FuelExhausted
        } else {
            RuntimeTrap::RuntimeError("VM call depth exceeded".into())
        });
        return (Val::Void, Vec::new());
    }
    if rt.fuel_limit.is_none()
        && rt.arena.cap_limit.is_none()
        && rt.sched.is_none()
        && rt.deadline.is_none()
        && rt.trap.is_none()
        && let Some(result) = try_exec_scalar(m, fi, args, rt)
    {
        return (result, Vec::new());
    }
    rt.call_depth += 1;
    let lock_mark = rt.active_locks.len();
    let mut locals = vec![Val::Void; chunk.locals];
    for (i, a) in args.iter().enumerate() {
        locals[i] = a.clone();
    }
    let mut stack: Vec<Val> = Vec::with_capacity(32);
    let mut ip = 0usize;
    let mut ret_val = Val::Void;
    let loops = if rt.fuel_limit.is_none()
        && rt.arena.cap_limit.is_none()
        && rt.sched.is_none()
        && rt.deadline.is_none()
    {
        chunk.loops()
    } else {
        None
    };
    let mut rejected_mask: u64 = 0;
    let mut rejected_extra: Vec<bool> = Vec::new();
    while ip < chunk.code.len() {
        if rt.trap.is_some() {
            break;
        }
        if let Some(table) = loops
            && stack.is_empty()
            && let Some(ridx) = table.region_index(ip)
        {
            let rejected = if ridx < 64 {
                (rejected_mask & (1u64 << ridx)) != 0
            } else {
                rejected_extra.get(ridx - 64).copied().unwrap_or(false)
            };
            if !rejected {
                let region = table.get(ridx);
                match region.run(&mut locals, &mut rt.arena) {
                    Ok(true) => {
                        if trace_enabled() {
                            region.trace();
                        }
                        ip = region.exit;
                        continue;
                    }
                    Ok(false) => {
                        if ridx < 64 {
                            rejected_mask |= 1u64 << ridx;
                        } else {
                            let extra_idx = ridx - 64;
                            if rejected_extra.len() <= extra_idx {
                                rejected_extra.resize(extra_idx + 1, false);
                            }
                            rejected_extra[extra_idx] = true;
                        }
                    }
                    Err(err) => {
                        rt.trap = Some(err);
                        break;
                    }
                }
            }
        }
        if let Err(err) = rt.charge_fuel(1) {
            rt.trap = Some(err);
            break;
        }
        match &chunk.code[ip] {
            Op::Call(callee, argc) => {
                let Some(start) = stack.len().checked_sub(*argc) else {
                    rt.trap = Some(RuntimeTrap::error("missing call arguments"));
                    break;
                };
                let call_args: Vec<Val> = stack.drain(start..).collect();
                let (res, mut_outs) = exec_func_ctx_muts(m, *callee, &call_args, allow_io, rt);
                if rt.trap.is_some() {
                    break;
                }
                stack.push(res);
                for mv in mut_outs {
                    stack.push(mv);
                }
            }
            Op::Send(owned) => {
                let (Some(val), Some(Val::Chan(ch))) = (stack.pop(), stack.pop()) else {
                    rt.trap = Some(RuntimeTrap::error("expected channel and value"));
                    break;
                };
                let val = match if *owned { Ok(val) } else { deep_clone_val(&val, rt, 0) } {
                    Ok(v) => v,
                    Err(err) => {
                        rt.trap = Some(err);
                        break;
                    }
                };
                let sched = match rt.ensure_sched(m) {
                    Ok(sched) => sched,
                    Err(err) => {
                        rt.trap = Some(err);
                        break;
                    }
                };
                let scope = rt.scopes.last().cloned();
                if let Err(err) = ch.send_blocking(val, &sched, scope.as_deref(), || rt.run_next_task(m, &sched)) {
                    rt.trap = Some(err);
                    break;
                }
                stack.push(Val::Void);
            }
            Op::Recv => {
                let Some(Val::Chan(ch)) = stack.pop() else {
                    rt.trap = Some(RuntimeTrap::error("expected channel"));
                    break;
                };
                let sched = match rt.ensure_sched(m) {
                    Ok(sched) => sched,
                    Err(err) => {
                        rt.trap = Some(err);
                        break;
                    }
                };
                let scope = rt.scopes.last().cloned();
                match ch.recv_blocking(&sched, scope.as_deref(), || rt.run_next_task(m, &sched)) {
                    Ok(val) => stack.push(val),
                    Err(err) => {
                        rt.trap = Some(err);
                        break;
                    }
                }
            }
            Op::RecvTimeout => {
                let (Some(tms_val), Some(Val::Chan(ch))) = (stack.pop(), stack.pop()) else {
                    rt.trap = Some(RuntimeTrap::error("expected channel and timeout"));
                    break;
                };
                let timeout_ms = match tms_val.as_i64() {
                    Ok(v) => v,
                    Err(err) => {
                        rt.trap = Some(err);
                        break;
                    }
                };
                let sched = match rt.ensure_sched(m) {
                    Ok(sched) => sched,
                    Err(err) => {
                        rt.trap = Some(err);
                        break;
                    }
                };
                let scope = rt.scopes.last().cloned();
                match ch.recv_timeout_blocking(timeout_ms, &sched, scope.as_deref(), || rt.run_next_task(m, &sched)) {
                    Ok(Some(val)) => stack.push(Val::Some(Box::new(val))),
                    Ok(None) => stack.push(Val::None),
                    Err(err) => {
                        rt.trap = Some(err);
                        break;
                    }
                }
            }
            Op::MutexLock(slot) => {
                let Some(Val::Mutex(mu)) = stack.pop() else {
                    rt.trap = Some(RuntimeTrap::error("expected mutex"));
                    break;
                };
                let sched = rt.sched.clone();
                let scope = rt.scopes.last().cloned();
                let locked_val = if let Some(ref s) = sched {
                    mu.lock_blocking(Some(s), scope.as_deref(), || rt.run_next_task(m, s))
                } else {
                    mu.lock_blocking(None, scope.as_deref(), || Ok(()))
                };
                match locked_val {
                    Ok(v) => {
                        locals[*slot] = v;
                        rt.active_locks.push((mu, *slot));
                    }
                    Err(err) => {
                        rt.trap = Some(err);
                        break;
                    }
                }
            }
            Op::MutexUnlock(slot) => {
                if let Some((mu, lslot)) = rt.active_locks.pop() {
                    debug_assert_eq!(lslot, *slot);
                    let new_val = std::mem::replace(&mut locals[lslot], Val::Void);
                    mu.unlock(new_val, rt.sched.as_deref());
                }
            }
            Op::Ret => {
                ret_val = stack.pop().unwrap_or(Val::Void);
                break;
            }
            op => {
                if let Some(target) = exec_common_op(op, m, &mut locals, &mut stack, allow_io, rt) {
                    ip = target;
                    continue;
                }
                if rt.trap.is_some() {
                    break;
                }
            }
        }
        ip += 1;
    }
    while rt.active_locks.len() > lock_mark {
        if let Some((mu, lslot)) = rt.active_locks.pop() {
            let val = std::mem::replace(&mut locals[lslot], Val::Void);
            mu.unlock(val, rt.sched.as_deref());
        }
    }
    rt.call_depth -= 1;
    let mut_outs = if chunk.mut_params.is_empty() {
        Vec::new()
    } else {
        chunk.mut_params.iter().map(|&slot| locals[slot].clone()).collect()
    };
    (ret_val, mut_outs)
}

fn release_task_locks(task: &mut GreenTask, sched: Option<&Scheduler>) {
    while let Some((mu, frame_idx, slot)) = task.active_locks.pop() {
        let val = task
            .frames
            .get_mut(frame_idx)
            .and_then(|f| f.locals.get_mut(slot))
            .map(|l| std::mem::replace(l, Val::Void))
            .unwrap_or(Val::Void);
        mu.unlock(val, sched);
    }
}

pub fn step_task(
    m: &Arc<BytecodeModule>,
    mut task: GreenTask,
    rt: &mut RuntimeCtx,
    budget: usize,
) -> StepOutcome {
    let mut steps = 0usize;
    while steps < budget {
        if task.frames.len() > MAX_CALL_DEPTH {
            release_task_locks(&mut task, rt.sched.as_deref());
            rt.trap = Some(RuntimeTrap::error("VM call depth exceeded"));
            return StepOutcome::Done(task.scope);
        }
        let Some(frame) = task.frames.last_mut() else {
            release_task_locks(&mut task, rt.sched.as_deref());
            return StepOutcome::Done(task.scope);
        };
        let chunk = &m.chunks[frame.fi];
        if frame.ip >= chunk.code.len() {
            let mut_outs: Vec<Val> = chunk.mut_params.iter().map(|&slot| frame.locals[slot].clone()).collect();
            task.frames.pop();
            if let Some(caller) = task.frames.last_mut() {
                rt.arena.heap_bytes = rt.arena.heap_bytes.saturating_sub(frame_bytes(chunk.locals));
                caller.stack.push(Val::Void);
                for mv in mut_outs {
                    caller.stack.push(mv);
                }
            } else {
                return StepOutcome::Done(task.scope);
            }
            continue;
        }
        let op = &chunk.code[frame.ip];
        if let Err(err) = rt.charge_fuel(1) {
            rt.trap = Some(err);
            return StepOutcome::Done(task.scope);
        }
        steps += 1;
        match op {
            Op::ScopeEnter => {
                task.scopes.push(ScopeState::new());
                frame.ip += 1;
            }
            Op::Spawn(fi, argc) => {
                let Some(scope) = task.scopes.last() else {
                    rt.trap = Some(RuntimeTrap::error("spawn outside scope"));
                    return StepOutcome::Done(task.scope);
                };
                let Some(start) = frame.stack.len().checked_sub(*argc) else {
                    rt.trap = Some(RuntimeTrap::error("missing operands"));
                    return StepOutcome::Done(task.scope);
                };
                if let Err(trap) = rt.charge_heap(task_bytes(m.chunks[*fi].locals)) {
                    rt.trap = Some(trap);
                    return StepOutcome::Done(task.scope);
                }
                let args = frame.stack.drain(start..).collect();
                rt.sched.as_ref().unwrap().spawn_in_scope(m, *fi, args, task.allow_io, scope);
                frame.ip += 1;
            }
            Op::ScopeExit => {
                if let Some(scope) = task.scopes.last().cloned() {
                    if let Some(trap) = scope.failure() {
                        rt.trap = Some(trap);
                        return StepOutcome::Done(task.scope);
                    }
                    if scope.pending() {
                        match scope.park_parent(task) {
                            Ok(()) => return StepOutcome::Suspended,
                            Err(current) => {
                                task = current;
                                continue;
                            }
                        }
                    }
                    task.scopes.pop();
                }
                frame.ip += 1;
            }
            Op::Call(callee, argc) => {
                let Some(start) = frame.stack.len().checked_sub(*argc) else {
                    rt.trap = Some(RuntimeTrap::error("missing call arguments"));
                    return StepOutcome::Done(task.scope);
                };
                let call_args: Vec<Val> = frame.stack.drain(start..).collect();
                frame.ip += 1;
                let c = &m.chunks[*callee];
                if let Err(err) = rt.charge_heap(frame_bytes(c.locals)) {
                    rt.trap = Some(err);
                    return StepOutcome::Done(task.scope);
                }
                let mut locals = vec![Val::Void; c.locals];
                for (i, a) in call_args.into_iter().enumerate() {
                    locals[i] = a;
                }
                task.frames.push(TaskFrame {
                    fi: *callee,
                    locals,
                    stack: Vec::with_capacity(16),
                    ip: 0,
                });
            }
            Op::Ret => {
                let ret = frame.stack.pop().unwrap_or(Val::Void);
                let mut_outs: Vec<Val> = chunk.mut_params.iter().map(|&slot| frame.locals[slot].clone()).collect();
                task.frames.pop();
                if let Some(caller) = task.frames.last_mut() {
                    rt.arena.heap_bytes = rt.arena.heap_bytes.saturating_sub(frame_bytes(chunk.locals));
                    caller.stack.push(ret);
                    for mv in mut_outs {
                        caller.stack.push(mv);
                    }
                } else {
                    return StepOutcome::Done(task.scope);
                }
            }
            Op::MutexLock(slot) => {
                let Some(Val::Mutex(mu)) = frame.stack.pop() else {
                    release_task_locks(&mut task, rt.sched.as_deref());
                    rt.trap = Some(RuntimeTrap::error("expected mutex"));
                    return StepOutcome::Done(task.scope);
                };
                let frame_idx = task.frames.len() - 1;
                let slot_id = *slot;
                match mu.try_lock_green(task, frame_idx, slot_id) {
                    Ok((val, mut t)) => {
                        t.frames[frame_idx].locals[slot_id] = val;
                        t.frames[frame_idx].ip += 1;
                        t.active_locks.push((mu, frame_idx, slot_id));
                        task = t;
                    }
                    Err(()) => return StepOutcome::Suspended,
                }
            }
            Op::MutexUnlock(slot) => {
                let slot_id = *slot;
                if let Some((mu, frame_idx, lslot)) = task.active_locks.pop() {
                    debug_assert_eq!(lslot, slot_id);
                    let new_val = std::mem::replace(&mut task.frames[frame_idx].locals[lslot], Val::Void);
                    mu.unlock(new_val, rt.sched.as_deref());
                }
                task.frames.last_mut().unwrap().ip += 1;
            }
            Op::Send(owned) => {
                let (Some(val), Some(Val::Chan(ch))) = (frame.stack.pop(), frame.stack.pop()) else {
                    rt.trap = Some(RuntimeTrap::error("expected channel and value"));
                    return StepOutcome::Done(task.scope);
                };
                let val = match if *owned { Ok(val) } else { deep_clone_val(&val, rt, 0) } {
                    Ok(v) => v,
                    Err(err) => {
                        rt.trap = Some(err);
                        return StepOutcome::Done(task.scope);
                    }
                };
                let Some(sched) = rt.sched.clone() else {
                    rt.trap = Some(RuntimeTrap::error("missing task scheduler"));
                    return StepOutcome::Done(task.scope);
                };
                match ch.try_send_green(val, task, &sched) {
                    Ok(t) => {
                        task = t;
                        let top = task.frames.last_mut().unwrap();
                        top.stack.push(Val::Void);
                        top.ip += 1;
                    }
                    Err(()) => return StepOutcome::Suspended,
                }
            }
            Op::Recv => {
                let Some(Val::Chan(ch)) = frame.stack.pop() else {
                    rt.trap = Some(RuntimeTrap::error("expected channel"));
                    return StepOutcome::Done(task.scope);
                };
                let Some(sched) = rt.sched.clone() else {
                    rt.trap = Some(RuntimeTrap::error("missing task scheduler"));
                    return StepOutcome::Done(task.scope);
                };
                match ch.try_recv_green(task, &sched) {
                    Ok((val, t)) => {
                        task = t;
                        let top = task.frames.last_mut().unwrap();
                        top.stack.push(val);
                        top.ip += 1;
                    }
                    Err(()) => return StepOutcome::Suspended,
                }
            }
            Op::RecvTimeout => {
                let slen = frame.stack.len();
                if slen < 2 {
                    rt.trap = Some(RuntimeTrap::error("expected channel and timeout"));
                    return StepOutcome::Done(task.scope);
                }
                let timeout_ms = match frame.stack[slen - 1].as_i64() {
                    Ok(v) => v,
                    Err(err) => {
                        rt.trap = Some(err);
                        return StepOutcome::Done(task.scope);
                    }
                };
                let Val::Chan(ref ch) = frame.stack[slen - 2] else {
                    rt.trap = Some(RuntimeTrap::error("expected channel"));
                    return StepOutcome::Done(task.scope);
                };
                let ch = Arc::clone(ch);
                let Some(sched) = rt.sched.clone() else {
                    rt.trap = Some(RuntimeTrap::error("missing task scheduler"));
                    return StepOutcome::Done(task.scope);
                };
                if let Some(val) = ch.try_recv_now(&sched) {
                    frame.stack.pop();
                    frame.stack.pop();
                    task.recv_deadline = None;
                    frame.stack.push(Val::Some(Box::new(val)));
                    frame.ip += 1;
                } else if timeout_ms <= 0 {
                    frame.stack.pop();
                    frame.stack.pop();
                    task.recv_deadline = None;
                    frame.stack.push(Val::None);
                    frame.ip += 1;
                } else {
                    let deadline = *task
                        .recv_deadline
                        .get_or_insert_with(|| std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms as u64));
                    let now = std::time::Instant::now();
                    if now >= deadline {
                        frame.stack.pop();
                        frame.stack.pop();
                        task.recv_deadline = None;
                        frame.stack.push(Val::None);
                        frame.ip += 1;
                    } else if sched.has_queued() {
                        return StepOutcome::Yield(task);
                    } else {
                        let rem = deadline.saturating_duration_since(now);
                        if sched.is_local() {
                            std::thread::sleep(rem.min(std::time::Duration::from_millis(1)));
                        } else {
                            ch.wait_briefly(rem.min(std::time::Duration::from_millis(5)));
                        }
                        if let Some(val) = ch.try_recv_now(&sched) {
                            frame.stack.pop();
                            frame.stack.pop();
                            task.recv_deadline = None;
                            frame.stack.push(Val::Some(Box::new(val)));
                            frame.ip += 1;
                        } else if std::time::Instant::now() >= deadline {
                            frame.stack.pop();
                            frame.stack.pop();
                            task.recv_deadline = None;
                            frame.stack.push(Val::None);
                            frame.ip += 1;
                        } else {
                            return StepOutcome::Yield(task);
                        }
                    }
                }
            }
            Op::SleepMs if rt.fake_clock_ms.is_none() => {
                let Some(top) = frame.stack.last() else {
                    rt.trap = Some(RuntimeTrap::error("expected sleep duration"));
                    return StepOutcome::Done(task.scope);
                };
                let ms = match top.as_i64() {
                    Ok(v) => v,
                    Err(err) => {
                        rt.trap = Some(err);
                        return StepOutcome::Done(task.scope);
                    }
                };
                if ms <= 0 {
                    frame.stack.pop();
                    task.recv_deadline = None;
                    frame.stack.push(Val::Void);
                    frame.ip += 1;
                } else {
                    let now = Instant::now();
                    if let Some(rt_dl) = rt.deadline {
                        if now >= rt_dl {
                            rt.trap = Some(RuntimeTrap::Timeout(rt.timeout_ms));
                            return StepOutcome::Done(task.scope);
                        }
                    }
                    let deadline = *task
                        .recv_deadline
                        .get_or_insert_with(|| now + std::time::Duration::from_millis(ms as u64));
                    if now >= deadline {
                        frame.stack.pop();
                        task.recv_deadline = None;
                        frame.stack.push(Val::Void);
                        frame.ip += 1;
                    } else if rt.sched.as_ref().is_some_and(|s| s.has_queued()) {
                        return StepOutcome::Yield(task);
                    } else {
                        let mut rem = deadline.saturating_duration_since(now);
                        if let Some(rt_dl) = rt.deadline {
                            rem = rem.min(rt_dl.saturating_duration_since(now));
                        }
                        std::thread::sleep(rem.min(std::time::Duration::from_millis(5)));
                        if let Some(rt_dl) = rt.deadline {
                            if Instant::now() >= rt_dl {
                                rt.trap = Some(RuntimeTrap::Timeout(rt.timeout_ms));
                                return StepOutcome::Done(task.scope);
                            }
                        }
                        if Instant::now() >= deadline {
                            frame.stack.pop();
                            task.recv_deadline = None;
                            frame.stack.push(Val::Void);
                            frame.ip += 1;
                        } else {
                            return StepOutcome::Yield(task);
                        }
                    }
                }
            }
            Op::SleepCtx => {
                let slen = frame.stack.len();
                if slen < 2 {
                    rt.trap = Some(RuntimeTrap::error("expected context and sleep duration"));
                    return StepOutcome::Done(task.scope);
                }
                let ms = match frame.stack[slen - 1].as_i64() {
                    Ok(v) => v,
                    Err(err) => {
                        rt.trap = Some(err);
                        return StepOutcome::Done(task.scope);
                    }
                };
                let Val::Context(ctx) = frame.stack[slen - 2].clone() else {
                    rt.trap = Some(RuntimeTrap::error("expected context"));
                    return StepOutcome::Done(task.scope);
                };
                if let Some(err) = ctx.error() {
                    frame.stack.pop();
                    frame.stack.pop();
                    task.recv_deadline = None;
                    frame.stack.push(context_result(Err(err)));
                    frame.ip += 1;
                } else if ms <= 0 {
                    frame.stack.pop();
                    frame.stack.pop();
                    task.recv_deadline = None;
                    frame.stack.push(context_result(Ok(Val::Bool(true))));
                    frame.ip += 1;
                } else {
                    let deadline = *task
                        .recv_deadline
                        .get_or_insert_with(|| Instant::now() + std::time::Duration::from_millis(ms as u64));
                    let now = Instant::now();
                    if now >= deadline {
                        frame.stack.pop();
                        frame.stack.pop();
                        task.recv_deadline = None;
                        frame.stack.push(context_result(Ok(Val::Bool(true))));
                        frame.ip += 1;
                    } else if rt.sched.as_ref().is_some_and(|s| s.has_queued()) {
                        return StepOutcome::Yield(task);
                    } else {
                        let rem = deadline.saturating_duration_since(now);
                        ctx.wait_briefly(rem.min(std::time::Duration::from_millis(5)));
                        if let Some(err) = ctx.error() {
                            frame.stack.pop();
                            frame.stack.pop();
                            task.recv_deadline = None;
                            frame.stack.push(context_result(Err(err)));
                            frame.ip += 1;
                        } else if Instant::now() >= deadline {
                            frame.stack.pop();
                            frame.stack.pop();
                            task.recv_deadline = None;
                            frame.stack.push(context_result(Ok(Val::Bool(true))));
                            frame.ip += 1;
                        } else {
                            return StepOutcome::Yield(task);
                        }
                    }
                }
            }
            Op::ChanCtx(send) => {
                let need = if *send { 3 } else { 2 };
                let slen = frame.stack.len();
                if slen < need {
                    rt.trap = Some(RuntimeTrap::error("expected context channel arguments"));
                    return StepOutcome::Done(task.scope);
                }
                let ch_idx = if *send { slen - 2 } else { slen - 1 };
                let ctx_idx = ch_idx - 1;
                let Val::Chan(ref ch) = frame.stack[ch_idx] else {
                    rt.trap = Some(RuntimeTrap::error("expected channel"));
                    return StepOutcome::Done(task.scope);
                };
                let ch = Arc::clone(ch);
                let Val::Context(ctx) = frame.stack[ctx_idx].clone() else {
                    rt.trap = Some(RuntimeTrap::error("expected context"));
                    return StepOutcome::Done(task.scope);
                };
                let Some(sched) = rt.sched.clone() else {
                    rt.trap = Some(RuntimeTrap::error("missing task scheduler"));
                    return StepOutcome::Done(task.scope);
                };
                let done = if let Some(ref transfer) = task.chan_transfer {
                    ch.poll_transfer_ctx(&ctx, transfer)
                } else if let Some(err) = ctx.error() {
                    Some(Err(err))
                } else {
                    let value = if *send {
                        match deep_clone_val(&frame.stack[slen - 1], rt, 0) {
                            Ok(v) => Some(v),
                            Err(err) => {
                                rt.trap = Some(err);
                                return StepOutcome::Done(task.scope);
                            }
                        }
                    } else {
                        None
                    };
                    match ch.start_transfer_ctx(ctx.clone(), value, &sched) {
                        Ok(res) => Some(res),
                        Err(transfer) => {
                            task.chan_transfer = Some(transfer);
                            None
                        }
                    }
                };
                if let Some(result) = done {
                    task.chan_transfer = None;
                    for _ in 0..need {
                        frame.stack.pop();
                    }
                    frame.stack.push(context_result(result));
                    frame.ip += 1;
                } else if sched.has_queued() {
                    return StepOutcome::Yield(task);
                } else {
                    ch.wait_ctx_briefly(std::time::Duration::from_millis(2));
                    let polled = task.chan_transfer.as_ref().and_then(|t| ch.poll_transfer_ctx(&ctx, t));
                    if let Some(result) = polled {
                        task.chan_transfer = None;
                        for _ in 0..need {
                            frame.stack.pop();
                        }
                        frame.stack.push(context_result(result));
                        frame.ip += 1;
                    } else {
                        return StepOutcome::Yield(task);
                    }
                }
            }
            _ => {
                let next = exec_common_op(op, m, &mut frame.locals, &mut frame.stack, task.allow_io, rt);
                if rt.trap.is_some() {
                    release_task_locks(&mut task, rt.sched.as_deref());
                    return StepOutcome::Done(task.scope);
                }
                if let Some(target) = next {
                    frame.ip = target;
                } else {
                    frame.ip += 1;
                }
            }
        }
    }
    StepOutcome::Yield(task)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compile_src(src: &str) -> Arc<BytecodeModule> {
        let tokens = crate::lexer::lex(src).expect("lex succeeds");
        let mut prog = crate::parser::Parser::new(tokens).parse_program().expect("parse succeeds");
        let expr_count = crate::ast::assign_expr_ids(&mut prog);
        let (diags, type_info, concrete) = crate::check::check_program(&prog, expr_count);
        assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");
        let mir_prog = crate::mir::lower_program(&concrete, &type_info);
        Arc::new(compile_vm(&mir_prog))
    }

    #[test]
    fn stdin_read_line_requires_io_capability_and_returns_result_option_str() {
        let bad = "fn f() -> Result<Option<str>, str> {\n    return stdin_read_line()\n}\n";
        let tokens = crate::lexer::lex(bad).expect("lex succeeds");
        let mut prog = crate::parser::Parser::new(tokens).parse_program().expect("parse succeeds");
        let expr_count = crate::ast::assign_expr_ids(&mut prog);
        let (diags, _, _) = crate::check::check_program(&prog, expr_count);
        assert!(
            diags.iter().any(|d| d.code == "missing_capability" && d.message.contains("io")),
            "expected missing io capability diagnostic, got {diags:?}"
        );

        let ok = "fn f() -> Result<Option<str>, str> needs { io } {\n    return stdin_read_line()\n}\ntest \"stdin unavailable in test\" {\n    assert f() == Err(\"stdin unavailable\")\n}\n";
        let bm = compile_src(ok);
        assert!(matches!(exec_test(&bm, &bm.tests[0], 5000), TestOutcome::Pass));
    }

    #[test]
    fn exec_test_timeout_stops_infinite_loop() {
        let src = "test \"hang\" {\n    while true {}\n}\n";
        let bm = compile_src(src);
        let t0 = Instant::now();
        let outcome = exec_test(&bm, &bm.tests[0], 150);
        let elapsed = t0.elapsed();
        assert!(matches!(outcome, TestOutcome::Timeout(150)), "expected timeout, got {:?}", match outcome {
            TestOutcome::Pass => "pass".to_string(),
            TestOutcome::Fail(e) => format!("fail: {e}"),
            TestOutcome::Timeout(ms) => format!("timeout({ms})"),
        });
        assert!(elapsed < std::time::Duration::from_secs(1), "timeout took too long: {elapsed:?}");
    }

    #[test]
    fn exec_test_timeout_stops_long_sleep() {
        let src = "fn nap() needs { clock } {\n    sleep_ms(60000)\n}\n";
        let bm = compile_src(src);
        let fi = bm.chunks.iter().position(|c| c.name == "nap").expect("nap fn");
        let mut rt = RuntimeCtx::new_host();
        rt.timeout_ms = 150;
        rt.deadline = Some(Instant::now() + std::time::Duration::from_millis(150));
        let t0 = Instant::now();
        let _ = exec_func_ctx(&bm, fi, &[], true, &mut rt);
        let elapsed = t0.elapsed();
        assert!(matches!(rt.trap, Some(RuntimeTrap::Timeout(150))));
        assert!(elapsed < std::time::Duration::from_secs(1), "sleep timeout took too long: {elapsed:?}");
    }

    #[test]
    fn exec_test_timeout_stops_spawned_infinite_loop() {
        let src = "fn spin() {\n    while true {}\n}\ntest \"spawn hang\" with async {\n    scope {\n        spawn spin()\n    }\n}\n";
        let bm = compile_src(src);
        let t0 = Instant::now();
        let outcome = exec_test(&bm, &bm.tests[0], 150);
        let elapsed = t0.elapsed();
        assert!(matches!(outcome, TestOutcome::Timeout(150)));
        assert!(elapsed < std::time::Duration::from_secs(1), "spawn timeout took too long: {elapsed:?}");
    }

    #[test]
    fn distinct_mutable_arguments_write_back_left_to_right() {
        let src = r#"
fn set_two(mut first: i64, mut second: i64) -> i64 {
    first = 4
    second = 8
    return 12
}

test "distinct mutable arguments" {
    let mut xs = [0]
    let mut ys = [0]
    let result = set_two(mut xs[0], mut ys[0])
    assert result == 12
    assert xs[0] == 4
    assert ys[0] == 8
}
"#;
        let bm = compile_src(src);
        let outcome = exec_test(&bm, &bm.tests[0], 5000);
        match outcome {
            TestOutcome::Pass => (),
            TestOutcome::Fail(message) => panic!("{message}"),
            TestOutcome::Timeout(ms) => panic!("test timed out after {ms} ms"),
        }
    }

    #[test]
    fn list_equality_is_structural() {
        let src = "test \"list structural equality\" {\n    assert [1, 2] == [1, 2]\n    assert [[1], [2]] == [[1], [2]]\n    assert [1, 2] != [1, 3]\n    assert [1, 2] != [1, 2, 3]\n    let a = [1, 2]\n    let b = [1, 2]\n    assert a == b\n    let empty_a: [i64] = []\n    let empty_b: [i64] = []\n    assert empty_a == empty_b\n    assert empty_a != a\n    let names = [\"x\", \"y\"]\n    assert names == [\"x\", \"y\"]\n    assert names != [\"x\", \"z\"]\n}\n";
        let bm = compile_src(src);
        assert!(matches!(exec_test(&bm, &bm.tests[0], 5000), TestOutcome::Pass));
    }

    #[test]
    fn closure_body_executes_pending_pre_statements() {
        let src = r#"
test "closure match and lock pre statements" {
    let mut tmp = [[0]]
    let ns = [1, 2].map(|_| match true { true => { tmp.push([1]); 1 }, false => 0 })
    assert ns[0] == 1
    assert tmp.len() == 3

    let mut x = [10]
    let z = [1].map(|_| match true { true => { x.push(9); 7 }, false => 0 })
    assert z[0] == 7
    assert x.len() == 2

    let mu = Mutex.new(3)
    let locked = [1].map(|_| lock mu as v { let k = x[0]; v + k })
    assert locked[0] == 13
}
"#;
        let bm = compile_src(src);
        match exec_test(&bm, &bm.tests[0], 5000) {
            TestOutcome::Pass => (),
            TestOutcome::Fail(message) => panic!("{message}"),
            TestOutcome::Timeout(ms) => panic!("test timed out after {ms} ms"),
        }
    }

    #[test]
    fn field_assign_and_compound_freeze_target_index_before_rhs() {
        let src = r#"
struct Cell {
    n: i64
}

fn update(mut i: i64) -> i64 {
    i = 1
    return 42
}

test "field assign freezes index before rhs mutation" {
    let mut i = 0
    let mut xs = [Cell(n: 1), Cell(n: 2)]
    xs[i].n = update(mut i)
    assert i == 1
    assert xs[0].n == 42
    assert xs[1].n == 2

    let mut j = 0
    let mut ys = [Cell(n: 1), Cell(n: 2)]
    ys[j].n += update(mut j)
    assert j == 1
    assert ys[0].n == 43
    assert ys[1].n == 2
}
"#;
        let bm = compile_src(src);
        match exec_test(&bm, &bm.tests[0], 5000) {
            TestOutcome::Pass => (),
            TestOutcome::Fail(message) => panic!("{message}"),
            TestOutcome::Timeout(ms) => panic!("test timed out after {ms} ms"),
        }
    }

    #[test]
    fn index_assign_and_expressions_preserve_strict_left_to_right_order() {
        let src = r#"
fn bump(mut i: i64) -> i64 {
    let old = i
    i = 1
    return old
}

fn select(mut a: [[i64]], b: [[i64]]) -> i64 {
    a = b
    return 0
}

fn source(mut a: [[i64]], x: [i64]) -> [i64] {
    a = [[30]]
    return x
}

test "strict left to right index assign and mutating expressions" {
    let mut i0 = 0
    let mut xs0 = [[1, 2], [3, 4]]
    xs0[i0][bump(mut i0)] = 42
    assert xs0[0][0] == 42

    let mut i1 = 0
    let mut xs1 = [[1, 2], [3, 4]]
    xs1[i1 + 0][bump(mut i1)] = 42
    assert xs1[0][0] == 42

    let mut i2 = 0
    let mut xs2 = [[1, 2], [3, 4]]
    xs2[bump(mut i2)][i2] = 42
    assert xs2[0][1] == 42

    let mut i3 = 0
    let mut xs3 = [[1, 2], [3, 4]]
    xs3[bump(mut i3)][bump(mut i3)] = 42
    assert xs3[0][1] == 42

    let mut x = [10]
    let mut a = [[20]]
    let b = [[40]]
    a[select(mut a, b)] = source(mut a, x)
    assert b[0][0] == 40
    assert a[0][0] == 30

    let mut k = 0
    let r = k * 10 + bump(mut k)
    assert r == 0
    let mut m = 0
    let r2 = bump(mut m) * 10 + m
    assert r2 == 1

    let mut r_i = 0
    let mut r_n = 0
    for j in r_i..(bump(mut r_i) + 2) {
        r_n += 1
    }
    assert r_n == 2

    let mut q_i = 0
    let q_ex = exists j in q_i..(bump(mut q_i) + 2) { j == 0 }
    assert q_ex

    let mut qa_i = 0
    let q_all = forall j in qa_i..(bump(mut qa_i) + 2) { j >= 0 }
    assert q_all
}
"#;
        let bm = compile_src(src);
        match exec_test(&bm, &bm.tests[0], 5000) {
            TestOutcome::Pass => (),
            TestOutcome::Fail(message) => panic!("{message}"),
            TestOutcome::Timeout(ms) => panic!("test timed out after {ms} ms"),
        }
    }

    #[test]
    fn literal_and_call_indices_freeze_collection_bases_consistently() {
        let src = r#"
struct C { n: i64 }

fn zero() -> i64 { return 0 }
fn swap_i(mut xs: [i64]) -> i64 { xs = [7]; return 4 }
fn swap_c(mut xs: [C]) -> i64 { xs = [C(n: 7)]; return 4 }
fn swap_nested(mut xs: [[C]]) -> i64 { xs[0] = [C(n: 7)]; return 4 }
fn put(mut n: i64, x: i64) { n = x }

test "literal index matches zero() call across mut args and field assignments" {
    let mut a1 = [1]
    let p1 = a1
    put(mut a1[0], swap_i(mut a1))
    assert p1[0] == 4
    assert a1[0] == 7

    let mut a2 = [1]
    let p2 = a2
    put(mut a2[zero()], swap_i(mut a2))
    assert p2[0] == 4
    assert a2[0] == 7

    let mut c1 = [C(n: 1)]
    let pc1 = c1
    c1[0].n = swap_c(mut c1)
    assert pc1[0].n == 4
    assert c1[0].n == 7

    let mut c2 = [C(n: 1)]
    let pc2 = c2
    c2[zero()].n = swap_c(mut c2)
    assert pc2[0].n == 4
    assert c2[0].n == 7

    let mut k1 = [C(n: 1)]
    let pk1 = k1
    k1[0].n += swap_c(mut k1)
    assert pk1[0].n == 5
    assert k1[0].n == 7

    let mut k2 = [C(n: 1)]
    let pk2 = k2
    k2[zero()].n += swap_c(mut k2)
    assert pk2[0].n == 5
    assert k2[0].n == 7

    let mut n1 = [[C(n: 1)]]
    let pn1 = n1[0]
    n1[0][0].n += swap_nested(mut n1)
    assert pn1[0].n == 5
    assert n1[0][0].n == 7

    let mut n2 = [[C(n: 1)]]
    let pn2 = n2[0]
    n2[0][zero()].n += swap_nested(mut n2)
    assert pn2[0].n == 5
    assert n2[0][0].n == 7
}
"#;
        let bm = compile_src(src);
        match exec_test(&bm, &bm.tests[0], 5000) {
            TestOutcome::Pass => (),
            TestOutcome::Fail(message) => panic!("{message}"),
            TestOutcome::Timeout(ms) => panic!("test timed out after {ms} ms"),
        }
    }
}
