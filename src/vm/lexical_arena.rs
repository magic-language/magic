use std::collections::HashSet;
use std::mem::size_of;
use std::sync::{Arc, Mutex};

use crate::ast::{SimdKind, Type};
use crate::mir::MirProgram;

use super::{Arena, RuntimeCtx, RuntimeTrap, Val};

const WORD: usize = size_of::<usize>();
const LEXICAL_ARENA_CAP: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArenaHandle {
    offset: usize,
    layout_id: u32,
}

impl ArenaHandle {
    pub(super) fn layout_id(self) -> usize {
        self.layout_id as usize
    }
}

#[derive(Debug, Clone)]
pub struct ArenaList {
    handle: ArenaHandle,
    layout: Arc<Layout>,
}

#[derive(Debug)]
enum Shape {
    Scalar(Type),
    Struct(Vec<Layout>),
    Array(Box<Layout>, usize),
    Enum(usize, Vec<Vec<Layout>>),
    Option(Box<Layout>),
    Result(Box<Layout>, Box<Layout>),
}

#[derive(Debug)]
pub struct Layout {
    shape: Shape,
    size: usize,
}

impl Layout {
    pub(super) fn new(ty: &Type, mir: &MirProgram) -> Self {
        Self::build(ty, mir, &mut HashSet::new())
    }

    fn build<'a>(ty: &'a Type, mir: &'a MirProgram, visiting: &mut HashSet<&'a str>) -> Self {
        fn fields(types: &[Layout]) -> usize {
            types.iter().fold(0usize, |size, field| size.saturating_add(field.size))
        }

        let (shape, size) = match ty {
            Type::Struct(name) => {
                if !visiting.insert(name) {
                    return Self { shape: Shape::Scalar(ty.clone()), size: usize::MAX };
                }
                let types: Vec<_> = mir.structs.iter().find(|s| &s.name == name).unwrap().fields
                    .iter().map(|(_, ty)| Self::build(ty, mir, visiting)).collect();
                visiting.remove(name.as_str());
                let size = fields(&types);
                (Shape::Struct(types), size)
            }
            Type::Tuple(elements) => {
                let types: Vec<_> = elements.iter().map(|ty| Self::build(ty, mir, visiting)).collect();
                let size = fields(&types);
                (Shape::Struct(types), size)
            }
            Type::Array(ty, n) => {
                let element = Box::new(Self::build(ty, mir, visiting));
                let size = element.size.saturating_mul(*n);
                (Shape::Array(element, *n), size)
            }
            Type::Enum(name) => {
                if !visiting.insert(name) {
                    return Self { shape: Shape::Scalar(ty.clone()), size: usize::MAX };
                }
                let (id, definition) = mir.enums.iter().enumerate().find(|(_, e)| &e.name == name).unwrap();
                let variants: Vec<Vec<_>> = definition.variants.iter().map(|(_, types)| {
                    types.iter().map(|ty| Self::build(ty, mir, visiting)).collect()
                }).collect();
                visiting.remove(name.as_str());
                let size = WORD.saturating_add(variants.iter().map(|types| fields(types)).max().unwrap_or(0));
                (Shape::Enum(id, variants), size)
            }
            Type::Option(ty) => {
                let inner = Box::new(Self::build(ty, mir, visiting));
                let size = 1usize.saturating_add(inner.size);
                (Shape::Option(inner), size)
            }
            Type::Result(ok, err) => {
                let ok = Box::new(Self::build(ok, mir, visiting));
                let err = Box::new(Self::build(err, mir, visiting));
                let size = 1usize.saturating_add(ok.size.max(err.size));
                (Shape::Result(ok, err), size)
            }
            _ => (Shape::Scalar(ty.clone()), ty.elem_byte_size()),
        };
        Self { shape, size }
    }

    fn write_fields(layouts: &[Self], values: &[Val], mut bytes: &mut [u8]) {
        for (layout, value) in layouts.iter().zip(values) {
            let (field, rest) = bytes.split_at_mut(layout.size);
            layout.write(value, field);
            bytes = rest;
        }
    }

    fn read_fields(layouts: &[Self], slab: &[u8], mut offset: usize, arena: &mut Arena) -> Result<Vec<Val>, RuntimeTrap> {
        let mut fields = Vec::with_capacity(layouts.len());
        for layout in layouts {
            fields.push(layout.read(slab, offset, arena)?);
            offset += layout.size;
        }
        Ok(fields)
    }

    fn write(&self, value: &Val, bytes: &mut [u8]) {
        macro_rules! lanes {
            ($lanes:expr) => {
                for (lane, chunk) in $lanes.iter().zip(bytes.chunks_exact_mut(self.size / $lanes.len())) {
                    chunk.copy_from_slice(&lane.to_le_bytes());
                }
            };
        }
        match (&self.shape, value) {
            (Shape::Struct(types), Val::Struct(fields)) => Self::write_fields(types, &fields.values, bytes),
            (Shape::Array(ty, _), Val::Array(values)) => {
                for (index, value) in values.iter().enumerate() {
                    let start = index * ty.size;
                    ty.write(value, &mut bytes[start..start + ty.size]);
                }
            }
            (Shape::Enum(_, variants), Val::Enum(_, tag, fields)) => {
                bytes[..WORD].copy_from_slice(&tag.to_le_bytes());
                Self::write_fields(&variants[*tag], &fields.values, &mut bytes[WORD..]);
            }
            (Shape::Option(ty), Val::Some(value)) | (Shape::Result(ty, _), Val::Ok(value)) => {
                bytes[0] = 1;
                ty.write(value, &mut bytes[1..1 + ty.size]);
            }
            (Shape::Option(_), Val::None) => bytes[0] = 0,
            (Shape::Result(_, ty), Val::Err(value)) => {
                bytes[0] = 0;
                ty.write(value, &mut bytes[1..1 + ty.size]);
            }
            (Shape::Scalar(_), value) => match value {
                Val::I8(n) => bytes.copy_from_slice(&n.to_le_bytes()),
                Val::I16(n) => bytes.copy_from_slice(&n.to_le_bytes()),
                Val::I32(n) => bytes.copy_from_slice(&n.to_le_bytes()),
                Val::Int(n) => bytes.copy_from_slice(&n.to_le_bytes()),
                Val::U8(n) => bytes[0] = *n,
                Val::U16(n) => bytes.copy_from_slice(&n.to_le_bytes()),
                Val::U32(n) => bytes.copy_from_slice(&n.to_le_bytes()),
                Val::U64(n) => bytes.copy_from_slice(&n.to_le_bytes()),
                Val::F32(n) => bytes.copy_from_slice(&n.to_le_bytes()),
                Val::F64(n) => bytes.copy_from_slice(&n.to_le_bytes()),
                Val::Bool(n) => bytes[0] = u8::from(*n),
                Val::SimdU8x16(n) => bytes.copy_from_slice(n),
                Val::SimdU8x32(n) => bytes.copy_from_slice(n),
                Val::SimdI64x4(n) => { lanes!(n); }
                Val::SimdF32x4(n) => { lanes!(n); }
                Val::SimdF32x8(n) => { lanes!(n); }
                Val::SimdF64x2(n) => { lanes!(n); }
                Val::Mask(_, bits) => bytes.copy_from_slice(&bits.to_le_bytes()[..self.size]),
                Val::ArenaRef(handle) => {
                    let packed = (handle.offset as u64) | ((handle.layout_id as u64) << 32);
                    bytes.copy_from_slice(&packed.to_le_bytes());
                }
                _ => unreachable!(),
            },
            _ => unreachable!(),
        }
    }

    fn scalar(&self, bytes: &[u8]) -> Val {
        macro_rules! read {
            ($ty:ty) => { <$ty>::from_le_bytes(bytes.try_into().unwrap()) };
        }
        macro_rules! lanes {
            ($ty:ty, $n:expr) => {{
                let mut result = [<$ty>::default(); $n];
                for (lane, chunk) in result.iter_mut().zip(bytes.chunks_exact(size_of::<$ty>())) {
                    *lane = <$ty>::from_le_bytes(chunk.try_into().unwrap());
                }
                result
            }};
        }
        let Shape::Scalar(ty) = &self.shape else { unreachable!() };
        match ty {
            Type::I8 => Val::I8(read!(i8)),
            Type::I16 => Val::I16(read!(i16)),
            Type::I32 => Val::I32(read!(i32)),
            Type::I64 => Val::Int(read!(i64)),
            Type::U8 => Val::U8(bytes[0]),
            Type::U16 => Val::U16(read!(u16)),
            Type::U32 => Val::U32(read!(u32)),
            Type::U64 => Val::U64(read!(u64)),
            Type::F32 => Val::F32(read!(f32)),
            Type::F64 => Val::F64(read!(f64)),
            Type::Bool => Val::Bool(bytes[0] != 0),
            Type::Simd(SimdKind::U8x16) => Val::SimdU8x16(bytes.try_into().unwrap()),
            Type::Simd(SimdKind::U8x32) => Val::SimdU8x32(bytes.try_into().unwrap()),
            Type::Simd(SimdKind::I64x4) => Val::SimdI64x4(lanes!(i64, 4)),
            Type::Simd(SimdKind::F32x4) => Val::SimdF32x4(lanes!(f32, 4)),
            Type::Simd(SimdKind::F32x8) => Val::SimdF32x8(lanes!(f32, 8)),
            Type::Simd(SimdKind::F64x2) => Val::SimdF64x2(lanes!(f64, 2)),
            Type::Mask(width) => {
                let mut bits = [0; 4];
                bits[..self.size].copy_from_slice(bytes);
                Val::Mask(*width, u32::from_le_bytes(bits))
            }
            Type::ArenaRef(_) => {
                let packed = read!(u64);
                Val::ArenaRef(ArenaHandle {
                    offset: (packed & 0xffff_ffff) as usize,
                    layout_id: (packed >> 32) as u32,
                })
            }
            _ => unreachable!(),
        }
    }

    fn read(&self, slab: &[u8], offset: usize, arena: &mut Arena) -> Result<Val, RuntimeTrap> {
        Ok(match &self.shape {
            Shape::Scalar(_) => self.scalar(&slab[offset..offset + self.size]),
            Shape::Struct(types) => {
                let values = Self::read_fields(types, slab, offset, arena)?;
                Val::Struct(arena.fields(values)?)
            }
            Shape::Array(ty, n) => {
                arena.charge_heap(n.saturating_mul(16))?;
                let mut values = Vec::with_capacity(*n);
                for i in 0..*n {
                    values.push(ty.read(slab, offset + i * ty.size, arena)?);
                }
                Val::Array(Arc::new(values))
            }
            Shape::Enum(id, variants) => {
                let tag = usize::from_le_bytes(slab[offset..offset + WORD].try_into().unwrap());
                let values = Self::read_fields(&variants[tag], slab, offset + WORD, arena)?;
                Val::Enum(*id, tag, arena.fields(values)?)
            }
            Shape::Option(ty) if slab[offset] != 0 => Val::Some(Box::new(ty.read(slab, offset + 1, arena)?)),
            Shape::Option(_) => Val::None,
            Shape::Result(ok, _) if slab[offset] != 0 => Val::Ok(Box::new(ok.read(slab, offset + 1, arena)?)),
            Shape::Result(_, err) => Val::Err(Box::new(err.read(slab, offset + 1, arena)?)),
        })
    }

    pub(super) fn into_field(self, index: usize) -> (usize, Layout) {
        let Shape::Struct(mut fields) = self.shape else { unreachable!() };
        let offset = fields[..index].iter().fold(0usize, |offset, field| offset.saturating_add(field.size));
        (offset, fields.swap_remove(index))
    }
}

#[derive(Default)]
pub(super) struct Slab {
    bytes: Vec<u8>,
    end: usize,
}

pub(super) fn capacity_error() -> RuntimeTrap {
    RuntimeTrap::error("arena list capacity exceeded")
}

fn out_of_memory() -> RuntimeTrap {
    RuntimeTrap::ArenaOom("arena out of memory".into())
}

impl Slab {
    pub(super) fn mark(&self) -> usize {
        self.end
    }

    pub(super) fn rewind(&mut self, mark: usize) {
        self.end = mark;
    }

    fn word(&self, at: usize) -> usize {
        usize::from_le_bytes(self.bytes[at..at + WORD].try_into().unwrap())
    }

    fn set_word(&mut self, at: usize, value: usize) {
        self.bytes[at..at + WORD].copy_from_slice(&value.to_le_bytes());
    }
}

impl ArenaList {
    fn slot(&self, index: usize) -> usize {
        self.handle.offset + 2 * WORD + index * self.layout.size
    }

    pub(super) fn raw_offset(&self) -> usize {
        self.handle.offset
    }

    pub(super) fn scalar_type(&self) -> Option<&Type> {
        match &self.layout.shape {
            Shape::Scalar(ty) => Some(ty),
            _ => None,
        }
    }

    pub(super) fn len(&self, arena: &Arena) -> usize {
        arena.slab.word(self.handle.offset)
    }

    fn capacity(&self, arena: &Arena) -> usize {
        arena.slab.word(self.handle.offset + WORD)
    }

    pub(super) fn byte_span<'a>(&self, arena: &'a Arena, range: std::ops::Range<usize>) -> Option<&'a [u8]> {
        if range.end > self.len(arena) {
            return None;
        }
        arena.slab.bytes.get(self.slot(range.start)..self.slot(range.end))
    }

    pub(super) fn scalar(&self, arena: &Arena, index: usize) -> Val {
        let offset = self.slot(index);
        self.layout.scalar(&arena.slab.bytes[offset..offset + self.layout.size])
    }

    pub(super) fn write(&self, arena: &mut Arena, index: usize, value: &Val) {
        let offset = self.slot(index);
        self.layout.write(value, &mut arena.slab.bytes[offset..offset + self.layout.size]);
    }
}

impl Arena {
    pub(super) fn slab_word(&self, at: usize) -> usize {
        self.slab.word(at)
    }

    pub(super) fn set_slab_word(&mut self, at: usize, value: usize) {
        self.slab.set_word(at, value);
    }

    pub(super) fn slab_bytes(&self) -> &[u8] {
        &self.slab.bytes
    }

    pub(super) fn slab_bytes_mut(&mut self) -> &mut [u8] {
        &mut self.slab.bytes
    }

    fn reserve_lexical(&mut self, size: usize) -> Result<ArenaHandle, RuntimeTrap> {
        let start = self.slab.end;
        let end = start.checked_add(size).ok_or_else(out_of_memory)?;
        if end > LEXICAL_ARENA_CAP {
            return Err(out_of_memory());
        }
        let pos = self.pos;
        let peak = self.peak_pos;
        self.charge(size, 1).map_err(|_| out_of_memory())?;
        if size != 0 {
            self.heap_allocs -= 1;
        }
        if end > self.slab.bytes.len() {
            if self.slab.bytes.try_reserve(end - self.slab.bytes.len()).is_err() {
                self.pos = pos;
                self.peak_pos = peak;
                return Err(out_of_memory());
            }
            self.slab.bytes.resize(end, 0);
        }
        self.slab.end = end;
        Ok(ArenaHandle { offset: start, layout_id: 0 })
    }

    pub(super) fn object(&mut self, layout_id: u32, layout: &Layout, values: &[Val]) -> Result<Val, RuntimeTrap> {
        let Shape::Struct(fields) = &layout.shape else { unreachable!() };
        let mut handle = self.reserve_lexical(layout.size)?;
        handle.layout_id = layout_id;
        Layout::write_fields(fields, values, &mut self.slab.bytes[handle.offset..handle.offset + layout.size]);
        Ok(Val::ArenaRef(handle))
    }

    pub(super) fn read_object(&mut self, handle: ArenaHandle, layout: &Layout) -> Result<Val, RuntimeTrap> {
        self.read_lexical(layout, handle.offset)
    }

    fn read_lexical(&mut self, layout: &Layout, offset: usize) -> Result<Val, RuntimeTrap> {
        if matches!(layout.shape, Shape::Scalar(_)) {
            return Ok(layout.scalar(&self.slab.bytes[offset..offset + layout.size]));
        }
        let slab = std::mem::take(&mut self.slab);
        let result = layout.read(&slab.bytes, offset, self);
        self.slab = slab;
        result
    }

    pub(super) fn new_list(&mut self, cap: i64, layout: &Arc<Layout>) -> Result<Val, RuntimeTrap> {
        if cap < 0 {
            return Err(capacity_error());
        }
        let cap = usize::try_from(cap).map_err(|_| out_of_memory())?;
        if layout.size == usize::MAX {
            return Err(out_of_memory());
        }
        let size = cap.checked_mul(layout.size).and_then(|bytes| bytes.checked_add(2 * WORD)).ok_or_else(out_of_memory)?;
        let handle = self.reserve_lexical(size)?;
        self.slab.set_word(handle.offset, 0);
        self.slab.set_word(handle.offset + WORD, cap);
        Ok(Val::ArenaList(ArenaList { handle, layout: Arc::clone(layout) }))
    }

    pub(super) fn list_push(&mut self, list: &ArenaList, value: &Val) -> Result<(), RuntimeTrap> {
        let len = list.len(self);
        if len == list.capacity(self) {
            return Err(capacity_error());
        }
        list.write(self, len, value);
        self.slab.set_word(list.handle.offset, len + 1);
        Ok(())
    }

    pub(super) fn list_pop(&mut self, list: &ArenaList) -> Result<Option<Val>, RuntimeTrap> {
        let Some(index) = list.len(self).checked_sub(1) else {
            return Ok(None);
        };
        let value = self.read_lexical(&list.layout, list.slot(index))?;
        self.slab.set_word(list.handle.offset, index);
        Ok(Some(value))
    }

    pub(super) fn list_get(&mut self, list: &ArenaList, index: i64) -> Result<Val, RuntimeTrap> {
        let index = Self::list_index(list, self, index)?;
        self.read_lexical(&list.layout, list.slot(index))
    }

    pub(super) fn list_index(list: &ArenaList, arena: &Arena, index: i64) -> Result<usize, RuntimeTrap> {
        let len = list.len(arena);
        usize::try_from(index).ok().filter(|&index| index < len).ok_or_else(|| RuntimeTrap::invalid_access(index, len))
    }

    pub(super) fn read_field(&mut self, handle: ArenaHandle, offset: usize, layout: &Layout) -> Result<Val, RuntimeTrap> {
        self.read_lexical(layout, handle.offset + offset)
    }
}

impl RuntimeCtx {
    pub(super) fn extend_arena_list(&mut self, list: &ArenaList, source: Val) -> Result<(), RuntimeTrap> {
        let len = list.len(&self.arena);
        let available = list.capacity(&self.arena) - len;
        let n = match source {
            Val::ArenaList(source) => {
                let count = source.len(&self.arena);
                if count > available {
                    return Err(capacity_error());
                }
                self.charge_fuel(count as u64)?;
                self.arena.slab.bytes.copy_within(source.slot(0)..source.slot(count), list.slot(len));
                count
            }
            Val::List(items) => {
                let items = items.lock().unwrap();
                if items.len() > available {
                    return Err(capacity_error());
                }
                self.charge_fuel(items.len() as u64)?;
                for (index, value) in items.iter().enumerate() {
                    list.write(&mut self.arena, len + index, value);
                }
                items.len()
            }
            Val::BoolList(items) => {
                let items = items.lock().unwrap();
                if items.len() > available {
                    return Err(capacity_error());
                }
                self.charge_fuel(items.len() as u64)?;
                for (index, &value) in items.iter().enumerate() {
                    list.write(&mut self.arena, len + index, &Val::Bool(value));
                }
                items.len()
            }
            _ => return Err(RuntimeTrap::error("expected list")),
        };
        self.arena.slab.set_word(list.handle.offset, len + n);
        Ok(())
    }

    pub(super) fn list_snapshot(&mut self, value: Val) -> Result<Vec<Val>, RuntimeTrap> {
        match value {
            Val::List(items) => Ok(items.lock().unwrap().clone()),
            Val::BoolList(items) => Ok(items.lock().unwrap().iter().copied().map(Val::Bool).collect()),
            Val::ArenaList(list) => {
                (0..list.len(&self.arena)).map(|index| self.arena.read_lexical(&list.layout, list.slot(index))).collect()
            }
            _ => Err(RuntimeTrap::error("expected list")),
        }
    }

    pub(super) fn list_slice(&mut self, value: Val, start: i64, end: i64) -> Result<Val, RuntimeTrap> {
        fn range(start: i64, end: i64, len: usize) -> Result<std::ops::Range<usize>, RuntimeTrap> {
            let start = usize::try_from(start).ok().filter(|&i| i <= len)
                .ok_or_else(|| RuntimeTrap::invalid_access(start, len))?;
            let end = usize::try_from(end).ok().filter(|&i| i >= start && i <= len)
                .ok_or_else(|| RuntimeTrap::invalid_access(end, len))?;
            Ok(start..end)
        }

        if let Val::BoolList(items) = value {
            let sliced = {
                let items = items.lock().unwrap();
                items[range(start, end, items.len())?].to_vec()
            };
            self.charge_heap(sliced.len())?;
            self.charge_fuel(sliced.len() as u64)?;
            return Ok(Val::BoolList(Arc::new(Mutex::new(sliced))));
        }

        let values: Vec<Val> = match value {
            Val::List(items) => {
                let items = items.lock().unwrap();
                items[range(start, end, items.len())?].to_vec()
            }
            Val::ArenaList(list) => {
                range(start, end, list.len(&self.arena))?
                    .map(|index| self.arena.read_lexical(&list.layout, list.slot(index)))
                    .collect::<Result<_, _>>()?
            }
            _ => return Err(RuntimeTrap::error("expected list")),
        };
        self.charge_heap(values.len().saturating_mul(8))?;
        self.charge_fuel(values.len() as u64)?;
        Ok(Val::List(Arc::new(Mutex::new(values))))
    }
}
