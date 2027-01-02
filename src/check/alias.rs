use super::*;
use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
struct FastHasher(u64);

impl FastHasher {
    #[inline]
    fn mix(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x517cc1b727220a95);
    }
}

impl Hasher for FastHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, mut bytes: &[u8]) {
        while bytes.len() >= 8 {
            let word = u64::from_ne_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ]);
            self.mix(word);
            bytes = &bytes[8..];
        }
        if bytes.len() >= 4 {
            let word = u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as u64;
            self.mix(word);
            bytes = &bytes[4..];
        }
        if bytes.len() >= 2 {
            let word = u16::from_ne_bytes([bytes[0], bytes[1]]) as u64;
            self.mix(word);
            bytes = &bytes[2..];
        }
        if let Some(&b) = bytes.first() {
            self.mix(b as u64);
        }
    }

    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.mix(i as u64);
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.mix(i);
    }

    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.mix(i as u64);
    }

    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.mix(i as u64);
    }
}

type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FastHasher>>;
type FastSet<T> = HashSet<T, BuildHasherDefault<FastHasher>>;

const MAX_VAL_DEPTH: usize = 6;
const MAX_FRESH_CHAIN: usize = 12;
const SMALL_LOC_LIMIT: usize = 8;
#[cfg(not(target_arch = "wasm32"))]
const PARALLEL_MIN_TASKS: usize = 512;
#[cfg(not(target_arch = "wasm32"))]
const PARALLEL_CHUNK: usize = 64;
#[cfg(not(target_arch = "wasm32"))]
const MAX_PARALLEL_WORKERS: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum PathSeg {
    Field(String),
    Elem,
    Variant(String, usize),
    Any,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct ParamPath(Option<Arc<[PathSeg]>>);

impl ParamPath {
    fn as_slice(&self) -> &[PathSeg] {
        self.0.as_deref().unwrap_or(&[])
    }

    fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    fn from_vec(v: Vec<PathSeg>) -> Self {
        if v.is_empty() {
            Self(None)
        } else {
            Self(Some(Arc::from(v)))
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum FreshChain {
    Inline([usize; 3], u8),
    Many(Arc<[usize]>),
}

impl FreshChain {
    fn one(a: usize) -> Self {
        Self::Inline([a, 0, 0], 1)
    }

    fn two(a: usize, b: usize) -> Self {
        Self::Inline([a, b, 0], 2)
    }

    fn from_slice(s: &[usize]) -> Self {
        match s.len() {
            0 => Self::Inline([0, 0, 0], 0),
            1 => Self::Inline([s[0], 0, 0], 1),
            2 => Self::Inline([s[0], s[1], 0], 2),
            3 => Self::Inline([s[0], s[1], s[2]], 3),
            _ => Self::Many(Arc::from(s)),
        }
    }

    fn as_slice(&self) -> &[usize] {
        match self {
            Self::Inline(arr, len) => &arr[..(*len as usize)],
            Self::Many(arc) => arc,
        }
    }

    fn extend(&self, call_id: Option<usize>) -> Self {
        let Some(call_id) = call_id else {
            return self.clone();
        };
        let chain = self.as_slice();
        if chain.contains(&call_id) {
            return self.clone();
        }
        let max_prev_tail = MAX_FRESH_CHAIN - 4;
        if chain.len() >= 4 && chain[2] == 0 {
            let mut buf = [0usize; MAX_FRESH_CHAIN];
            buf[0] = chain[0];
            buf[1] = chain[1];
            buf[2] = 0;
            let tail_start = if chain.len() > 3 + max_prev_tail {
                chain.len() - max_prev_tail
            } else {
                3
            };
            let tail = &chain[tail_start..];
            let mut n = 3;
            buf[n..n + tail.len()].copy_from_slice(tail);
            n += tail.len();
            buf[n] = call_id;
            n += 1;
            return Self::from_slice(&buf[..n]);
        }
        if chain.len() >= MAX_FRESH_CHAIN {
            let tail_start = chain.len() - max_prev_tail;
            let tail = &chain[tail_start..];
            let mut buf = [0usize; MAX_FRESH_CHAIN];
            buf[0] = chain[0];
            buf[1] = chain[1];
            buf[2] = 0;
            let mut n = 3;
            buf[n..n + tail.len()].copy_from_slice(tail);
            n += tail.len();
            buf[n] = call_id;
            n += 1;
            return Self::from_slice(&buf[..n]);
        }
        let mut buf = [0usize; MAX_FRESH_CHAIN];
        let n = chain.len();
        buf[..n].copy_from_slice(chain);
        buf[n] = call_id;
        Self::from_slice(&buf[..n + 1])
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Loc {
    Param(usize, ParamPath),
    Fresh(FreshChain),
    Lock(usize),
    SharedParam,
    StringView,
    View(Arc<Loc>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum AliasKey {
    Loc(Loc),
    Var(usize),
}

fn append_param_seg(loc: &Loc, seg: PathSeg) -> Loc {
    match loc {
        Loc::Param(i, path) => {
            let slice = path.as_slice();
            if slice.last() == Some(&PathSeg::Any) {
                return loc.clone();
            }
            let mut next = Vec::with_capacity(slice.len() + 1);
            next.extend_from_slice(slice);
            if slice.len() >= MAX_VAL_DEPTH {
                next.push(PathSeg::Any);
            } else {
                next.push(seg);
            }
            Loc::Param(*i, ParamPath::from_vec(next))
        }
        _ => loc.clone(),
    }
}

fn paths_overlap(a: &[PathSeg], b: &[PathSeg]) -> bool {
    for (sa, sb) in a.iter().zip(b.iter()) {
        if *sa == PathSeg::Any || *sb == PathSeg::Any {
            return true;
        }
        if sa != sb {
            return false;
        }
    }
    true
}

fn keys_overlap(a: &HashSet<AliasKey>, b: &HashSet<AliasKey>) -> bool {
    if !a.is_disjoint(b) {
        return true;
    }
    for ka in a {
        if let AliasKey::Loc(Loc::Param(ia, _)) = ka {
            for kb in b {
                if let AliasKey::Loc(Loc::Param(ib, _)) = kb {
                    if ia == ib {
                        return true;
                    }
                }
            }
        }
    }
    false
}

#[derive(Clone, Debug, Default)]
enum LocSet {
    #[default]
    Empty,
    One(Loc),
    Small(Vec<Loc>),
    Large(HashSet<Loc>),
}

enum LocSetIter<'a> {
    Empty,
    One(Option<&'a Loc>),
    Small(std::slice::Iter<'a, Loc>),
    Large(std::collections::hash_set::Iter<'a, Loc>),
}

impl<'a> Iterator for LocSetIter<'a> {
    type Item = &'a Loc;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Empty => None,
            Self::One(opt) => opt.take(),
            Self::Small(it) => it.next(),
            Self::Large(it) => it.next(),
        }
    }
}

impl LocSet {
    fn single(loc: Loc) -> Self {
        Self::One(loc)
    }

    fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }

    fn contains(&self, loc: &Loc) -> bool {
        match self {
            Self::Empty => false,
            Self::One(a) => a == loc,
            Self::Small(v) => v.contains(loc),
            Self::Large(s) => s.contains(loc),
        }
    }

    fn insert(&mut self, loc: Loc) -> bool {
        match self {
            Self::Empty => {
                *self = Self::One(loc);
                true
            }
            Self::One(existing) => {
                if *existing == loc {
                    return false;
                }
                let Self::One(prev) = std::mem::take(self) else {
                    unreachable!()
                };
                *self = Self::Small(vec![prev, loc]);
                true
            }
            Self::Small(v) => {
                if v.contains(&loc) {
                    return false;
                }
                if v.len() >= SMALL_LOC_LIMIT {
                    let mut set: HashSet<Loc> = v.drain(..).collect();
                    set.insert(loc);
                    *self = Self::Large(set);
                } else {
                    v.push(loc);
                }
                true
            }
            Self::Large(s) => s.insert(loc),
        }
    }

    fn iter(&self) -> LocSetIter<'_> {
        match self {
            Self::Empty => LocSetIter::Empty,
            Self::One(loc) => LocSetIter::One(Some(loc)),
            Self::Small(v) => LocSetIter::Small(v.iter()),
            Self::Large(s) => LocSetIter::Large(s.iter()),
        }
    }

    fn join_from(&mut self, other: &LocSet) -> bool {
        let mut changed = false;
        for loc in other.iter() {
            if !self.contains(loc) {
                self.insert(loc.clone());
                changed = true;
            }
        }
        changed
    }

    fn extend_owned(&mut self, iter: impl IntoIterator<Item = Loc>) {
        for loc in iter {
            self.insert(loc);
        }
    }
}

#[derive(Clone, Debug, Default)]
struct AbsVal {
    locs: LocSet,
    fields: Option<Box<HashMap<String, AbsVal>>>,
}

impl AbsVal {
    const fn empty() -> Self {
        Self {
            locs: LocSet::Empty,
            fields: None,
        }
    }

    fn single(loc: Loc) -> Self {
        Self {
            locs: LocSet::single(loc),
            fields: None,
        }
    }

    fn fields_mut(&mut self) -> &mut HashMap<String, AbsVal> {
        self.fields.get_or_insert_with(|| Box::new(HashMap::new()))
    }

    fn is_empty(&self) -> bool {
        self.locs.is_empty()
            && self
                .fields
                .as_ref()
                .is_none_or(|f| f.values().all(AbsVal::is_empty))
    }

    fn insert_flattened_any(&self, out: &mut LocSet) -> bool {
        let mut changed = false;
        for loc in self.locs.iter() {
            let collapsed = append_param_seg(loc, PathSeg::Any);
            if out.insert(collapsed) {
                changed = true;
            }
        }
        if let Some(fields) = self.fields.as_ref() {
            for v in fields.values() {
                changed |= v.insert_flattened_any(out);
            }
        }
        changed
    }

    fn cap_depth(&mut self, remaining: usize) {
        if remaining == 0 {
            if let Some(fields) = self.fields.take() {
                for v in fields.values() {
                    v.insert_flattened_any(&mut self.locs);
                }
            }
            return;
        }
        if let Some(fields) = self.fields.as_mut() {
            for v in fields.values_mut() {
                v.cap_depth(remaining - 1);
            }
        }
    }

    fn join(&mut self, other: &AbsVal) -> bool {
        self.join_depth(other, MAX_VAL_DEPTH)
    }

    fn join_depth(&mut self, other: &AbsVal, remaining: usize) -> bool {
        let mut changed = false;
        if remaining == 0 {
            changed |= other.insert_flattened_any(&mut self.locs);
            if let Some(fields) = self.fields.take() {
                if !fields.is_empty() {
                    changed = true;
                    for v in fields.values() {
                        v.insert_flattened_any(&mut self.locs);
                    }
                }
            }
            return changed;
        }
        changed |= self.locs.join_from(&other.locs);
        if let Some(other_fields) = other.fields.as_deref() {
            for (k, v) in other_fields {
                if v.is_empty() {
                    continue;
                }
                let entry = self.fields_mut().entry(k.clone()).or_default();
                if entry.join_depth(v, remaining - 1) {
                    changed = true;
                }
            }
        }
        changed
    }

    fn join_depth_preserve_leaf_locs(&mut self, other: &AbsVal, remaining: usize) -> bool {
        let mut changed = self.locs.join_from(&other.locs);
        if remaining == 0 {
            if let Some(other_fields) = other.fields.as_ref() {
                for v in other_fields.values() {
                    changed |= v.insert_flattened_any(&mut self.locs);
                }
            }
            if let Some(fields) = self.fields.take() {
                if !fields.is_empty() {
                    changed = true;
                    for v in fields.values() {
                        v.insert_flattened_any(&mut self.locs);
                    }
                }
            }
            return changed;
        }
        if let Some(other_fields) = other.fields.as_deref() {
            for (k, v) in other_fields {
                if v.is_empty() {
                    continue;
                }
                let entry = self.fields_mut().entry(k.clone()).or_default();
                if entry.join_depth_preserve_leaf_locs(v, remaining - 1) {
                    changed = true;
                }
            }
        }
        changed
    }

    fn collect_locs(&self, out: &mut HashSet<Loc>) {
        for loc in self.locs.iter() {
            if !out.contains(loc) {
                out.insert(loc.clone());
            }
        }
        if let Some(fields) = self.fields.as_ref() {
            for v in fields.values() {
                v.collect_locs(out);
            }
        }
    }

    fn collect_new_locs(&self, out: &mut HashSet<Loc>, queue: &mut Vec<Loc>) {
        for loc in self.locs.iter() {
            if !out.contains(loc) {
                out.insert(loc.clone());
                queue.push(loc.clone());
            }
        }
        if let Some(fields) = self.fields.as_ref() {
            for v in fields.values() {
                v.collect_new_locs(out, queue);
            }
        }
    }

    fn all_locs(&self) -> HashSet<Loc> {
        let mut out = HashSet::new();
        self.collect_locs(&mut out);
        out
    }

    fn any_loc(&self, pred: &mut impl FnMut(&Loc) -> bool) -> bool {
        for loc in self.locs.iter() {
            if pred(loc) {
                return true;
            }
        }
        if let Some(fields) = self.fields.as_ref() {
            for v in fields.values() {
                if v.any_loc(pred) {
                    return true;
                }
            }
        }
        false
    }

    fn project_field(&self, field: &str) -> AbsVal {
        let mut out = self
            .fields
            .as_ref()
            .and_then(|f| f.get(field))
            .cloned()
            .unwrap_or_default();
        for loc in self.locs.iter() {
            out.locs
                .insert(append_param_seg(loc, PathSeg::Field(field.to_string())));
        }
        out
    }

    fn wrap(self, variant: &str) -> AbsVal {
        if self.is_empty() {
            return self;
        }
        AbsVal {
            locs: LocSet::Empty,
            fields: Some(Box::new(HashMap::from([(format!("__v:{variant}:0"), self)]))),
        }
    }

    fn project_variant(&self, variant: &str, idx: usize) -> AbsVal {
        let mut out = if let Some(fields) = self.fields.as_ref() {
            let vkey = format!("__v:{variant}:{idx}");
            fields.get(&vkey).cloned().unwrap_or_default()
        } else {
            AbsVal::default()
        };
        for loc in self.locs.iter() {
            out.locs.insert(append_param_seg(
                loc,
                PathSeg::Variant(variant.to_string(), idx),
            ));
        }
        out
    }

    fn set_field_path(&mut self, path: &[&str], mut val: AbsVal) {
        if path.is_empty() {
            val.cap_depth(MAX_VAL_DEPTH);
            *self = val;
            return;
        }
        let head = path[0];
        if path.len() == 1 {
            val.cap_depth(MAX_VAL_DEPTH.saturating_sub(1));
            self.fields_mut().insert(head.to_string(), val);
            return;
        }
        self.fields_mut()
            .entry(head.to_string())
            .or_default()
            .set_field_path(&path[1..], val);
        self.cap_depth(MAX_VAL_DEPTH);
    }

    fn join_field_path(&mut self, path: &[&str], val: &AbsVal) -> bool {
        if val.is_empty() {
            return false;
        }
        if path.is_empty() {
            return self.join(val);
        }
        self.join_field_path_at(path, val, MAX_VAL_DEPTH)
    }

    fn join_field_path_at(&mut self, path: &[&str], val: &AbsVal, remaining: usize) -> bool {
        if path.is_empty() {
            return self.join_depth_preserve_leaf_locs(val, remaining);
        }
        if remaining == 0 {
            let mut changed = val.insert_flattened_any(&mut self.locs);
            if let Some(fields) = self.fields.take() {
                if !fields.is_empty() {
                    changed = true;
                    for v in fields.values() {
                        v.insert_flattened_any(&mut self.locs);
                    }
                }
            }
            return changed;
        }
        self.fields_mut()
            .entry(path[0].to_string())
            .or_default()
            .join_field_path_at(&path[1..], val, remaining - 1)
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct FuncSummary {
    writes: LocSet,
    mut_places: Vec<usize>,
    ret: AbsVal,
    published: AbsVal,
    mut_rebind: Vec<Option<AbsVal>>,
    param_stores: FastMap<Loc, AbsVal>,
    fresh_stores: FastMap<FreshChain, AbsVal>,
    fresh_can_store: FastMap<FreshChain, bool>,
}

impl FuncSummary {
    fn clear_non_rebind(&mut self) {
        self.writes = LocSet::Empty;
        self.mut_places.clear();
        self.ret = AbsVal::default();
        self.published = AbsVal::default();
        self.param_stores.clear();
        self.fresh_stores.clear();
        self.fresh_can_store.clear();
    }

    fn join_non_rebind(&mut self, other: &FuncSummary) -> bool {
        let mut changed = self.writes.join_from(&other.writes);
        for &mp in &other.mut_places {
            if !self.mut_places.contains(&mp) {
                self.mut_places.push(mp);
                changed = true;
            }
        }
        changed |= self.ret.join(&other.ret);
        changed |= self.published.join(&other.published);
        for (k, v) in &other.param_stores {
            if v.is_empty() {
                continue;
            }
            if self.param_stores.entry(k.clone()).or_default().join(v) {
                changed = true;
            }
        }
        for (slot, v) in &other.fresh_stores {
            if v.is_empty() {
                continue;
            }
            if self.fresh_stores.entry(slot.clone()).or_default().join(v) {
                changed = true;
            }
        }
        for (slot, &cs) in &other.fresh_can_store {
            let entry = self.fresh_can_store.entry(slot.clone()).or_insert(false);
            if cs && !*entry {
                *entry = true;
                changed = true;
            }
        }
        changed
    }

    fn join(&mut self, other: &FuncSummary) -> bool {
        let mut changed = self.join_non_rebind(other);
        if self.mut_rebind.len() < other.mut_rebind.len() {
            self.mut_rebind.resize(other.mut_rebind.len(), None);
            changed = true;
        }
        for (i, opt) in other.mut_rebind.iter().enumerate() {
            if let Some(ov) = opt {
                match &mut self.mut_rebind[i] {
                    Some(sv) => {
                        if sv.join(ov) {
                            changed = true;
                        }
                    }
                    None => {
                        if !ov.is_empty() {
                            self.mut_rebind[i] = Some(ov.clone());
                            changed = true;
                        }
                    }
                }
            }
        }
        changed
    }

    fn is_strong_rebind(&self, param_idx: usize) -> bool {
        let Some(Some(val)) = self.mut_rebind.get(param_idx) else {
            return false;
        };
        if val.is_empty() {
            return false;
        }
        !val.any_loc(&mut |loc| {
            matches!(loc, Loc::Param(i, path) if *i == param_idx && path.is_empty())
        })
    }
}

struct FuncEntry<'a> {
    def: &'a FuncDef,
    impl_struct: Option<&'a str>,
    func_id: Option<usize>,
    all_idx: usize,
    has_diag_param: bool,
}

fn func_has_diag_param(f: &FuncDef) -> bool {
    f.params
        .iter()
        .any(|p| p.is_mut || p.access != ParamAccess::Legacy)
}

pub(super) struct AliasProg<'a> {
    type_info: &'a TypeInfo,
    structs: FastMap<&'a str, &'a StructDef>,
    enums: FastMap<&'a str, &'a EnumDef>,
    struct_ids: FastMap<&'a str, usize>,
    enum_ids: FastMap<&'a str, usize>,
    has_shared_node: Vec<bool>,
    can_store_node: Vec<bool>,
    funcs: FastMap<Cow<'a, str>, FuncEntry<'a>>,
    single_call: Vec<bool>,
    call_target_bits: Vec<u64>,
    empty_summary: FuncSummary,
}

#[inline]
fn has_call_target_bit(bits: &[u64], id: usize) -> bool {
    bits.get(id >> 6)
        .is_some_and(|&w| (w & (1u64 << (id & 63))) != 0)
}

struct EdgeSink<'c> {
    callees: &'c mut Vec<usize>,
    diag_trigger: &'c mut bool,
}

struct CallCollector<'a, 'b> {
    funcs: &'b FastMap<Cow<'a, str>, FuncEntry<'a>>,
    counts: &'b mut [usize],
    short_counts: &'b mut FastMap<&'a str, usize>,
    call_target_bits: &'b [u64],
    type_info: &'a TypeInfo,
}

impl<'a, 'b> CallCollector<'a, 'b> {
    fn record(&mut self, name: &str) {
        if let Some(entry) = self.funcs.get(name) {
            self.counts[entry.all_idx] += 1;
        } else if !self.short_counts.is_empty() {
            if let Some(c) = self.short_counts.get_mut(name) {
                *c += 1;
            }
        }
    }

    fn note_entry(entry: &FuncEntry<'a>, sink: &mut EdgeSink<'_>) {
        if let Some(cid) = entry.func_id {
            sink.callees.push(cid);
        }
        if entry.has_diag_param {
            *sink.diag_trigger = true;
        }
    }

    fn note_target(&self, target: &str, sink: &mut EdgeSink<'_>) {
        if let Some(entry) = self.funcs.get(target) {
            Self::note_entry(entry, sink);
        }
    }
}

fn collect_calls_in_expr(
    expr: &Expr,
    cc: &mut CallCollector<'_, '_>,
    mut sink: Option<&mut EdgeSink<'_>>,
) {
    match &expr.kind {
        ExprKind::Var(_) => {
            if has_call_target_bit(cc.call_target_bits, expr.id) {
                if let Some(target) = cc.type_info.call_targets.get(&expr.id) {
                    cc.record(target);
                    if let Some((_, short)) = target.rsplit_once("__") {
                        cc.record(short);
                    }
                    if let Some(s) = sink.as_deref_mut() {
                        cc.note_target(target, s);
                    }
                }
            }
        }
        ExprKind::Call(name, _, args) => {
            let entry_opt = cc.funcs.get(name.as_str());
            if let Some(entry) = entry_opt {
                cc.counts[entry.all_idx] += 1;
            } else if !cc.short_counts.is_empty() {
                if let Some(c) = cc.short_counts.get_mut(name.as_str()) {
                    *c += 1;
                }
            }
            if let Some((_, short)) = name.rsplit_once("__") {
                cc.record(short);
            }
            if let Some(s) = sink.as_deref_mut() {
                if has_call_target_bit(cc.call_target_bits, expr.id) {
                    if let Some(target) = cc.type_info.call_targets.get(&expr.id) {
                        if target.as_str() == name.as_str() {
                            if let Some(entry) = entry_opt {
                                CallCollector::note_entry(entry, s);
                            }
                        } else {
                            cc.note_target(target, s);
                        }
                    }
                } else if matches!(name.as_str(), "bytes_view" | "str_view") {
                    *s.diag_trigger = true;
                }
            }
            for a in args {
                collect_calls_in_expr(&a.expr, cc, sink.as_deref_mut());
            }
        }
        ExprKind::MethodCall(base, method, args) => {
            cc.record(method);
            if let Some(s) = sink.as_deref_mut() {
                if !cc.type_info.method_targets.is_empty() {
                    if let Some(mres) = cc.type_info.method_targets.get(&expr.id) {
                        cc.note_target(&mres.func_name, s);
                    }
                }
            }
            collect_calls_in_expr(base, cc, sink.as_deref_mut());
            for a in args {
                collect_calls_in_expr(&a.expr, cc, sink.as_deref_mut());
            }
        }
        ExprKind::Pipe(lhs, rhs) => {
            if let Some(s) = sink.as_deref_mut() {
                if !cc.type_info.pipe_as_method.is_empty()
                    && cc.type_info.pipe_as_method.contains(&expr.id)
                {
                    if let Some(mres) = cc.type_info.method_targets.get(&expr.id) {
                        cc.note_target(&mres.func_name, s);
                    }
                } else if has_call_target_bit(cc.call_target_bits, expr.id) {
                    if let Some(target) = cc.type_info.call_targets.get(&expr.id) {
                        cc.note_target(target, s);
                    }
                } else {
                    let pname = match &rhs.kind {
                        ExprKind::Call(n, _, _) | ExprKind::Var(n) => Some(n.as_str()),
                        _ => None,
                    };
                    if matches!(pname, Some("bytes_view" | "str_view")) {
                        *s.diag_trigger = true;
                    }
                }
            }
            collect_calls_in_expr(lhs, cc, sink.as_deref_mut());
            match &rhs.kind {
                ExprKind::Call(name, _, args) => {
                    cc.record(name);
                    if let Some(short) = name.rsplit("__").next() {
                        if short != name {
                            cc.record(short);
                        }
                    }
                    for a in args {
                        collect_calls_in_expr(&a.expr, cc, sink.as_deref_mut());
                    }
                }
                ExprKind::Var(name) => {
                    cc.record(name);
                }
                _ => {
                    collect_calls_in_expr(rhs, cc, sink);
                }
            }
        }
        ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => {
            collect_calls_in_expr(a, cc, sink.as_deref_mut());
            collect_calls_in_expr(b, cc, sink);
        }
        ExprKind::Unary(_, e)
        | ExprKind::Field(e, _)
        | ExprKind::Try(e)
        | ExprKind::Old(e) => {
            collect_calls_in_expr(e, cc, sink);
        }
        ExprKind::Slice(b, s, e) => {
            collect_calls_in_expr(b, cc, sink.as_deref_mut());
            if let Some(x) = s {
                collect_calls_in_expr(x, cc, sink.as_deref_mut());
            }
            if let Some(x) = e {
                collect_calls_in_expr(x, cc, sink);
            }
        }
        ExprKind::ListLit(xs, _) | ExprKind::TupleLit(xs) => {
            for x in xs {
                collect_calls_in_expr(x, cc, sink.as_deref_mut());
            }
        }
        ExprKind::Interp(parts) => {
            for p in parts {
                if let InterpPart::Expr(e) = p {
                    collect_calls_in_expr(e, cc, sink.as_deref_mut());
                }
            }
        }
        ExprKind::MapLit(ps) => {
            for (k, v) in ps {
                collect_calls_in_expr(k, cc, sink.as_deref_mut());
                collect_calls_in_expr(v, cc, sink.as_deref_mut());
            }
        }
        ExprKind::StructLit(_, _, fs) => {
            for (_, v) in fs {
                collect_calls_in_expr(v, cc, sink.as_deref_mut());
            }
        }
        ExprKind::If(c, t, e) => {
            collect_calls_in_expr(c, cc, sink.as_deref_mut());
            collect_calls_in_expr(t, cc, sink.as_deref_mut());
            if let Some(x) = e {
                collect_calls_in_expr(x, cc, sink);
            }
        }
        ExprKind::Match(s, arms) => {
            collect_calls_in_expr(s, cc, sink.as_deref_mut());
            for arm in arms {
                collect_calls_in_stmts(&arm.stmts, cc, sink.as_deref_mut());
                if let Some(v) = &arm.value {
                    collect_calls_in_expr(v, cc, sink.as_deref_mut());
                }
            }
        }
        ExprKind::Lock {
            mutex,
            stmts,
            value,
            ..
        } => {
            collect_calls_in_expr(mutex, cc, sink.as_deref_mut());
            collect_calls_in_stmts(stmts, cc, sink.as_deref_mut());
            if let Some(v) = value {
                collect_calls_in_expr(v, cc, sink);
            }
        }
        ExprKind::Lambda(_, body) => {
            collect_calls_in_expr(body, cc, sink);
        }
        ExprKind::Quantifier {
            start, end, body, ..
        } => {
            collect_calls_in_expr(start, cc, sink.as_deref_mut());
            collect_calls_in_expr(end, cc, sink.as_deref_mut());
            collect_calls_in_expr(body, cc, sink);
        }
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::RawStr(_, _)
        | ExprKind::TypeRef(_, _) => {}
    }
}

fn collect_calls_in_stmts(
    stmts: &[Stmt],
    cc: &mut CallCollector<'_, '_>,
    mut sink: Option<&mut EdgeSink<'_>>,
) {
    for s in stmts {
        match &s.kind {
            StmtKind::Let(_, _, _, e)
            | StmtKind::ScopedLet(_, _, _, e)
            | StmtKind::LetTuple(_, _, e)
            | StmtKind::Assign(_, e)
            | StmtKind::Expr(e)
            | StmtKind::Assert(e) => {
                collect_calls_in_expr(e, cc, sink.as_deref_mut());
            }
            StmtKind::FieldAssign(b, _, r) => {
                collect_calls_in_expr(b, cc, sink.as_deref_mut());
                collect_calls_in_expr(r, cc, sink.as_deref_mut());
            }
            StmtKind::IndexAssign(b, i, r) => {
                collect_calls_in_expr(b, cc, sink.as_deref_mut());
                collect_calls_in_expr(i, cc, sink.as_deref_mut());
                collect_calls_in_expr(r, cc, sink.as_deref_mut());
            }
            StmtKind::CompoundAssign(t, _, r) => {
                match t {
                    CompoundTarget::Var(_) => {}
                    CompoundTarget::Field(b, _) => {
                        collect_calls_in_expr(b, cc, sink.as_deref_mut());
                    }
                    CompoundTarget::Index(b, i) => {
                        collect_calls_in_expr(b, cc, sink.as_deref_mut());
                        collect_calls_in_expr(i, cc, sink.as_deref_mut());
                    }
                }
                collect_calls_in_expr(r, cc, sink.as_deref_mut());
            }
            StmtKind::Return(opt) => {
                if let Some(e) = opt {
                    collect_calls_in_expr(e, cc, sink.as_deref_mut());
                }
            }
            StmtKind::If(c, t, e) => {
                collect_calls_in_expr(c, cc, sink.as_deref_mut());
                collect_calls_in_stmts(t, cc, sink.as_deref_mut());
                collect_calls_in_stmts(e, cc, sink.as_deref_mut());
            }
            StmtKind::While(c, invs, b) => {
                collect_calls_in_expr(c, cc, sink.as_deref_mut());
                for inv in invs {
                    collect_calls_in_expr(inv, cc, None);
                }
                collect_calls_in_stmts(b, cc, sink.as_deref_mut());
            }
            StmtKind::WhileLet { expr, body, .. } => {
                collect_calls_in_expr(expr, cc, sink.as_deref_mut());
                collect_calls_in_stmts(body, cc, sink.as_deref_mut());
            }
            StmtKind::For(_, it, invs, b) => {
                collect_calls_in_expr(it, cc, sink.as_deref_mut());
                for inv in invs {
                    collect_calls_in_expr(inv, cc, None);
                }
                collect_calls_in_stmts(b, cc, sink.as_deref_mut());
            }
            StmtKind::ForRange(_, st, en, _, invs, b) => {
                collect_calls_in_expr(st, cc, sink.as_deref_mut());
                collect_calls_in_expr(en, cc, sink.as_deref_mut());
                for inv in invs {
                    collect_calls_in_expr(inv, cc, None);
                }
                collect_calls_in_stmts(b, cc, sink.as_deref_mut());
            }
            StmtKind::Match(s, arms) => {
                collect_calls_in_expr(s, cc, sink.as_deref_mut());
                for arm in arms {
                    collect_calls_in_stmts(&arm.body, cc, sink.as_deref_mut());
                }
            }
            StmtKind::Handle(_, provider, body) => {
                collect_calls_in_expr(provider, cc, sink.as_deref_mut());
                collect_calls_in_stmts(body, cc, sink.as_deref_mut());
            }
            StmtKind::Arena(b) | StmtKind::Scope(b) | StmtKind::Defer(b) | StmtKind::Block(b) => {
                collect_calls_in_stmts(b, cc, sink.as_deref_mut());
            }
            StmtKind::Lock { mutex, body, .. } => {
                collect_calls_in_expr(mutex, cc, sink.as_deref_mut());
                collect_calls_in_stmts(body, cc, sink.as_deref_mut());
            }
            StmtKind::Spawn(name, args) => {
                cc.record(name);
                for a in args {
                    collect_calls_in_expr(&a.expr, cc, sink.as_deref_mut());
                }
            }
            StmtKind::Break | StmtKind::Continue => {}
        }
    }
}

fn has_shared_lookup(
    ty: &Type,
    struct_ids: &FastMap<&str, usize>,
    enum_ids: &FastMap<&str, usize>,
    has_shared_node: &[bool],
) -> bool {
    match ty {
        Type::List(_)
        | Type::Map(_, _)
        | Type::Set(_)
        | Type::Pool(_)
        | Type::Table(_)
        | Type::StrBuf
        | Type::BytesView
        | Type::StrView
        | Type::Mutex(_) => true,
        Type::Option(inner) => has_shared_lookup(inner, struct_ids, enum_ids, has_shared_node),
        Type::Result(ok, err) => {
            has_shared_lookup(ok, struct_ids, enum_ids, has_shared_node)
                || has_shared_lookup(err, struct_ids, enum_ids, has_shared_node)
        }
        Type::Tuple(elems) => elems
            .iter()
            .any(|t| has_shared_lookup(t, struct_ids, enum_ids, has_shared_node)),
        Type::Struct(name) => struct_ids
            .get(name.as_str())
            .is_some_and(|&id| has_shared_node[id]),
        Type::Enum(name) => enum_ids
            .get(name.as_str())
            .is_some_and(|&id| has_shared_node[id]),
        _ => false,
    }
}

fn collect_has_shared_deps(
    ty: &Type,
    owner: usize,
    struct_ids: &FastMap<&str, usize>,
    enum_ids: &FastMap<&str, usize>,
    rev_edges: &mut [Vec<usize>],
) -> bool {
    match ty {
        Type::List(_)
        | Type::Map(_, _)
        | Type::Set(_)
        | Type::Pool(_)
        | Type::Table(_)
        | Type::StrBuf
        | Type::BytesView
        | Type::StrView
        | Type::Mutex(_) => true,
        Type::Option(inner) => {
            collect_has_shared_deps(inner, owner, struct_ids, enum_ids, rev_edges)
        }
        Type::Result(ok, err) => {
            let a = collect_has_shared_deps(ok, owner, struct_ids, enum_ids, rev_edges);
            let b = collect_has_shared_deps(err, owner, struct_ids, enum_ids, rev_edges);
            a || b
        }
        Type::Tuple(elems) => {
            let mut direct = false;
            for t in elems {
                if collect_has_shared_deps(t, owner, struct_ids, enum_ids, rev_edges) {
                    direct = true;
                }
            }
            direct
        }
        Type::Struct(name) => {
            if let Some(&dep) = struct_ids.get(name.as_str()) {
                rev_edges[dep].push(owner);
            }
            false
        }
        Type::Enum(name) => {
            if let Some(&dep) = enum_ids.get(name.as_str()) {
                rev_edges[dep].push(owner);
            }
            false
        }
        _ => false,
    }
}

fn collect_can_store_deps(
    ty: &Type,
    owner: usize,
    struct_ids: &FastMap<&str, usize>,
    enum_ids: &FastMap<&str, usize>,
    has_shared_node: &[bool],
    rev_edges: &mut [Vec<usize>],
) -> bool {
    match ty {
        Type::Unknown => true,
        Type::List(elem) | Type::Set(elem) | Type::Pool(elem) | Type::Table(elem) => {
            **elem == Type::Unknown
                || has_shared_lookup(elem, struct_ids, enum_ids, has_shared_node)
        }
        Type::Map(_, val) => {
            **val == Type::Unknown || has_shared_lookup(val, struct_ids, enum_ids, has_shared_node)
        }
        Type::Option(inner) | Type::Mutex(inner) => collect_can_store_deps(
            inner,
            owner,
            struct_ids,
            enum_ids,
            has_shared_node,
            rev_edges,
        ),
        Type::Result(ok, err) => {
            let a = collect_can_store_deps(
                ok,
                owner,
                struct_ids,
                enum_ids,
                has_shared_node,
                rev_edges,
            );
            let b = collect_can_store_deps(
                err,
                owner,
                struct_ids,
                enum_ids,
                has_shared_node,
                rev_edges,
            );
            a || b
        }
        Type::Tuple(elems) => {
            let mut direct = false;
            for t in elems {
                if collect_can_store_deps(
                    t,
                    owner,
                    struct_ids,
                    enum_ids,
                    has_shared_node,
                    rev_edges,
                ) {
                    direct = true;
                }
            }
            direct
        }
        Type::Struct(name) => {
            if let Some(&dep) = struct_ids.get(name.as_str()) {
                rev_edges[dep].push(owner);
            }
            false
        }
        Type::Enum(name) => {
            if let Some(&dep) = enum_ids.get(name.as_str()) {
                rev_edges[dep].push(owner);
            }
            false
        }
        _ => false,
    }
}

fn propagate_reachability(flags: &mut [bool], rev_edges: &[Vec<usize>], queue: &mut VecDeque<usize>) {
    while let Some(v) = queue.pop_front() {
        for &parent in &rev_edges[v] {
            if !flags[parent] {
                flags[parent] = true;
                queue.push_back(parent);
            }
        }
    }
}

pub(super) struct CallGraph<'a> {
    pub(super) func_order: Vec<(Cow<'a, str>, &'a FuncDef)>,
    callee_offsets: Vec<usize>,
    callee_data: Vec<usize>,
    has_self_edge: Vec<bool>,
    pub(super) can_emit_diags: Vec<bool>,
}

struct TarjanFrame {
    node: usize,
    edge_idx: usize,
    edge_end: usize,
}

fn tarjan_sccs(
    n: usize,
    callee_offsets: &[usize],
    callee_data: &[usize],
) -> (Vec<Vec<usize>>, Vec<usize>) {
    let mut index = vec![usize::MAX; n];
    let mut lowlink = vec![0usize; n];
    let mut on_stack = vec![false; n];
    let mut tarjan_stack: Vec<usize> = Vec::with_capacity(n);
    let mut call_stack: Vec<TarjanFrame> = Vec::new();
    let mut sccs: Vec<Vec<usize>> = Vec::with_capacity(n);
    let mut scc_id = vec![usize::MAX; n];
    let mut next_index = 0usize;

    for start in 0..n {
        if index[start] != usize::MAX {
            continue;
        }
        index[start] = next_index;
        lowlink[start] = next_index;
        next_index += 1;
        tarjan_stack.push(start);
        on_stack[start] = true;
        call_stack.push(TarjanFrame {
            node: start,
            edge_idx: callee_offsets[start],
            edge_end: callee_offsets[start + 1],
        });

        while let Some(frame) = call_stack.last_mut() {
            let v = frame.node;
            if frame.edge_idx < frame.edge_end {
                let w = callee_data[frame.edge_idx];
                frame.edge_idx += 1;
                if index[w] == usize::MAX {
                    index[w] = next_index;
                    lowlink[w] = next_index;
                    next_index += 1;
                    tarjan_stack.push(w);
                    on_stack[w] = true;
                    call_stack.push(TarjanFrame {
                        node: w,
                        edge_idx: callee_offsets[w],
                        edge_end: callee_offsets[w + 1],
                    });
                } else if on_stack[w] && index[w] < lowlink[v] {
                    lowlink[v] = index[w];
                }
            } else {
                call_stack.pop();
                if lowlink[v] == index[v] {
                    let cid = sccs.len();
                    let mut comp = Vec::new();
                    while let Some(w) = tarjan_stack.pop() {
                        on_stack[w] = false;
                        scc_id[w] = cid;
                        comp.push(w);
                        if w == v {
                            break;
                        }
                    }
                    if comp.len() > 1 {
                        comp.sort_unstable();
                    }
                    sccs.push(comp);
                }
                if let Some(parent) = call_stack.last() {
                    let p = parent.node;
                    if lowlink[v] < lowlink[p] {
                        lowlink[p] = lowlink[v];
                    }
                }
            }
        }
    }

    (sccs, scc_id)
}

impl<'a> AliasProg<'a> {
    pub(super) fn new(prog: &'a Program, type_info: &'a TypeInfo) -> (Self, CallGraph<'a>) {
        let mut structs: FastMap<&'a str, &'a StructDef> =
            FastMap::with_capacity_and_hasher(prog.structs.len(), Default::default());
        let mut struct_ids: FastMap<&'a str, usize> =
            FastMap::with_capacity_and_hasher(prog.structs.len(), Default::default());
        for (i, sd) in prog.structs.iter().enumerate() {
            structs.insert(sd.name.as_str(), sd);
            struct_ids.insert(sd.name.as_str(), i);
        }
        let enum_offset = prog.structs.len();
        let mut enums: FastMap<&'a str, &'a EnumDef> =
            FastMap::with_capacity_and_hasher(prog.enums.len(), Default::default());
        let mut enum_ids: FastMap<&'a str, usize> =
            FastMap::with_capacity_and_hasher(prog.enums.len(), Default::default());
        for (i, ed) in prog.enums.iter().enumerate() {
            enums.insert(ed.name.as_str(), ed);
            enum_ids.insert(ed.name.as_str(), enum_offset + i);
        }

        let num_type_nodes = prog.structs.len() + prog.enums.len();
        let mut has_shared_node = vec![false; num_type_nodes];
        let mut can_store_node = vec![false; num_type_nodes];
        if num_type_nodes > 0 {
            let mut rev_has: Vec<Vec<usize>> = vec![Vec::new(); num_type_nodes];
            let mut queue = VecDeque::new();
            for (i, sd) in prog.structs.iter().enumerate() {
                if struct_ids.get(sd.name.as_str()).copied() != Some(i) {
                    continue;
                }
                let mut direct = false;
                for f in &sd.fields {
                    if collect_has_shared_deps(&f.ty, i, &struct_ids, &enum_ids, &mut rev_has) {
                        direct = true;
                    }
                }
                if direct {
                    has_shared_node[i] = true;
                    queue.push_back(i);
                }
            }
            for (i, ed) in prog.enums.iter().enumerate() {
                let node = enum_offset + i;
                if enum_ids.get(ed.name.as_str()).copied() != Some(node) {
                    continue;
                }
                let mut direct = false;
                for v in &ed.variants {
                    for ft in &v.fields {
                        if collect_has_shared_deps(ft, node, &struct_ids, &enum_ids, &mut rev_has)
                        {
                            direct = true;
                        }
                    }
                }
                if direct {
                    has_shared_node[node] = true;
                    queue.push_back(node);
                }
            }
            propagate_reachability(&mut has_shared_node, &rev_has, &mut queue);

            let mut rev_store: Vec<Vec<usize>> = vec![Vec::new(); num_type_nodes];
            queue.clear();
            for (i, sd) in prog.structs.iter().enumerate() {
                if struct_ids.get(sd.name.as_str()).copied() != Some(i) {
                    continue;
                }
                let mut direct = false;
                for f in &sd.fields {
                    if collect_can_store_deps(
                        &f.ty,
                        i,
                        &struct_ids,
                        &enum_ids,
                        &has_shared_node,
                        &mut rev_store,
                    ) {
                        direct = true;
                    }
                }
                if direct {
                    can_store_node[i] = true;
                    queue.push_back(i);
                }
            }
            for (i, ed) in prog.enums.iter().enumerate() {
                let node = enum_offset + i;
                if enum_ids.get(ed.name.as_str()).copied() != Some(node) {
                    continue;
                }
                let mut direct = false;
                for v in &ed.variants {
                    for ft in &v.fields {
                        if collect_can_store_deps(
                            ft,
                            node,
                            &struct_ids,
                            &enum_ids,
                            &has_shared_node,
                            &mut rev_store,
                        ) {
                            direct = true;
                        }
                    }
                }
                if direct {
                    can_store_node[node] = true;
                    queue.push_back(node);
                }
            }
            propagate_reachability(&mut can_store_node, &rev_store, &mut queue);
        }

        let total_methods: usize = prog.impls.iter().map(|imp| imp.methods.len()).sum();
        let cap = prog.funcs.len() + total_methods;
        let mut funcs: FastMap<Cow<'a, str>, FuncEntry<'a>> =
            FastMap::with_capacity_and_hasher(cap, Default::default());
        let mut func_order: Vec<(Cow<'a, str>, &'a FuncDef)> = Vec::with_capacity(cap);
        let mut func_all_idx: Vec<usize> = Vec::with_capacity(cap);
        let mut short_candidates: Vec<&'a str> = Vec::new();
        let mut all_count = 0usize;

        for f in &prog.funcs {
            let all_idx = all_count;
            all_count += 1;
            let func_id = if f.extern_c.is_none() {
                let id = func_order.len();
                func_order.push((Cow::Borrowed(f.name.as_str()), f));
                func_all_idx.push(all_idx);
                Some(id)
            } else {
                None
            };
            if let Some((_, short)) = f.name.rsplit_once("__") {
                short_candidates.push(short);
            }
            funcs.insert(
                Cow::Borrowed(f.name.as_str()),
                FuncEntry {
                    def: f,
                    impl_struct: None,
                    func_id,
                    all_idx,
                    has_diag_param: func_has_diag_param(f),
                },
            );
        }
        for imp in &prog.impls {
            for m in &imp.methods {
                let key = format!("{}__{}", imp.struct_name, m.name);
                let all_idx = all_count;
                all_count += 1;
                let func_id = if m.extern_c.is_none() {
                    let id = func_order.len();
                    func_order.push((Cow::Owned(key.clone()), m));
                    func_all_idx.push(all_idx);
                    Some(id)
                } else {
                    None
                };
                let short = m.name.rsplit_once("__").map_or(m.name.as_str(), |(_, s)| s);
                short_candidates.push(short);
                funcs.insert(
                    Cow::Owned(key),
                    FuncEntry {
                        def: m,
                        impl_struct: Some(imp.struct_name.as_str()),
                        func_id,
                        all_idx,
                        has_diag_param: func_has_diag_param(m),
                    },
                );
            }
        }

        let n = func_order.len();
        let mut callee_offsets: Vec<usize> = Vec::with_capacity(n + 1);
        let mut callee_data: Vec<usize> = Vec::with_capacity(n);
        let mut has_self_edge = vec![false; n];
        let mut can_emit_diags = vec![false; n];
        let mut call_counts = vec![0usize; all_count];
        let mut short_counts: FastMap<&'a str, usize> = if short_candidates.is_empty() {
            FastMap::default()
        } else {
            let mut m = FastMap::with_capacity_and_hasher(
                short_candidates.len(),
                Default::default(),
            );
            for short in short_candidates {
                if !funcs.contains_key(short) {
                    m.insert(short, 0);
                }
            }
            m
        };

        let mut call_target_bits: Vec<u64> = Vec::new();
        if !type_info.call_targets.is_empty() {
            let max_id = type_info.call_targets.keys().copied().max().unwrap_or(0);
            call_target_bits.resize((max_id >> 6) + 1, 0);
            for &id in type_info.call_targets.keys() {
                call_target_bits[id >> 6] |= 1u64 << (id & 63);
            }
        }

        let mut cc = CallCollector {
            funcs: &funcs,
            counts: &mut call_counts,
            short_counts: &mut short_counts,
            call_target_bits: &call_target_bits,
            type_info,
        };
        let mut raw_edges: Vec<usize> = Vec::new();

        for (uid, (_, fdef)) in func_order.iter().enumerate() {
            callee_offsets.push(callee_data.len());
            raw_edges.clear();
            let mut diag_trigger = fdef
                .params
                .iter()
                .any(|p| p.access != ParamAccess::Legacy);
            let mut sink = EdgeSink {
                callees: &mut raw_edges,
                diag_trigger: &mut diag_trigger,
            };
            collect_calls_in_stmts(&fdef.body, &mut cc, Some(&mut sink));
            can_emit_diags[uid] = diag_trigger;
            if raw_edges.len() > 1 {
                raw_edges.sort_unstable();
                raw_edges.dedup();
            }
            for &vid in &raw_edges {
                if vid == uid {
                    has_self_edge[uid] = true;
                }
            }
            callee_data.extend_from_slice(&raw_edges);
        }
        callee_offsets.push(callee_data.len());
        for f in &prog.funcs {
            if f.extern_c.is_some() {
                collect_calls_in_stmts(&f.body, &mut cc, None);
            }
        }
        for imp in &prog.impls {
            for m in &imp.methods {
                if m.extern_c.is_some() {
                    collect_calls_in_stmts(&m.body, &mut cc, None);
                }
            }
        }
        for t in &prog.tests {
            collect_calls_in_stmts(&t.body, &mut cc, None);
        }
        for fz in &prog.fuzzes {
            collect_calls_in_stmts(&fz.body, &mut cc, None);
        }

        let mut single_call = vec![false; n];
        let has_short_counts = !short_counts.is_empty();
        for (u, ((key, _), &all_idx)) in func_order.iter().zip(&func_all_idx).enumerate() {
            if call_counts[all_idx] != 1 {
                continue;
            }
            let key_str = key.as_ref();
            let c_short = if let Some((_, short)) = key_str.rsplit_once("__") {
                if let Some(se) = funcs.get(short) {
                    call_counts[se.all_idx]
                } else if has_short_counts {
                    short_counts.get(short).copied().unwrap_or(0)
                } else {
                    0
                }
            } else {
                1
            };
            single_call[u] = c_short == 1;
        }

        let ap = Self {
            type_info,
            structs,
            enums,
            struct_ids,
            enum_ids,
            has_shared_node,
            can_store_node,
            funcs,
            single_call,
            call_target_bits,
            empty_summary: FuncSummary::default(),
        };
        let graph = CallGraph {
            func_order,
            callee_offsets,
            callee_data,
            has_self_edge,
            can_emit_diags,
        };
        (ap, graph)
    }

    pub(super) fn display_name(&self, key: &str) -> Cow<'a, str> {
        if let Some(label) = self.type_info.source_labels.get(key) {
            return Cow::Borrowed(label.as_str());
        }
        if let Some(entry) = self.funcs.get(key) {
            if let Some(sname) = entry.impl_struct {
                let base = demangle_module_name(sname);
                return Cow::Owned(format!("{base}.{}", entry.def.name));
            }
        }
        Cow::Owned(demangle_module_name(key).to_string())
    }

    fn has_shared(&self, ty: &Type) -> bool {
        has_shared_lookup(ty, &self.struct_ids, &self.enum_ids, &self.has_shared_node)
    }

    fn can_store_shared(&self, ty: &Type) -> bool {
        match ty {
            Type::Unknown => true,
            Type::List(elem) | Type::Set(elem) | Type::Pool(elem) | Type::Table(elem) => {
                **elem == Type::Unknown || self.has_shared(elem)
            }
            Type::Map(_, val) => **val == Type::Unknown || self.has_shared(val),
            Type::Option(inner) | Type::Mutex(inner) => self.can_store_shared(inner),
            Type::Result(ok, err) => self.can_store_shared(ok) || self.can_store_shared(err),
            Type::Tuple(elems) => elems.iter().any(|t| self.can_store_shared(t)),
            Type::Struct(name) => self
                .struct_ids
                .get(name.as_str())
                .is_some_and(|&id| self.can_store_node[id]),
            Type::Enum(name) => self
                .enum_ids
                .get(name.as_str())
                .is_some_and(|&id| self.can_store_node[id]),
            _ => false,
        }
    }

    fn elem_type_of<'b>(&self, ty: &'b Type) -> Option<&'b Type> {
        match ty {
            Type::List(e) | Type::Set(e) | Type::Pool(e) | Type::Table(e) => Some(e),
            Type::Map(_, v) => Some(v),
            _ => None,
        }
    }

    fn build_param_val(
        &self,
        param_idx: usize,
        path: Vec<PathSeg>,
        ty: &Type,
        include_shared_param: bool,
        loc_can_store: &mut FastMap<Loc, bool>,
    ) -> AbsVal {
        if !self.has_shared(ty) {
            return AbsVal::default();
        }
        if path.len() < MAX_VAL_DEPTH {
            match ty {
                Type::Tuple(elems) => {
                    let mut out = AbsVal::default();
                    for (idx, ety) in elems.iter().enumerate() {
                        if self.has_shared(ety) {
                            let mut sub_path = path.clone();
                            let key = idx.to_string();
                            sub_path.push(PathSeg::Field(key.clone()));
                            let sub = self.build_param_val(
                                param_idx,
                                sub_path,
                                ety,
                                include_shared_param,
                                loc_can_store,
                            );
                            out.fields_mut().insert(key, sub);
                        }
                    }
                    return out;
                }
                Type::Struct(sname) => {
                    if let Some(sd) = self.structs.get(sname.as_str()) {
                        let mut out = AbsVal::default();
                        for f in &sd.fields {
                            if self.has_shared(&f.ty) {
                                let mut sub_path = path.clone();
                                sub_path.push(PathSeg::Field(f.name.clone()));
                                let sub = self.build_param_val(
                                    param_idx,
                                    sub_path,
                                    &f.ty,
                                    include_shared_param,
                                    loc_can_store,
                                );
                                out.fields_mut().insert(f.name.clone(), sub);
                            }
                        }
                        return out;
                    }
                }
                _ => {}
            }
        }
        let mut final_path = path;
        if final_path.len() >= MAX_VAL_DEPTH && matches!(ty, Type::Tuple(_) | Type::Struct(_)) {
            final_path.push(PathSeg::Any);
        }
        let loc = Loc::Param(param_idx, ParamPath::from_vec(final_path));
        loc_can_store.insert(loc.clone(), self.can_store_shared(ty));
        let mut val = AbsVal::single(loc);
        if include_shared_param {
            val.locs.insert(Loc::SharedParam);
        }
        val
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    Fallthrough,
    Jump,
}

#[derive(Default)]
struct Env<'a> {
    bindings: FastMap<&'a str, usize>,
    var_ids: Vec<usize>,
    values: Vec<AbsVal>,
    binding_undo: Vec<(&'a str, Option<usize>)>,
    value_undo: Vec<(usize, AbsVal)>,
    branch_limits: Vec<usize>,
}

impl<'a> Env<'a> {
    fn clear(&mut self) {
        self.bindings.clear();
        self.var_ids.clear();
        self.values.clear();
        self.binding_undo.clear();
        self.value_undo.clear();
        self.branch_limits.clear();
    }
    fn undo_to(&mut self, undo_mark: usize, slot_mark: usize) {
        while self.binding_undo.len() > undo_mark {
            let (name, prev) = self.binding_undo.pop().unwrap();
            match prev {
                Some(old_slot) => {
                    self.bindings.insert(name, old_slot);
                }
                None => {
                    self.bindings.remove(name);
                }
            }
        }
        self.values.truncate(slot_mark);
        self.var_ids.truncate(slot_mark);
    }

    fn undo_bindings_only(&mut self, undo_mark: usize, slot_mark: usize) {
        while self.binding_undo.len() > undo_mark {
            let (name, prev) = self.binding_undo.pop().unwrap();
            match prev {
                Some(old_slot) => {
                    self.bindings.insert(name, old_slot);
                }
                None => {
                    self.bindings.remove(name);
                }
            }
        }
        self.var_ids.truncate(slot_mark);
    }

    fn set_slot(&mut self, slot: usize, val: AbsVal) {
        if slot < self.values.len() {
            if let Some(&limit) = self.branch_limits.last() {
                if slot < limit {
                    let prev = std::mem::replace(&mut self.values[slot], val);
                    self.value_undo.push((slot, prev));
                    return;
                }
            }
            self.values[slot] = val;
        }
    }

    fn slot_mut(&mut self, slot: usize) -> Option<&mut AbsVal> {
        if slot < self.values.len() {
            if let Some(&limit) = self.branch_limits.last() {
                if slot < limit {
                    self.value_undo.push((slot, self.values[slot].clone()));
                }
            }
            Some(&mut self.values[slot])
        } else {
            None
        }
    }

    fn join_slot(&mut self, slot: usize, incoming: &AbsVal) -> bool {
        if slot < self.values.len() {
            if let Some(&limit) = self.branch_limits.last() {
                if slot < limit {
                    let prev = self.values[slot].clone();
                    if self.values[slot].join(incoming) {
                        self.value_undo.push((slot, prev));
                        return true;
                    }
                    return false;
                }
            }
            self.values[slot].join(incoming)
        } else {
            false
        }
    }

    fn begin_branch(&mut self, outer_len: usize) -> usize {
        self.branch_limits.push(outer_len);
        self.value_undo.len()
    }

    fn rollback_branch(&mut self, val_mark: usize, outer_len: usize) {
        while self.value_undo.len() > val_mark {
            let (slot, prev) = self.value_undo.pop().unwrap();
            if slot < outer_len {
                self.values[slot] = prev;
            }
        }
    }

    fn take_branch_changes_map(
        &mut self,
        val_mark: usize,
        outer_len: usize,
    ) -> FastMap<usize, AbsVal> {
        if self.value_undo.len() == val_mark {
            return FastMap::default();
        }
        let mut changed: FastMap<usize, AbsVal> = FastMap::default();
        while self.value_undo.len() > val_mark {
            let (slot, prev) = self.value_undo.pop().unwrap();
            if slot < outer_len {
                let current = std::mem::replace(&mut self.values[slot], prev);
                changed.entry(slot).or_insert(current);
            }
        }
        changed
    }

    fn end_branch(&mut self) {
        self.branch_limits.pop();
    }

    fn commit_two_arms(
        &mut self,
        then_changes: FastMap<usize, AbsVal>,
        mut else_changes: FastMap<usize, AbsVal>,
    ) {
        for (slot, mut tval) in then_changes {
            if let Some(eval) = else_changes.remove(&slot) {
                tval.join(&eval);
                self.set_slot(slot, tval);
            } else {
                self.join_slot(slot, &tval);
            }
        }
        for (slot, eval) in else_changes {
            self.join_slot(slot, &eval);
        }
    }

    fn commit_multi_arms(
        &mut self,
        fallthrough_count: usize,
        arm_changes: Vec<FastMap<usize, AbsVal>>,
    ) {
        if fallthrough_count == 0 || arm_changes.is_empty() {
            return;
        }
        let mut merged: FastMap<usize, (usize, AbsVal)> = FastMap::default();
        for map in arm_changes {
            for (slot, val) in map {
                match merged.entry(slot) {
                    Entry::Occupied(mut e) => {
                        let (count, acc) = e.get_mut();
                        *count += 1;
                        acc.join(&val);
                    }
                    Entry::Vacant(e) => {
                        e.insert((1, val));
                    }
                }
            }
        }
        for (slot, (count, val)) in merged {
            if count == fallthrough_count {
                self.set_slot(slot, val);
            } else {
                self.join_slot(slot, &val);
            }
        }
    }
}

#[derive(Clone)]
struct DeferEntry<'a> {
    bindings: FastMap<&'a str, usize>,
    body: &'a [Stmt],
}

struct LoopFrame {
    defer_depth: usize,
    outer_len: usize,
    backedges: Vec<Vec<AbsVal>>,
    exits: Vec<Vec<AbsVal>>,
}

struct Analyzer<'a, 'b> {
    ap: &'b AliasProg<'a>,
    summaries: &'b [FuncSummary],
    func_label: &'b str,
    param_is_mut: Vec<bool>,
    readonly: FastSet<usize>,
    exclusive: FastSet<usize>,
    line: usize,
    emit_diags: bool,
    diags: &'b mut Vec<Diagnostic>,
    heap_edges: FastMap<Loc, AbsVal>,
    param_heap_edges: FastMap<usize, Vec<Loc>>,
    heap_version: u64,
    loc_can_store: FastMap<Loc, bool>,
    ret_val: AbsVal,
    published: AbsVal,
    writes: LocSet,
    mut_places: Vec<usize>,
    lock_origins: FastMap<usize, AbsVal>,
    lock_slots: FastMap<usize, usize>,
    exit_mut_params: Vec<Option<AbsVal>>,
    loops: Vec<LoopFrame>,
    defer_scopes: Vec<Vec<DeferEntry<'a>>>,
    next_var: usize,
    frozen: Vec<HashSet<AliasKey>>,
}

impl<'a, 'b> Analyzer<'a, 'b> {
    fn bind_new(&mut self, env: &mut Env<'a>, name: &'a str, val: AbsVal) {
        let slot = env.values.len();
        let vid = self.next_var;
        self.next_var += 1;
        let prev = env.bindings.insert(name, slot);
        env.binding_undo.push((name, prev));
        env.var_ids.push(vid);
        env.values.push(val);
    }

    fn env_get(env: &Env<'a>, name: &str) -> AbsVal {
        env.bindings
            .get(name)
            .and_then(|&slot| env.values.get(slot))
            .cloned()
            .unwrap_or_default()
    }

    fn env_set(env: &mut Env<'a>, name: &str, val: AbsVal) {
        if let Some(&slot) = env.bindings.get(name) {
            env.set_slot(slot, val);
        }
    }

    fn env_get_mut<'c>(env: &'c mut Env<'a>, name: &str) -> Option<&'c mut AbsVal> {
        let slot = *env.bindings.get(name)?;
        env.slot_mut(slot)
    }

    fn join_heap_edge(&mut self, loc: Loc, incoming: &AbsVal) -> bool {
        if incoming.is_empty() {
            return false;
        }
        let changed = match self.heap_edges.entry(loc) {
            Entry::Occupied(mut e) => e.get_mut().join(incoming),
            Entry::Vacant(e) => {
                if let Loc::Param(idx, _) = e.key() {
                    self.param_heap_edges
                        .entry(*idx)
                        .or_default()
                        .push(e.key().clone());
                }
                let mut val = AbsVal::default();
                let c = val.join(incoming);
                e.insert(val);
                c
            }
        };
        if changed {
            self.heap_version += 1;
        }
        changed
    }

    fn join_heap_edge_field(&mut self, loc: Loc, path: &[&str], incoming: &AbsVal) -> bool {
        if incoming.is_empty() {
            return false;
        }
        let changed = match self.heap_edges.entry(loc) {
            Entry::Occupied(mut e) => e.get_mut().join_field_path(path, incoming),
            Entry::Vacant(e) => {
                if let Loc::Param(idx, _) = e.key() {
                    self.param_heap_edges
                        .entry(*idx)
                        .or_default()
                        .push(e.key().clone());
                }
                let mut val = AbsVal::default();
                let c = val.join_field_path(path, incoming);
                e.insert(val);
                c
            }
        };
        if changed {
            self.heap_version += 1;
        }
        changed
    }

    fn expand_locs(&self, initial: HashSet<Loc>) -> HashSet<Loc> {
        if initial.is_empty() || self.heap_edges.is_empty() {
            return initial;
        }
        let mut out = initial;
        let mut queue: Vec<Loc> = out.iter().cloned().collect();
        while let Some(loc) = queue.pop() {
            if let Some(child) = self.heap_edges.get(&loc) {
                child.collect_new_locs(&mut out, &mut queue);
            }
            if let Loc::Param(idx, path) = &loc {
                if let Some(bucket) = self.param_heap_edges.get(idx) {
                    let path_slice = path.as_slice();
                    for hloc in bucket {
                        if let Loc::Param(_, hpath) = hloc {
                            let hslice = hpath.as_slice();
                            if hslice != path_slice
                                && (self.emit_diags || paths_overlap(path_slice, hslice))
                            {
                                if let Some(child) = self.heap_edges.get(hloc) {
                                    child.collect_new_locs(&mut out, &mut queue);
                                }
                            }
                        }
                    }
                }
            }
        }
        out
    }

    fn expand_val_locs(&self, val: &AbsVal) -> HashSet<Loc> {
        self.expand_locs(val.all_locs())
    }

    fn project_index(&self, base_val: &AbsVal, result_ty: &Type) -> AbsVal {
        if *result_ty != Type::Unknown && !self.ap.has_shared(result_ty) {
            return AbsVal::default();
        }
        if base_val.is_empty() {
            return AbsVal::default();
        }
        let mut out = AbsVal::default();
        let mut process_loc = |loc: &Loc| {
            if let Some(elem_val) = self.heap_edges.get(loc) {
                out.join(elem_val);
            }
            if let Loc::Param(idx, path) = loc {
                if let Some(bucket) = self.param_heap_edges.get(idx) {
                    let path_slice = path.as_slice();
                    for hloc in bucket {
                        if let Loc::Param(_, hpath) = hloc {
                            let hslice = hpath.as_slice();
                            if hslice != path_slice
                                && (self.emit_diags || paths_overlap(path_slice, hslice))
                            {
                                if let Some(elem_val) = self.heap_edges.get(hloc) {
                                    out.join(elem_val);
                                }
                            }
                        }
                    }
                }
                out.locs.insert(append_param_seg(loc, PathSeg::Elem));
            } else if matches!(loc, Loc::SharedParam | Loc::Lock(_)) {
                out.locs.insert(loc.clone());
            }
        };
        if base_val.fields.is_none() {
            for loc in base_val.locs.iter() {
                process_loc(loc);
            }
        } else {
            let base_locs = base_val.all_locs();
            for loc in &base_locs {
                process_loc(loc);
            }
        }
        out.cap_depth(MAX_VAL_DEPTH);
        out
    }

    fn readonly_origin(&self, locations: impl IntoIterator<Item = Loc>) -> bool {
        locations
            .into_iter()
            .any(|loc| matches!(loc, Loc::Param(index, _) if self.readonly.contains(&index)))
    }

    fn readonly_error(&mut self, code: &'static str, message: &str) {
        if self.emit_diags
            && !self
                .diags
                .iter()
                .any(|d| d.code == code && d.line == self.line && d.func == self.func_label)
        {
            err(self.diags, code, self.line, self.func_label, message);
        }
    }

    fn check_escape(&mut self, value: &AbsVal) {
        if !self.readonly.is_empty() && self.readonly_origin(self.expand_val_locs(value)) {
            self.readonly_error(
                "readonly_escape",
                "readonly storage cannot escape through a return or into caller-reachable state",
            );
        }
    }

    fn publish(&mut self, value: &AbsVal) {
        if value.is_empty() {
            return;
        }
        self.check_escape(value);
        if self.emit_diags {
            return;
        }
        let mut expanded = value.clone();
        expanded.locs.extend_owned(self.expand_val_locs(value));
        self.published.join(&expanded);
    }

    fn store_into_direct(&mut self, target_val: &AbsVal, incoming: &AbsVal) {
        if incoming.is_empty() || target_val.is_empty() {
            return;
        }
        if target_val.fields.is_none() {
            if let LocSet::One(loc) = &target_val.locs {
                if matches!(loc, Loc::Param(..) | Loc::Lock(_)) {
                    self.check_escape(incoming);
                }
                if self.loc_can_store.get(loc).copied().unwrap_or(true) {
                    self.join_heap_edge(loc.clone(), incoming);
                }
                return;
            }
        }
        let targets = target_val.all_locs();
        if targets
            .iter()
            .any(|loc| matches!(loc, Loc::Param(..) | Loc::Lock(_)))
        {
            self.check_escape(incoming);
        }
        for loc in targets {
            if self.loc_can_store.get(&loc).copied().unwrap_or(true) {
                self.join_heap_edge(loc, incoming);
            }
        }
    }

    fn store_into_direct_field(&mut self, target_val: &AbsVal, path: &[&str], incoming: &AbsVal) {
        if incoming.is_empty() || target_val.is_empty() {
            return;
        }
        if target_val.fields.is_none() {
            if let LocSet::One(loc) = &target_val.locs {
                if matches!(loc, Loc::Param(..) | Loc::Lock(_)) {
                    self.check_escape(incoming);
                }
                if self.loc_can_store.get(loc).copied().unwrap_or(true) {
                    self.join_heap_edge_field(loc.clone(), path, incoming);
                }
                return;
            }
        }
        let targets = target_val.all_locs();
        if targets
            .iter()
            .any(|loc| matches!(loc, Loc::Param(..) | Loc::Lock(_)))
        {
            self.check_escape(incoming);
        }
        for loc in targets {
            if self.loc_can_store.get(&loc).copied().unwrap_or(true) {
                self.join_heap_edge_field(loc, path, incoming);
            }
        }
    }

    fn store_into_reachable(&mut self, target_val: &AbsVal, incoming: &AbsVal) {
        if incoming.is_empty() || target_val.is_empty() {
            return;
        }
        let reachable = self.expand_val_locs(target_val);
        if reachable
            .iter()
            .any(|loc| matches!(loc, Loc::Param(..) | Loc::Lock(_)))
        {
            self.check_escape(incoming);
        }
        for loc in reachable {
            if self.loc_can_store.get(&loc).copied().unwrap_or(true) {
                self.join_heap_edge(loc, incoming);
            }
        }
    }

    fn reject_frozen(&mut self, keys: &HashSet<AliasKey>) {
        if self.frozen.iter().any(|borrow| keys_overlap(borrow, keys)) {
            let line = self.line;
            if !self
                .diags
                .iter()
                .any(|d| d.line == line && d.func == self.func_label && d.code == "cannot_mutate_viewed")
            {
                err(
                    self.diags,
                    "cannot_mutate_viewed",
                    line,
                    self.func_label,
                    "cannot change backing storage while a lexical byte or text view is live",
                );
            }
        }
    }

    fn record_write(&mut self, value: &AbsVal) {
        if value.locs.is_empty() {
            return;
        }
        if !self.frozen.is_empty() {
            let keys = value.locs.iter().cloned().map(AliasKey::Loc).collect();
            self.reject_frozen(&keys);
        }
        if self.emit_diags && self.readonly.is_empty() {
            return;
        }
        if let LocSet::One(loc) = &value.locs {
            match loc {
                Loc::Param(index, _) => {
                    if self.readonly.contains(index) {
                        self.readonly_error(
                            "readonly_mutation",
                            "cannot change storage borrowed through a readonly parameter",
                        );
                    }
                    if !self.emit_diags && !self.writes.contains(loc) {
                        self.writes.insert(loc.clone());
                    }
                    return;
                }
                Loc::Lock(_) => {}
                _ => return,
            }
        }
        let mut pending: Vec<Loc> = Vec::new();
        for loc in value.locs.iter() {
            match loc {
                Loc::Param(index, _) => {
                    if self.readonly.contains(index) {
                        self.readonly_error(
                            "readonly_mutation",
                            "cannot change storage borrowed through a readonly parameter",
                        );
                    }
                    if !self.emit_diags && !self.writes.contains(loc) {
                        self.writes.insert(loc.clone());
                    }
                }
                Loc::Lock(_) => pending.push(loc.clone()),
                _ => {}
            }
        }
        if pending.is_empty() {
            return;
        }
        let mut locks = HashSet::new();
        while let Some(loc) = pending.pop() {
            match loc {
                Loc::Param(index, _) => {
                    if self.readonly.contains(&index) {
                        self.readonly_error(
                            "readonly_mutation",
                            "cannot change storage borrowed through a readonly parameter",
                        );
                    }
                    if !self.emit_diags {
                        self.writes.insert(loc);
                    }
                }
                Loc::Lock(id) if locks.insert(id) => {
                    if let Some(origins) = self.lock_origins.get(&id) {
                        pending.extend(origins.locs.iter().cloned());
                    }
                }
                _ => {}
            }
        }
    }

    fn is_mut_param_slot(&self, name: &str, env: &Env<'a>) -> bool {
        env.bindings.get(name).is_some_and(|&slot| {
            let vid = env.var_ids[slot];
            vid < self.param_is_mut.len() && self.param_is_mut[vid]
        })
    }

    fn record_slot_write(&mut self, name: &str, env: &Env<'a>) {
        if let Some(&slot) = env.bindings.get(name) {
            let vid = env.var_ids[slot];
            if !self.frozen.is_empty() {
                self.reject_frozen(&HashSet::from([AliasKey::Var(vid)]));
            }
            if self.readonly.contains(&vid) {
                self.readonly_error("readonly_mutation", "cannot change a readonly parameter");
            }
            if !self.emit_diags && vid < self.param_is_mut.len() && self.param_is_mut[vid] {
                if !self.mut_places.contains(&vid) {
                    self.mut_places.push(vid);
                }
            }
            if let Some(&lock) = self.lock_slots.get(&vid) {
                self.record_write(&AbsVal::single(Loc::Lock(lock)));
            }
        }
    }

    fn bind_lock(
        &mut self,
        mutex: &Expr,
        binding: &'a str,
        origins: AbsVal,
        env: &mut Env<'a>,
    ) -> usize {
        let handle = Loc::Lock(mutex.id);
        let value = if let Type::Mutex(inner) = self.ap.type_info.expr_type(mutex.id)
            && self.ap.has_shared(inner)
        {
            self.loc_can_store
                .insert(handle.clone(), self.ap.can_store_shared(inner));
            AbsVal::single(handle)
        } else {
            AbsVal::default()
        };
        self.lock_origins.insert(mutex.id, origins);
        let vid = self.next_var;
        self.lock_slots.insert(vid, mutex.id);
        self.bind_new(env, binding, value);
        vid
    }

    fn end_lock(&mut self, mutex: &Expr, vid: usize) {
        self.lock_origins.remove(&mutex.id);
        self.lock_slots.remove(&vid);
    }

    fn record_place_write(&mut self, place: &Expr, env: &Env<'a>, pre_root: Option<&AbsVal>) {
        match &place.kind {
            ExprKind::Var(name) => self.record_slot_write(name, env),
            ExprKind::Field(base, _) => self.record_place_write(base, env, pre_root),
            ExprKind::Index(base, _) => {
                self.record_write(&self.eval_place_val(base, env));
                if let Some(root) = pre_root {
                    self.record_write(&self.eval_place_val_with_root(base, root));
                }
            }
            _ => {}
        }
    }

    fn record_exit_mut_params(&mut self, env: &Env<'a>) {
        if self.emit_diags || self.exit_mut_params.is_empty() {
            return;
        }
        for (idx, &is_mut) in self.param_is_mut.iter().enumerate() {
            if !is_mut {
                continue;
            }
            if let Some(val) = env.values.get(idx) {
                if !val.is_empty() {
                    match &mut self.exit_mut_params[idx] {
                        Some(existing) => {
                            existing.join(val);
                        }
                        None => {
                            self.exit_mut_params[idx] = Some(val.clone());
                        }
                    }
                }
            }
        }
    }

    fn run_defer_entries(&mut self, entries: &[DeferEntry<'a>], env: &mut Env<'a>) {
        for entry in entries.iter().rev() {
            let saved_bindings = std::mem::replace(&mut env.bindings, entry.bindings.clone());
            let saved_undo = std::mem::take(&mut env.binding_undo);
            let _ = self.eval_scoped_block(entry.body, env);
            env.bindings = saved_bindings;
            env.binding_undo = saved_undo;
        }
    }

    fn unwind_defers_from(&mut self, min_depth: usize, env: &mut Env<'a>) {
        let len = self.defer_scopes.len();
        if min_depth >= len {
            return;
        }
        for idx in (min_depth..len).rev() {
            if self.defer_scopes[idx].is_empty() {
                continue;
            }
            let entries = self.defer_scopes[idx].clone();
            let tail = self.defer_scopes.split_off(idx);
            self.run_defer_entries(&entries, env);
            self.defer_scopes.extend(tail);
        }
    }

    fn has_active_defers(&self) -> bool {
        self.defer_scopes.iter().any(|s| !s.is_empty())
    }

    fn split_place_chain<'c>(expr: &'c Expr) -> Option<(&'c str, Vec<&'c str>, bool)> {
        let mut fields = Vec::new();
        let mut cur = expr;
        let mut has_index = false;
        loop {
            match &cur.kind {
                ExprKind::Var(name) => {
                    fields.reverse();
                    return Some((name.as_str(), fields, has_index));
                }
                ExprKind::Field(base, field) => {
                    if !has_index {
                        fields.push(field.as_str());
                    }
                    cur = base;
                }
                ExprKind::Index(base, _) => {
                    has_index = true;
                    fields.clear();
                    cur = base;
                }
                _ => return None,
            }
        }
    }

    fn eval_indexed_field_base(
        &mut self,
        expr: &'a Expr,
        env: &mut Env<'a>,
    ) -> (AbsVal, Option<(AbsVal, Vec<&'a str>)>) {
        match &expr.kind {
            ExprKind::Index(container, idx) => {
                let cval = self.eval_expr(container, env);
                let _ = self.eval_expr(idx, env);
                let ety = self.ap.type_info.expr_type(expr.id);
                let elem = self.project_index(&cval, ety);
                (elem, Some((cval, Vec::new())))
            }
            ExprKind::Field(inner, f) => {
                let (ival, indexed) = self.eval_indexed_field_base(inner, env);
                let ty = self.ap.type_info.expr_type(expr.id);
                let fval = if self.ap.has_shared(ty) {
                    ival.project_field(f)
                } else {
                    AbsVal::default()
                };
                let updated = indexed.map(|(cval, mut path)| {
                    path.push(f.as_str());
                    (cval, path)
                });
                (fval, updated)
            }
            _ => (self.eval_expr(expr, env), None),
        }
    }

    fn eval_place_val(&self, expr: &Expr, env: &Env<'a>) -> AbsVal {
        match &expr.kind {
            ExprKind::Var(name) => Self::env_get(env, name),
            ExprKind::Field(base, field) => self.eval_place_val(base, env).project_field(field),
            ExprKind::Index(base, _) => {
                let bval = self.eval_place_val(base, env);
                let ety = self.ap.type_info.expr_type(expr.id);
                let mut out = self.project_index(&bval, ety);
                if out.is_empty() || !self.ap.has_shared(ety) {
                    out.join(&bval);
                }
                out
            }
            _ => AbsVal::default(),
        }
    }

    fn eval_place_val_with_root(&self, expr: &Expr, root_val: &AbsVal) -> AbsVal {
        match &expr.kind {
            ExprKind::Var(_) => root_val.clone(),
            ExprKind::Field(base, field) => self
                .eval_place_val_with_root(base, root_val)
                .project_field(field),
            ExprKind::Index(base, _) => {
                let bval = self.eval_place_val_with_root(base, root_val);
                let ety = self.ap.type_info.expr_type(expr.id);
                let mut out = self.project_index(&bval, ety);
                if out.is_empty() || !self.ap.has_shared(ety) {
                    out.join(&bval);
                }
                out
            }
            _ => AbsVal::default(),
        }
    }

    fn mut_arg_keys_from_root(&self, expr: &Expr, root_val: &AbsVal) -> HashSet<AliasKey> {
        let mut keys = HashSet::new();
        if root_val.is_empty() {
            return keys;
        }
        let mut cur = expr;
        while let ExprKind::Field(base, _) = &cur.kind {
            cur = base;
        }
        let container_val = if let ExprKind::Index(container, _) = &cur.kind {
            self.eval_place_val_with_root(container, root_val)
        } else {
            AbsVal::default()
        };
        if !container_val.is_empty() {
            for loc in container_val.all_locs() {
                keys.insert(AliasKey::Loc(loc));
            }
        }
        let ety = self.ap.type_info.expr_type(expr.id);
        if !self.ap.has_shared(ety) && !container_val.is_empty() {
            return keys;
        }
        let place_val = self.eval_place_val_with_root(expr, root_val);
        for loc in self.expand_val_locs(&place_val) {
            keys.insert(AliasKey::Loc(loc));
        }
        keys
    }

    fn eval_indexed_field_post<'c>(
        &self,
        expr: &'c Expr,
        env: &Env<'a>,
    ) -> Option<(AbsVal, Vec<&'c str>)> {
        match &expr.kind {
            ExprKind::Index(container, _) => {
                Some((self.eval_place_val(container, env), Vec::new()))
            }
            ExprKind::Field(inner, f) => {
                let (cval, mut path) = self.eval_indexed_field_post(inner, env)?;
                path.push(f.as_str());
                Some((cval, path))
            }
            _ => None,
        }
    }

    fn eval_indexed_scalar_container(&self, expr: &Expr, env: &Env<'a>) -> AbsVal {
        let mut cur = expr;
        while let ExprKind::Field(base, _) = &cur.kind {
            cur = base;
        }
        if let ExprKind::Index(container, _) = &cur.kind {
            return self.eval_place_val(container, env);
        }
        AbsVal::default()
    }

    fn mut_arg_keys(&self, expr: &Expr, env: &Env<'a>) -> HashSet<AliasKey> {
        let mut keys = HashSet::new();
        if let Some(root) = root_var_name(expr) {
            if let Some(&slot) = env.bindings.get(root) {
                keys.insert(AliasKey::Var(env.var_ids[slot]));
            }
        }
        let container_val = self.eval_indexed_scalar_container(expr, env);
        if !container_val.is_empty() {
            for loc in container_val.all_locs() {
                keys.insert(AliasKey::Loc(loc));
            }
        }
        let ety = self.ap.type_info.expr_type(expr.id);
        if !self.ap.has_shared(ety) && !container_val.is_empty() {
            return keys;
        }
        let place_val = self.eval_place_val(expr, env);
        for loc in self.expand_val_locs(&place_val) {
            keys.insert(AliasKey::Loc(loc));
        }
        keys
    }

    fn read_arg_keys(&self, expr: &Expr, arg_val: &AbsVal, env: &Env<'a>) -> HashSet<AliasKey> {
        let ety = self.ap.type_info.expr_type(expr.id);
        if !self.ap.has_shared(ety) {
            return HashSet::new();
        }
        let mut combined = arg_val.clone();
        if root_var_name(expr).is_some() {
            combined.join(&self.eval_place_val(expr, env));
        }
        let mut keys: HashSet<AliasKey> = self
            .expand_val_locs(&combined)
            .into_iter()
            .map(AliasKey::Loc)
            .collect();
        if !keys.is_empty() {
            if let Some(root) = root_var_name(expr) {
                if !matches!(expr.kind, ExprKind::Field(..)) {
                    if let Some(&slot) = env.bindings.get(root) {
                        keys.insert(AliasKey::Var(env.var_ids[slot]));
                    }
                }
            }
        }
        keys
    }

    fn exclusive_overlap(&self, a: &HashSet<Loc>, b: &HashSet<Loc>) -> bool {
        fn backing(loc: &Loc) -> &Loc {
            match loc {
                Loc::View(owner) => owner,
                _ => loc,
            }
        }

        a.iter().any(|left| {
            b.iter().any(|right| match (backing(left), backing(right)) {
                (Loc::SharedParam, _) | (_, Loc::SharedParam) => false,
                (Loc::Param(i, _), Loc::Param(j, _)) => {
                    i == j || (!self.exclusive.contains(i) && !self.exclusive.contains(j))
                }
                (Loc::Lock(_), Loc::Param(..) | Loc::Lock(_))
                | (Loc::Param(..), Loc::Lock(_)) => true,
                (l, r) => l == r,
            })
        })
    }

    fn check_call_aliases(
        &mut self,
        callee_target: &str,
        params: &[Param],
        actual_exprs: &[(&Expr, bool)],
        actual_vals: &[AbsVal],
        pre_mut_keys: &[HashSet<AliasKey>],
        pre_mut_roots: &[AbsVal],
        env: &Env<'a>,
    ) {
        if !self.emit_diags {
            return;
        }
        if params.iter().any(|param| {
            param.access == ParamAccess::NoaliasReadonly || param.access == ParamAccess::NoaliasMut
        }) {
            let locations: Vec<_> = actual_exprs
                .iter()
                .zip(actual_vals)
                .enumerate()
                .map(|(index, ((expr, _), val))| {
                    let mut locations = self.expand_val_locs(val);
                    if params.get(index).is_some_and(|p| p.is_mut) {
                        locations.extend(self.expand_val_locs(&self.eval_place_val(expr, env)));
                        if let Some(root) = pre_mut_roots.get(index) {
                            locations.extend(
                                self.expand_val_locs(&self.eval_place_val_with_root(expr, root)),
                            );
                        }
                    }
                    locations
                })
                .collect();
            for (i, param) in params.iter().enumerate() {
                if param.access != ParamAccess::NoaliasReadonly
                    && param.access != ParamAccess::NoaliasMut
                {
                    continue;
                }
                let Some(locs) = locations.get(i) else {
                    continue;
                };
                if locations
                    .iter()
                    .enumerate()
                    .any(|(j, other)| j != i && self.exclusive_overlap(locs, other))
                {
                    let callee_display = self.ap.display_name(callee_target);
                    err(
                        self.diags,
                        "noalias_overlap",
                        actual_exprs[i].0.line,
                        self.func_label,
                        format!(
                            "pass disjoint storage to `{}` and the other arguments of `{callee_display}`",
                            param.name
                        ),
                    );
                    return;
                }
            }
        }
        if !params.iter().any(|p| p.is_mut) {
            return;
        }
        let mut mut_roots: HashSet<AliasKey> = HashSet::new();
        let mut mut_alias_roots: HashSet<AliasKey> = HashSet::new();
        let mut read_alias_roots: HashSet<AliasKey> = HashSet::new();
        for (i, &(expr, _is_mut_call)) in actual_exprs.iter().enumerate() {
            let Some(param) = params.get(i) else {
                continue;
            };
            if param.is_mut {
                let mut keys = self.mut_arg_keys(expr, env);
                if let Some(pre) = pre_mut_keys.get(i) {
                    keys.extend(pre.iter().cloned());
                }
                if let Some(pre_root) = pre_mut_roots.get(i) {
                    keys.extend(self.mut_arg_keys_from_root(expr, pre_root));
                }
                let aliasable = self.ap.has_shared(&param.ty) || indexed_storage(expr);
                let root = root_var_name(expr).unwrap_or("value");
                if keys_overlap(&mut_roots, &keys) {
                    let callee_display = self.ap.display_name(callee_target);
                    err(
                        self.diags,
                        "mut_alias",
                        expr.line,
                        self.func_label,
                        format!(
                            "cannot pass `{root}` to multiple `mut` parameters of `{callee_display}` simultaneously (including through an alias)"
                        ),
                    );
                } else if aliasable && keys_overlap(&read_alias_roots, &keys) {
                    let callee_display = self.ap.display_name(callee_target);
                    err(
                        self.diags,
                        "mut_alias",
                        expr.line,
                        self.func_label,
                        format!(
                            "cannot pass `{root}` to `mut` parameter `{}` of `{callee_display}` while also reading it in another argument",
                            param.name
                        ),
                    );
                }
                mut_roots.extend(keys.iter().cloned());
                if aliasable {
                    mut_alias_roots.extend(keys);
                }
            } else {
                let keys = self.read_arg_keys(expr, &actual_vals[i], env);
                if keys_overlap(&mut_alias_roots, &keys) {
                    let callee_display = self.ap.display_name(callee_target);
                    let name = root_var_name(expr)
                        .map_or("an argument".into(), |r| format!("`{r}`"));
                    err(
                        self.diags,
                        "mut_alias",
                        expr.line,
                        self.func_label,
                        format!(
                            "cannot pass {name} to `{callee_display}` while it is also borrowed mutably"
                        ),
                    );
                }
                read_alias_roots.extend(keys);
            }
        }
    }

    fn subst_loc(
        &mut self,
        loc: &Loc,
        arg_vals: &[AbsVal],
        call_tag: Option<usize>,
        summary: &FuncSummary,
    ) -> AbsVal {
        match loc {
            Loc::Param(i, path) => {
                let mut cur = arg_vals.get(*i).cloned().unwrap_or_default();
                for seg in path.as_slice() {
                    cur = match seg {
                        PathSeg::Field(f) => cur.project_field(f),
                        PathSeg::Elem => self.project_index(&cur, &Type::Unknown),
                        PathSeg::Variant(v, idx) => cur.project_variant(v, *idx),
                        PathSeg::Any => {
                            let mut out_locs = LocSet::Empty;
                            for l in self.expand_val_locs(&cur) {
                                if matches!(l, Loc::Param(..)) {
                                    out_locs.insert(append_param_seg(&l, PathSeg::Any));
                                } else {
                                    out_locs.insert(l);
                                }
                            }
                            AbsVal {
                                locs: out_locs,
                                fields: None,
                            }
                        }
                    };
                }
                cur
            }
            Loc::Fresh(chain) => {
                let cf = Loc::Fresh(chain.extend(call_tag));
                let cs = summary.fresh_can_store.get(chain).copied().unwrap_or(true);
                self.loc_can_store.insert(cf.clone(), cs);
                AbsVal::single(cf)
            }
            Loc::Lock(id) => {
                let cf = Loc::Fresh(FreshChain::two(0, *id).extend(call_tag));
                self.loc_can_store.insert(cf.clone(), true);
                AbsVal::single(cf)
            }
            Loc::View(owner) => {
                let owners = self
                    .subst_loc(owner, arg_vals, call_tag, summary)
                    .all_locs();
                let mut locs = LocSet::Empty;
                for loc in owners {
                    locs.insert(Loc::View(Arc::new(loc)));
                }
                AbsVal { locs, fields: None }
            }
            Loc::StringView => AbsVal::single(Loc::StringView),
            Loc::SharedParam => {
                let cf = Loc::Fresh(FreshChain::one(0).extend(call_tag));
                self.loc_can_store.insert(cf.clone(), true);
                AbsVal::single(cf)
            }
        }
    }

    fn subst_val(
        &mut self,
        val: &AbsVal,
        arg_vals: &[AbsVal],
        call_tag: Option<usize>,
        summary: &FuncSummary,
    ) -> AbsVal {
        if val.is_empty() {
            return AbsVal::default();
        }
        let mut out = AbsVal::default();
        for loc in val.locs.iter() {
            let sub = self.subst_loc(loc, arg_vals, call_tag, summary);
            out.join(&sub);
        }
        if let Some(fields) = val.fields.as_deref() {
            for (k, v) in fields {
                let sub = self.subst_val(v, arg_vals, call_tag, summary);
                if !sub.is_empty() {
                    out.fields_mut().entry(k.clone()).or_default().join(&sub);
                }
            }
        }
        out.cap_depth(MAX_VAL_DEPTH);
        out
    }

    fn write_mut_rebind(
        &mut self,
        expr: &Expr,
        new_val: &AbsVal,
        strong: bool,
        pre_root: &AbsVal,
        env: &mut Env<'a>,
    ) {
        if new_val.is_empty() {
            return;
        }
        if let Some((root, path, has_index)) = Self::split_place_chain(expr) {
            if has_index {
                let base_val = Self::env_get(env, root);
                self.store_into_reachable(&base_val, new_val);
                if !pre_root.is_empty() {
                    self.store_into_reachable(pre_root, new_val);
                }
            } else if let Some(st) = Self::env_get_mut(env, root) {
                if strong {
                    st.set_field_path(&path, new_val.clone());
                } else {
                    st.join_field_path(&path, new_val);
                }
            }
        }
    }

    fn apply_resolved_call(
        &mut self,
        call_id: usize,
        target: &str,
        entry_opt: Option<&'b FuncEntry<'a>>,
        actual_exprs: &[(&Expr, bool)],
        actual_vals: &[AbsVal],
        pre_mut_keys: &[HashSet<AliasKey>],
        pre_mut_roots: &[AbsVal],
        ret_ty: &Type,
        env: &mut Env<'a>,
    ) -> AbsVal {
        let Some(entry) = entry_opt.or_else(|| self.ap.funcs.get(target)) else {
            return self.alloc_fresh(call_id, ret_ty);
        };
        let callee = entry.def;
        if self.emit_diags {
            self.check_call_aliases(
                target,
                &callee.params,
                actual_exprs,
                actual_vals,
                pre_mut_keys,
                pre_mut_roots,
                env,
            );
        }

        let has_mut_arg = actual_exprs
            .iter()
            .enumerate()
            .any(|(i, &(_, is_mut_call))| {
                is_mut_call || callee.params.get(i).is_some_and(|p| p.is_mut)
            });
        let mut owned_call_vals: Vec<AbsVal>;
        let call_vals: &[AbsVal] = if has_mut_arg {
            owned_call_vals = actual_vals.to_vec();
            for (i, &(expr, is_mut_call)) in actual_exprs.iter().enumerate() {
                if callee.params.get(i).is_some_and(|p| p.is_mut) || is_mut_call {
                    if let Some(slot) = owned_call_vals.get_mut(i) {
                        if !self.readonly.is_empty()
                            && self.readonly_origin(slot.locs.iter().cloned())
                        {
                            self.readonly_error(
                                "readonly_mutation",
                                "cannot pass readonly storage as a mutable argument",
                            );
                        }
                        slot.join(&self.eval_place_val(expr, env));
                        if let Some(pre_root) = pre_mut_roots.get(i) {
                            if !pre_root.is_empty() {
                                slot.join(&self.eval_place_val_with_root(expr, pre_root));
                            }
                        }
                    }
                }
            }
            &owned_call_vals
        } else {
            actual_vals
        };

        if !self.frozen.is_empty() {
            for (i, (expr, pass_mut)) in actual_exprs.iter().enumerate() {
                if *pass_mut
                    || callee
                        .params
                        .get(i)
                        .is_some_and(|param| param.is_mut || param.is_move)
                {
                    let mut keys = self.mut_arg_keys(expr, env);
                    if let Some(pre) = pre_mut_keys.get(i) {
                        keys.extend(pre.iter().cloned());
                    }
                    self.reject_frozen(&keys);
                }
            }
        }

        if callee.extern_c.is_some() {
            let mut combined = AbsVal::default();
            for v in call_vals {
                self.publish(v);
                combined.join(v);
            }
            let fresh = self.alloc_fresh(call_id, ret_ty);
            combined.join(&fresh);
            for (i, (expr, _)) in actual_exprs.iter().enumerate() {
                if callee.params.get(i).is_some_and(|p| p.is_mut) {
                    let pre_root = pre_mut_roots.get(i).cloned().unwrap_or_default();
                    self.write_mut_rebind(expr, &combined, false, &pre_root, env);
                }
            }
            return if self.ap.has_shared(ret_ty) {
                combined
            } else {
                AbsVal::default()
            };
        }

        let summary: &'b FuncSummary = entry
            .func_id
            .map(|fid| &self.summaries[fid])
            .unwrap_or(&self.ap.empty_summary);
        let call_tag = if entry.func_id.is_some_and(|fid| self.ap.single_call[fid]) {
            None
        } else {
            Some(call_id)
        };

        if !summary.param_stores.is_empty() || !summary.fresh_stores.is_empty() {
            loop {
                let heap_before = self.heap_version;
                for (param_loc, sval) in &summary.param_stores {
                    let target_val = self.subst_loc(param_loc, call_vals, call_tag, summary);
                    let incoming = self.subst_val(sval, call_vals, call_tag, summary);
                    self.store_into_reachable(&target_val, &incoming);
                }
                for (slot, sval) in &summary.fresh_stores {
                    let cf = Loc::Fresh(slot.extend(call_tag));
                    let cs = summary.fresh_can_store.get(slot).copied().unwrap_or(true);
                    self.loc_can_store.insert(cf.clone(), cs);
                    let incoming = self.subst_val(sval, call_vals, call_tag, summary);
                    if !incoming.is_empty() {
                        self.join_heap_edge(cf, &incoming);
                    }
                }
                if self.heap_version == heap_before {
                    break;
                }
            }
        }

        if !summary.published.is_empty() {
            let published = self.subst_val(&summary.published, call_vals, call_tag, summary);
            if !published.is_empty() {
                self.publish(&published);
            }
        }

        if !summary.writes.is_empty() {
            let checked_readers: Vec<_> = if self.emit_diags {
                callee
                    .params
                    .iter()
                    .zip(call_vals)
                    .filter(|(p, _)| {
                        matches!(p.access, ParamAccess::Readonly | ParamAccess::NoaliasReadonly)
                    })
                    .map(|(_, v)| self.expand_val_locs(v))
                    .collect()
            } else {
                Vec::new()
            };
            for loc in summary.writes.iter() {
                let target = self.subst_loc(loc, call_vals, call_tag, summary);
                if !checked_readers.is_empty() {
                    let target_locs = target.all_locs();
                    if checked_readers
                        .iter()
                        .any(|reader| self.exclusive_overlap(reader, &target_locs))
                    {
                        self.readonly_error(
                            "readonly_mutation",
                            "the call can mutate storage also passed as a readonly argument",
                        );
                    }
                }
                self.record_write(&target);
            }
        }

        for index in &summary.mut_places {
            if let Some((expr, _)) = actual_exprs.get(*index) {
                self.record_place_write(expr, env, pre_mut_roots.get(*index));
            }
        }

        for (i, opt_rebind) in summary.mut_rebind.iter().enumerate() {
            if let (Some(rebind_val), Some((expr, _))) = (opt_rebind, actual_exprs.get(i)) {
                let new_val = self.subst_val(rebind_val, call_vals, call_tag, summary);
                if root_var_name(expr).is_some_and(|name| self.is_mut_param_slot(name, env)) {
                    self.check_escape(&new_val);
                }
                let strong = summary.is_strong_rebind(i);
                let pre_root = pre_mut_roots.get(i).cloned().unwrap_or_default();
                self.write_mut_rebind(expr, &new_val, strong, &pre_root, env);
            }
        }

        if !self.ap.has_shared(ret_ty) {
            return AbsVal::default();
        }
        let mut ret = self.subst_val(&summary.ret, call_vals, call_tag, summary);
        if ret.is_empty() {
            ret = self.alloc_fresh(call_id, ret_ty);
        }
        ret
    }

    fn alloc_fresh(&mut self, expr_id: usize, ty: &Type) -> AbsVal {
        if !self.ap.has_shared(ty) {
            return AbsVal::default();
        }
        let loc = Loc::Fresh(FreshChain::two(1, expr_id));
        self.loc_can_store
            .insert(loc.clone(), self.ap.can_store_shared(ty));
        AbsVal::single(loc)
    }

    fn eval_callback(&mut self, cb: &'a Expr, elem_val: &AbsVal, env: &mut Env<'a>) -> AbsVal {
        match &cb.kind {
            ExprKind::Lambda(params, body) => {
                let outer_len = env.values.len();
                let diag_start = self.diags.len();
                let saved_defers = std::mem::take(&mut self.defer_scopes);
                let val_mark = env.begin_branch(outer_len);
                let heap_before = self.heap_version;
                let undo_mark = env.binding_undo.len();
                if let Some(p0) = params.first() {
                    self.bind_new(env, p0.as_str(), elem_val.clone());
                }
                for p in params.iter().skip(1) {
                    self.bind_new(env, p.as_str(), AbsVal::default());
                }
                let mut ret = self.eval_expr(body, env);
                env.undo_to(undo_mark, outer_len);
                let changes = env.take_branch_changes_map(val_mark, outer_len);
                let mut changed = self.heap_version != heap_before;
                let mut head_overrides: FastMap<usize, AbsVal> = FastMap::default();
                if !changes.is_empty() {
                    for (slot, val) in changes {
                        let mut joined = env.values[slot].clone();
                        if joined.join(&val) {
                            head_overrides.insert(slot, joined);
                            changed = true;
                        }
                    }
                }
                if changed {
                    self.diags.truncate(diag_start);
                    loop {
                        let heap_before = self.heap_version;
                        for (&slot, val) in &head_overrides {
                            env.set_slot(slot, val.clone());
                        }
                        let undo_mark = env.binding_undo.len();
                        if let Some(p0) = params.first() {
                            self.bind_new(env, p0.as_str(), elem_val.clone());
                        }
                        for p in params.iter().skip(1) {
                            self.bind_new(env, p.as_str(), AbsVal::default());
                        }
                        ret = self.eval_expr(body, env);
                        env.undo_to(undo_mark, outer_len);
                        let iter_changes = env.take_branch_changes_map(val_mark, outer_len);
                        let mut iter_changed = self.heap_version != heap_before;
                        for (slot, val) in iter_changes {
                            match head_overrides.entry(slot) {
                                Entry::Occupied(mut e) => {
                                    if e.get_mut().join(&val) {
                                        iter_changed = true;
                                    }
                                }
                                Entry::Vacant(e) => {
                                    let mut joined = env.values[slot].clone();
                                    if joined.join(&val) {
                                        e.insert(joined);
                                        iter_changed = true;
                                    }
                                }
                            }
                        }
                        if !iter_changed {
                            break;
                        }
                        self.diags.truncate(diag_start);
                    }
                }
                env.end_branch();
                self.defer_scopes = saved_defers;
                for (slot, val) in head_overrides {
                    env.join_slot(slot, &val);
                }
                ret
            }
            ExprKind::Var(_) => {
                if has_call_target_bit(&self.ap.call_target_bits, cb.id) {
                    if let Some(target) = self.ap.type_info.call_targets.get(&cb.id) {
                        let ret_ty = self.ap.type_info.expr_type(cb.id);
                        let actual_exprs = [(cb, false)];
                        let actual_vals = [elem_val.clone()];
                        return self.apply_resolved_call(
                            cb.id,
                            target,
                            None,
                            &actual_exprs,
                            &actual_vals,
                            &[],
                            &[],
                            ret_ty,
                            env,
                        );
                    }
                }
                AbsVal::default()
            }
            _ => self.eval_expr(cb, env),
        }
    }

    fn bind_pattern(
        &mut self,
        pat: &'a Pattern,
        scrut_val: &AbsVal,
        scrut_ty: &Type,
        env: &mut Env<'a>,
    ) {
        let Pattern::Variant(_, variant, binds) = pat else {
            return;
        };
        let field_tys: Vec<Type> = match scrut_ty {
            Type::Option(inner) if variant == "Some" => vec![(**inner).clone()],
            Type::Result(ok, _) if variant == "Ok" => vec![(**ok).clone()],
            Type::Result(_, err) if variant == "Err" => vec![(**err).clone()],
            Type::Enum(ename) => self
                .ap
                .enums
                .get(ename.as_str())
                .and_then(|ed| ed.variants.iter().find(|v| v.name == *variant))
                .map(|v| v.fields.clone())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        for (idx, b) in binds.iter().enumerate() {
            if b == "_" {
                continue;
            }
            let fty_shared = field_tys.get(idx).is_none_or(|t| self.ap.has_shared(t));
            if !fty_shared {
                self.bind_new(env, b.as_str(), AbsVal::default());
                continue;
            }
            let bval = scrut_val.project_variant(variant, idx);
            self.bind_new(env, b.as_str(), bval);
        }
    }

    fn eval_method_call(
        &mut self,
        expr_id: usize,
        base: &'a Expr,
        method: &str,
        args: &'a [CallArg],
        ret_ty: &Type,
        env: &mut Env<'a>,
    ) -> AbsVal {
        if !self.ap.type_info.method_targets.is_empty()
            && let Some(mres) = self.ap.type_info.method_targets.get(&expr_id)
        {
            let callee_entry = self.ap.funcs.get(mres.func_name.as_str());
            let any_mut_param =
                callee_entry.is_some_and(|c| c.def.params.iter().any(|p| p.is_mut));
            let any_mut_arg = args.iter().any(|a| a.is_mut);
            let need_pre_roots = any_mut_param || any_mut_arg;
            let need_pre_keys = (self.emit_diags || !self.frozen.is_empty())
                && (need_pre_roots
                    || (!self.frozen.is_empty()
                        && callee_entry
                            .is_some_and(|c| c.def.params.iter().any(|p| p.is_move))));
            let cap = args.len() + usize::from(mres.has_self);
            let mut actual_exprs: Vec<(&Expr, bool)> = Vec::with_capacity(cap);
            let mut actual_vals: Vec<AbsVal> = Vec::with_capacity(cap);
            let mut pre_mut_keys: Vec<HashSet<AliasKey>> = if need_pre_keys {
                Vec::with_capacity(cap)
            } else {
                Vec::new()
            };
            let mut pre_mut_roots: Vec<AbsVal> = if need_pre_roots {
                Vec::with_capacity(cap)
            } else {
                Vec::new()
            };
            if mres.has_self {
                let mut keys = if need_pre_keys {
                    self.mut_arg_keys(base, env)
                } else {
                    HashSet::new()
                };
                if need_pre_roots {
                    let pre_root = Self::split_place_chain(base)
                        .map(|(root, _, _)| Self::env_get(env, root))
                        .unwrap_or_default();
                    pre_mut_roots.push(pre_root);
                }
                let bval = self.eval_expr(base, env);
                if need_pre_keys {
                    keys.extend(self.mut_arg_keys(base, env));
                    pre_mut_keys.push(keys);
                }
                actual_exprs.push((base, false));
                actual_vals.push(bval);
            }
            for (idx, a) in args.iter().enumerate() {
                let param_idx = idx + usize::from(mres.has_self);
                let arg_needs_key = need_pre_keys
                    && (a.is_mut
                        || (!self.frozen.is_empty()
                            && callee_entry.is_some_and(|c| {
                                c.def
                                    .params
                                    .get(param_idx)
                                    .is_some_and(|p| p.is_mut || p.is_move)
                            })));
                let mut keys = if arg_needs_key {
                    self.mut_arg_keys(&a.expr, env)
                } else {
                    HashSet::new()
                };
                if need_pre_roots {
                    let pre_root = if a.is_mut {
                        Self::split_place_chain(&a.expr)
                            .map(|(root, _, _)| Self::env_get(env, root))
                            .unwrap_or_default()
                    } else {
                        AbsVal::default()
                    };
                    pre_mut_roots.push(pre_root);
                }
                let aval = self.eval_expr(&a.expr, env);
                if need_pre_keys {
                    if arg_needs_key {
                        keys.extend(self.mut_arg_keys(&a.expr, env));
                    }
                    pre_mut_keys.push(keys);
                }
                actual_exprs.push((&a.expr, a.is_mut));
                actual_vals.push(aval);
            }
            return self.apply_resolved_call(
                expr_id,
                &mres.func_name,
                callee_entry,
                &actual_exprs,
                &actual_vals,
                &pre_mut_keys,
                &pre_mut_roots,
                ret_ty,
                env,
            );
        }

        if let ExprKind::Var(ename) = &base.kind {
            if ename == "arena" && matches!(method, "slice" | "alloc") {
                let mut arg_vals = Vec::with_capacity(args.len());
                for a in args {
                    arg_vals.push(self.eval_expr(&a.expr, env));
                }
                let own = self.alloc_fresh(expr_id, ret_ty);
                if let Some(init_val) = arg_vals.get(1) {
                    self.store_into_direct(&own, init_val);
                }
                return own;
            }
        }

        if !self.ap.enums.is_empty() {
            if let ExprKind::Var(ename) | ExprKind::TypeRef(ename, _) = &base.kind {
                if self.ap.enums.contains_key(ename.as_str()) {
                    let mut out = AbsVal::default();
                    for (idx, a) in args.iter().enumerate() {
                        let aval = self.eval_expr(&a.expr, env);
                        if !aval.is_empty() {
                            out.fields_mut()
                                .insert(format!("__v:{method}:{idx}"), aval);
                        }
                    }
                    out.cap_depth(MAX_VAL_DEPTH);
                    return out;
                }
            }
        }

        let bval = self.eval_expr(base, env);
        let bty = self.ap.type_info.expr_type(base.id);

        if matches!(method, "map" | "filter" | "any") && args.len() == 1 {
            let elem_ty = self.ap.elem_type_of(bty).unwrap_or(&Type::Unknown);
            let elem_val = self.project_index(&bval, elem_ty);
            let cb_ret = self.eval_callback(&args[0].expr, &elem_val, env);
            if method == "map" {
                let own = self.alloc_fresh(expr_id, ret_ty);
                self.store_into_direct(&own, &cb_ret);
                return own;
            }
            if method == "filter" {
                let own = self.alloc_fresh(expr_id, ret_ty);
                self.store_into_direct(&own, &elem_val);
                return own;
            }
            return AbsVal::default();
        }

        if method == "unwrap_or_else" && args.len() == 1 {
            let mut out = bval.project_variant(
                if matches!(bty, Type::Result(..)) {
                    "Ok"
                } else {
                    "Some"
                },
                0,
            );
            let cb_ret = self.eval_callback(&args[0].expr, &AbsVal::default(), env);
            out.join(&cb_ret);
            return if self.ap.has_shared(ret_ty) {
                out
            } else {
                AbsVal::default()
            };
        }

        let mut stack_args = [const { AbsVal::empty() }; 4];
        let mut heap_args: Vec<AbsVal> = Vec::new();
        let arg_vals: &[AbsVal] = if args.len() <= stack_args.len() {
            for (dst, a) in stack_args.iter_mut().zip(args.iter()) {
                *dst = self.eval_expr(&a.expr, env);
            }
            &stack_args[..args.len()]
        } else {
            heap_args.reserve(args.len());
            for a in args {
                heap_args.push(self.eval_expr(&a.expr, env));
            }
            &heap_args
        };

        if bty.is_view() {
            return match method {
                "slice" => bval,
                "utf8" => bval.wrap("Some"),
                "split_once" => {
                    let fields = HashMap::from([("0".into(), bval.clone()), ("1".into(), bval)]);
                    AbsVal {
                        locs: LocSet::Empty,
                        fields: Some(Box::new(fields)),
                    }
                    .wrap("Some")
                }
                "to_owned" => self.alloc_fresh(expr_id, ret_ty),
                _ => AbsVal::default(),
            };
        }

        let mutates = match bty {
            Type::Map(..) => matches!(method, "set" | "insert" | "add" | "remove" | "reserve"),
            Type::List(_) => matches!(method, "push" | "pop" | "extend" | "sort" | "sort_by"),
            Type::Set(_) => matches!(method, "insert" | "remove"),
            Type::Pool(_) => matches!(method, "insert" | "set" | "remove"),
            Type::Table(_) => method == "add",
            Type::StrBuf => matches!(method, "push" | "push_i64" | "push_byte"),
            _ => false,
        };
        if mutates {
            self.record_write(&bval);
        }

        match method {
            "push" | "add" | "insert" => {
                let value_index = usize::from(method == "insert" && matches!(bty, Type::Map(..)));
                if let Some(v) = arg_vals.get(value_index) {
                    if self.ap.can_store_shared(bty) {
                        self.store_into_direct(&bval, v);
                    }
                }
                AbsVal::default()
            }
            "set" => {
                if let Some(v) = arg_vals.get(1) {
                    if self.ap.can_store_shared(bty) {
                        self.store_into_direct(&bval, v);
                    }
                }
                AbsVal::default()
            }
            "extend" => {
                if let Some(other) = arg_vals.first() {
                    if let Some(elem_ty) = self.ap.elem_type_of(bty) {
                        if self.ap.has_shared(elem_ty) {
                            let elems = self.project_index(other, elem_ty);
                            self.store_into_direct(&bval, &elems);
                        }
                    }
                }
                AbsVal::default()
            }
            "copy" => {
                let own = self.alloc_fresh(expr_id, ret_ty);
                if let Some(elem_ty) = self.ap.elem_type_of(bty) {
                    if self.ap.has_shared(elem_ty) {
                        let elems = self.project_index(&bval, elem_ty);
                        self.store_into_direct(&own, &elems);
                    }
                }
                own
            }
            "get" | "remove" | "pop" => {
                if let Type::Option(inner) = ret_ty {
                    self.project_index(&bval, inner).wrap("Some")
                } else {
                    self.project_index(&bval, ret_ty)
                }
            }
            "values" => {
                let own = self.alloc_fresh(expr_id, ret_ty);
                if let Some(elem_ty) = self.ap.elem_type_of(bty) {
                    if self.ap.has_shared(elem_ty) {
                        let elems = self.project_index(&bval, elem_ty);
                        self.store_into_direct(&own, &elems);
                    }
                }
                own
            }
            "unwrap" | "unwrap_or" => {
                let mut out = bval.project_variant(
                    if matches!(bty, Type::Result(..)) {
                        "Ok"
                    } else {
                        "Some"
                    },
                    0,
                );
                for v in arg_vals {
                    out.join(v);
                }
                if self.ap.has_shared(ret_ty) {
                    out
                } else {
                    AbsVal::default()
                }
            }
            _ => {
                if self.ap.has_shared(ret_ty) {
                    self.alloc_fresh(expr_id, ret_ty)
                } else {
                    AbsVal::default()
                }
            }
        }
    }

    fn eval_free_call(
        &mut self,
        expr_id: usize,
        fname: &str,
        args: &[(&'a Expr, bool)],
        ret_ty: &Type,
        env: &mut Env<'a>,
    ) -> AbsVal {
        if has_call_target_bit(&self.ap.call_target_bits, expr_id)
            && let Some(target) = self.ap.type_info.call_targets.get(&expr_id)
        {
            let callee_entry = self.ap.funcs.get(target.as_str());
            let any_mut_param =
                callee_entry.is_some_and(|c| c.def.params.iter().any(|p| p.is_mut));
            let any_mut_arg = args.iter().any(|&(_, is_mut)| is_mut);
            let need_pre_roots = any_mut_param || any_mut_arg;
            let need_pre_keys = (self.emit_diags || !self.frozen.is_empty())
                && (need_pre_roots
                    || (!self.frozen.is_empty()
                        && callee_entry
                            .is_some_and(|c| c.def.params.iter().any(|p| p.is_move))));
            let mut stack_vals = [const { AbsVal::empty() }; 8];
            let mut heap_vals: Vec<AbsVal> = if args.len() > stack_vals.len() {
                Vec::with_capacity(args.len())
            } else {
                Vec::new()
            };
            let mut pre_mut_keys: Vec<HashSet<AliasKey>> = if need_pre_keys {
                Vec::with_capacity(args.len())
            } else {
                Vec::new()
            };
            let mut pre_mut_roots: Vec<AbsVal> = if need_pre_roots {
                Vec::with_capacity(args.len())
            } else {
                Vec::new()
            };
            for (idx, &(arg_expr, is_mut)) in args.iter().enumerate() {
                let arg_needs_key = need_pre_keys
                    && (is_mut
                        || (!self.frozen.is_empty()
                            && callee_entry.is_some_and(|c| {
                                c.def
                                    .params
                                    .get(idx)
                                    .is_some_and(|p| p.is_mut || p.is_move)
                            })));
                let mut keys = if arg_needs_key {
                    self.mut_arg_keys(arg_expr, env)
                } else {
                    HashSet::new()
                };
                if need_pre_roots {
                    let pre_root = if is_mut {
                        Self::split_place_chain(arg_expr)
                            .map(|(root, _, _)| Self::env_get(env, root))
                            .unwrap_or_default()
                    } else {
                        AbsVal::default()
                    };
                    pre_mut_roots.push(pre_root);
                }
                let aval = self.eval_expr(arg_expr, env);
                if need_pre_keys {
                    if arg_needs_key {
                        keys.extend(self.mut_arg_keys(arg_expr, env));
                    }
                    pre_mut_keys.push(keys);
                }
                if args.len() <= stack_vals.len() {
                    stack_vals[idx] = aval;
                } else {
                    heap_vals.push(aval);
                }
            }
            let actual_vals: &[AbsVal] = if args.len() <= stack_vals.len() {
                &stack_vals[..args.len()]
            } else {
                &heap_vals
            };
            return self.apply_resolved_call(
                expr_id,
                target,
                callee_entry,
                args,
                actual_vals,
                &pre_mut_keys,
                &pre_mut_roots,
                ret_ty,
                env,
            );
        }

        if matches!(fname, "map" | "filter" | "any" | "parallel_map" | "parallel_sum")
            && args.len() == 2
        {
            let lval = self.eval_expr(args[0].0, env);
            let lty = self.ap.type_info.expr_type(args[0].0.id);
            let elem_ty = self.ap.elem_type_of(lty).unwrap_or(&Type::Unknown);
            let elem_val = self.project_index(&lval, elem_ty);
            let cb_ret = self.eval_callback(args[1].0, &elem_val, env);
            if matches!(fname, "map" | "parallel_map") {
                let own = self.alloc_fresh(expr_id, ret_ty);
                self.store_into_direct(&own, &cb_ret);
                return own;
            }
            if fname == "filter" {
                let own = self.alloc_fresh(expr_id, ret_ty);
                self.store_into_direct(&own, &elem_val);
                return own;
            }
            return AbsVal::default();
        }

        if fname == "parallel_map_with" && args.len() == 3 {
            let lval = self.eval_expr(args[0].0, env);
            let lty = self.ap.type_info.expr_type(args[0].0.id);
            let elem_ty = self.ap.elem_type_of(lty).unwrap_or(&Type::Unknown);
            let elem_val = self.project_index(&lval, elem_ty);
            let _ = self.eval_expr(args[1].0, env);
            let cb_ret = self.eval_callback(args[2].0, &elem_val, env);
            let own = self.alloc_fresh(expr_id, ret_ty);
            self.store_into_direct(&own, &cb_ret);
            return own;
        }

        let mut arg_vals = Vec::with_capacity(args.len());
        for &(arg_expr, _) in args {
            arg_vals.push(self.eval_expr(arg_expr, env));
        }

        if matches!(fname, "bytes_view" | "str_view") {
            if self.emit_diags
                && let Some(&(arg_expr, _)) = args.first()
            {
                let mut keys = self.mut_arg_keys(arg_expr, env);
                if let Some(owner) = arg_vals.first() {
                    keys.extend(owner.all_locs().into_iter().map(AliasKey::Loc));
                }
                if !keys.is_empty() {
                    self.frozen.push(keys);
                }
            }
            return if fname == "bytes_view" {
                let mut locs = LocSet::Empty;
                if let Some(owner) = arg_vals.first() {
                    for loc in owner.all_locs() {
                        locs.insert(Loc::View(Arc::new(loc)));
                    }
                }
                AbsVal { locs, fields: None }
            } else {
                AbsVal::single(Loc::StringView)
            };
        }

        if fname == "map_add"
            && let Some(map) = arg_vals.first()
        {
            self.record_write(map);
            if let Some(value) = arg_vals.get(2) {
                self.store_into_direct(map, value);
            }
        }
        if fname == "send"
            && let Some(value) = arg_vals.get(1)
        {
            self.publish(value);
        }
        if fname == "mutex_new" {
            return self.alloc_fresh(expr_id, ret_ty);
        }

        if matches!(fname, "Some" | "Ok" | "Err") {
            return arg_vals.into_iter().next().unwrap_or_default().wrap(fname);
        }

        if self.ap.has_shared(ret_ty) {
            let mut out = self.alloc_fresh(expr_id, ret_ty);
            for v in arg_vals {
                out.join(&v);
            }
            out
        } else {
            AbsVal::default()
        }
    }

    fn eval_expr(&mut self, expr: &'a Expr, env: &mut Env<'a>) -> AbsVal {
        let prev_line = std::mem::replace(&mut self.line, expr.line);
        let result = self.eval_expr_inner(expr, env);
        self.line = prev_line;
        result
    }

    fn eval_expr_inner(&mut self, expr: &'a Expr, env: &mut Env<'a>) -> AbsVal {
        let ty = self.ap.type_info.expr_type(expr.id);
        match &expr.kind {
            ExprKind::Var(name) => Self::env_get(env, name),
            ExprKind::Field(base, field) => {
                let bval = self.eval_expr(base, env);
                if self.ap.has_shared(ty) {
                    bval.project_field(field)
                } else {
                    AbsVal::default()
                }
            }
            ExprKind::Index(base, idx) => {
                let bval = self.eval_expr(base, env);
                let _ = self.eval_expr(idx, env);
                self.project_index(&bval, ty)
            }
            ExprKind::Slice(base, s, e) => {
                let bval = self.eval_expr(base, env);
                if let Some(se) = s {
                    let _ = self.eval_expr(se, env);
                }
                if let Some(ee) = e {
                    let _ = self.eval_expr(ee, env);
                }
                if ty.is_view() {
                    return bval;
                }
                let own = self.alloc_fresh(expr.id, ty);
                let bty = self.ap.type_info.expr_type(base.id);
                if let Some(elem_ty) = self.ap.elem_type_of(bty) {
                    if self.ap.has_shared(elem_ty) {
                        let elems = self.project_index(&bval, elem_ty);
                        self.store_into_direct(&own, &elems);
                    }
                }
                own
            }
            ExprKind::ListLit(items, _) => {
                let own = self.alloc_fresh(expr.id, ty);
                let mut elem_join = AbsVal::default();
                for item in items {
                    let iv = self.eval_expr(item, env);
                    elem_join.join(&iv);
                }
                self.store_into_direct(&own, &elem_join);
                own
            }
            ExprKind::MapLit(entries) => {
                let own = self.alloc_fresh(expr.id, ty);
                let mut val_join = AbsVal::default();
                for (k, v) in entries {
                    let _ = self.eval_expr(k, env);
                    let vv = self.eval_expr(v, env);
                    val_join.join(&vv);
                }
                self.store_into_direct(&own, &val_join);
                own
            }
            ExprKind::TupleLit(items) => {
                let mut out = AbsVal::default();
                for (idx, item) in items.iter().enumerate() {
                    let iv = self.eval_expr(item, env);
                    if !iv.is_empty() {
                        out.fields_mut().insert(idx.to_string(), iv);
                    }
                }
                out.cap_depth(MAX_VAL_DEPTH);
                out
            }
            ExprKind::StructLit(_, _, fields) => {
                let mut out = AbsVal::default();
                for (fname, val) in fields {
                    let fv = self.eval_expr(val, env);
                    if !fv.is_empty() {
                        out.fields_mut().insert(fname.clone(), fv);
                    }
                }
                out.cap_depth(MAX_VAL_DEPTH);
                out
            }
            ExprKind::Try(inner) => {
                let v = self.eval_expr(inner, env);
                let inner_ty = self.ap.type_info.expr_type(inner.id);
                if let Type::Result(_, err_ty) = inner_ty {
                    if self.ap.has_shared(err_ty) {
                        let error = v.project_variant("Err", 0);
                        self.check_escape(&error);
                        if !self.emit_diags {
                            self.ret_val.join(&error.wrap("Err"));
                        }
                    }
                }
                if self.has_active_defers() {
                    let outer_len = env.values.len();
                    let val_mark = env.begin_branch(outer_len);
                    self.unwind_defers_from(0, env);
                    self.record_exit_mut_params(env);
                    env.rollback_branch(val_mark, outer_len);
                    env.end_branch();
                } else {
                    self.record_exit_mut_params(env);
                }
                if self.ap.has_shared(ty) {
                    v.project_variant(
                        if matches!(inner_ty, Type::Result(..)) {
                            "Ok"
                        } else {
                            "Some"
                        },
                        0,
                    )
                } else {
                    AbsVal::default()
                }
            }
            ExprKind::Old(inner) => {
                let v = self.eval_expr(inner, env);
                if self.ap.has_shared(ty) {
                    v
                } else {
                    AbsVal::default()
                }
            }
            ExprKind::Unary(_, inner) => {
                let _ = self.eval_expr(inner, env);
                AbsVal::default()
            }
            ExprKind::Binary(op, l, r) => {
                let _ = self.eval_expr(l, env);
                if matches!(op, BinOp::And | BinOp::Or) {
                    let outer_len = env.values.len();
                    let undo_mark = env.binding_undo.len();
                    let val_mark = env.begin_branch(outer_len);
                    let _ = self.eval_expr(r, env);
                    env.undo_to(undo_mark, outer_len);
                    let r_changes = env.take_branch_changes_map(val_mark, outer_len);
                    env.end_branch();
                    for (slot, val) in r_changes {
                        env.join_slot(slot, &val);
                    }
                } else {
                    let _ = self.eval_expr(r, env);
                }
                AbsVal::default()
            }
            ExprKind::Interp(parts) => {
                for p in parts {
                    if let InterpPart::Expr(e) = p {
                        let _ = self.eval_expr(e, env);
                    }
                }
                AbsVal::default()
            }
            ExprKind::If(c, t, e) => {
                let _ = self.eval_expr(c, env);
                let outer_len = env.values.len();
                let undo_mark = env.binding_undo.len();
                let borrow_mark = self.frozen.len();
                let val_mark = env.begin_branch(outer_len);
                let tv = self.eval_expr(t, env);
                self.frozen.truncate(borrow_mark);
                env.undo_to(undo_mark, outer_len);
                let then_changes = env.take_branch_changes_map(val_mark, outer_len);
                let (ev, else_changes) = if let Some(el) = e.as_deref() {
                    let ev = self.eval_expr(el, env);
                    self.frozen.truncate(borrow_mark);
                    env.undo_to(undo_mark, outer_len);
                    let ec = env.take_branch_changes_map(val_mark, outer_len);
                    (ev, ec)
                } else {
                    (AbsVal::default(), FastMap::default())
                };
                env.end_branch();
                env.commit_two_arms(then_changes, else_changes);
                let mut out = tv;
                out.join(&ev);
                if self.ap.has_shared(ty) {
                    out
                } else {
                    AbsVal::default()
                }
            }
            ExprKind::Match(scrut, arms) => {
                let sval = self.eval_expr(scrut, env);
                let sty = self.ap.type_info.expr_type(scrut.id);
                let outer_len = env.values.len();
                let val_mark = env.begin_branch(outer_len);
                let mut out = AbsVal::default();
                let mut fallthrough_count = 0usize;
                let mut arm_changes: Vec<FastMap<usize, AbsVal>> = Vec::new();
                for arm in arms {
                    let undo_mark = env.binding_undo.len();
                    let borrow_mark = self.frozen.len();
                    self.defer_scopes.push(Vec::new());
                    self.bind_pattern(&arm.pattern, &sval, sty, env);
                    let flow = self.eval_stmts(&arm.stmts, env);
                    let mut av = AbsVal::default();
                    if flow == Flow::Fallthrough {
                        if let Some(v) = &arm.value {
                            av = self.eval_expr(v, env);
                        }
                    }
                    let scope_defers = self.defer_scopes.pop().unwrap_or_default();
                    if flow == Flow::Fallthrough {
                        if !scope_defers.is_empty() {
                            self.run_defer_entries(&scope_defers, env);
                        }
                        out.join(&av);
                        fallthrough_count += 1;
                        env.undo_to(undo_mark, outer_len);
                        let changes = env.take_branch_changes_map(val_mark, outer_len);
                        if !changes.is_empty() {
                            arm_changes.push(changes);
                        }
                    } else {
                        env.undo_to(undo_mark, outer_len);
                        env.rollback_branch(val_mark, outer_len);
                    }
                    self.frozen.truncate(borrow_mark);
                }
                env.end_branch();
                env.commit_multi_arms(fallthrough_count, arm_changes);
                if self.ap.has_shared(ty) {
                    out
                } else {
                    AbsVal::default()
                }
            }
            ExprKind::Lock {
                mutex,
                binding,
                stmts,
                value,
                ..
            } => {
                let origins = self.eval_expr(mutex, env);
                let borrow_mark = self.frozen.len();
                let outer_len = env.values.len();
                let undo_mark = env.binding_undo.len();
                let val_mark = env.begin_branch(outer_len);
                let vid = self.bind_lock(mutex, binding, origins, env);
                self.defer_scopes.push(Vec::new());
                let flow = self.eval_stmts(stmts, env);
                let mut out = AbsVal::default();
                if flow == Flow::Fallthrough {
                    out = value
                        .as_deref()
                        .map(|e| self.eval_expr(e, env))
                        .unwrap_or_default();
                }
                let scope_defers = self.defer_scopes.pop().unwrap_or_default();
                if flow == Flow::Fallthrough {
                    if !scope_defers.is_empty() {
                        self.run_defer_entries(&scope_defers, env);
                    }
                    env.undo_to(undo_mark, outer_len);
                    let changes = env.take_branch_changes_map(val_mark, outer_len);
                    env.end_branch();
                    for (slot, val) in changes {
                        env.set_slot(slot, val);
                    }
                } else {
                    env.undo_to(undo_mark, outer_len);
                    env.rollback_branch(val_mark, outer_len);
                    env.end_branch();
                }
                self.frozen.truncate(borrow_mark);
                self.end_lock(mutex, vid);
                if self.ap.has_shared(ty) {
                    out
                } else {
                    AbsVal::default()
                }
            }
            ExprKind::Call(fname, _, args) => {
                if args.is_empty() {
                    self.eval_free_call(expr.id, fname, &[], ty, env)
                } else if args.len() <= 8 {
                    let mut buf = [(&args[0].expr, args[0].is_mut); 8];
                    for (dst, a) in buf.iter_mut().zip(args.iter()).skip(1) {
                        *dst = (&a.expr, a.is_mut);
                    }
                    self.eval_free_call(expr.id, fname, &buf[..args.len()], ty, env)
                } else {
                    let arg_refs: Vec<(&'a Expr, bool)> =
                        args.iter().map(|a| (&a.expr, a.is_mut)).collect();
                    self.eval_free_call(expr.id, fname, &arg_refs, ty, env)
                }
            }
            ExprKind::MethodCall(base, method, args) => {
                self.eval_method_call(expr.id, base, method, args, ty, env)
            }
            ExprKind::Pipe(lhs, rhs) => {
                let (name, rhs_args) = match &rhs.kind {
                    ExprKind::Call(n, _, a) => (n.as_str(), a.as_slice()),
                    ExprKind::Var(n) => (n.as_str(), &[][..]),
                    _ => {
                        let _ = self.eval_expr(lhs, env);
                        let _ = self.eval_expr(rhs, env);
                        return AbsVal::default();
                    }
                };
                if !self.ap.type_info.pipe_as_method.is_empty()
                    && self.ap.type_info.pipe_as_method.contains(&expr.id)
                {
                    self.eval_method_call(expr.id, lhs, name, rhs_args, ty, env)
                } else if rhs_args.len() < 8 {
                    let mut buf = [(lhs.as_ref(), false); 8];
                    for (dst, a) in buf.iter_mut().skip(1).zip(rhs_args.iter()) {
                        *dst = (&a.expr, a.is_mut);
                    }
                    self.eval_free_call(expr.id, name, &buf[..rhs_args.len() + 1], ty, env)
                } else {
                    let mut full_args: Vec<(&'a Expr, bool)> =
                        Vec::with_capacity(rhs_args.len() + 1);
                    full_args.push((lhs.as_ref(), false));
                    for a in rhs_args {
                        full_args.push((&a.expr, a.is_mut));
                    }
                    self.eval_free_call(expr.id, name, &full_args, ty, env)
                }
            }
            ExprKind::Lambda(_, _) => self.eval_callback(expr, &AbsVal::default(), env),
            ExprKind::Quantifier {
                var,
                start,
                end,
                inclusive,
                body,
                ..
            } => {
                let _ = self.eval_expr(start, env);
                let _ = self.eval_expr(end, env);
                let const_int = |e: &Expr| -> Option<i128> {
                    match &e.kind {
                        ExprKind::Int(n) => Some(*n),
                        ExprKind::Unary(UnOp::Neg, inner) => match &inner.kind {
                            ExprKind::Int(n) => Some(-*n),
                            _ => None,
                        },
                        _ => None,
                    }
                };
                let trip_count = match (const_int(start), const_int(end)) {
                    (Some(s), Some(e)) => Some(if *inclusive {
                        if e >= s { e - s + 1 } else { 0 }
                    } else if e > s {
                        e - s
                    } else {
                        0
                    }),
                    _ => None,
                };
                let outer_len = env.values.len();
                let undo_mark = env.binding_undo.len();
                if trip_count == Some(0) {
                    let saved_heap = self.heap_edges.clone();
                    let saved_param_heap = self.param_heap_edges.clone();
                    let saved_can_store = self.loc_can_store.clone();
                    let saved_heap_version = self.heap_version;
                    let val_mark = env.begin_branch(outer_len);
                    self.bind_new(env, var.as_str(), AbsVal::default());
                    let _ = self.eval_expr(body, env);
                    env.undo_to(undo_mark, outer_len);
                    env.rollback_branch(val_mark, outer_len);
                    env.end_branch();
                    self.heap_edges = saved_heap;
                    self.param_heap_edges = saved_param_heap;
                    self.loc_can_store = saved_can_store;
                    self.heap_version = saved_heap_version;
                    return AbsVal::default();
                }
                if trip_count == Some(1) {
                    self.bind_new(env, var.as_str(), AbsVal::default());
                    let _ = self.eval_expr(body, env);
                    env.undo_to(undo_mark, outer_len);
                    return AbsVal::default();
                }
                let saved_limits = std::mem::take(&mut env.branch_limits);
                let saved_undo = std::mem::take(&mut env.value_undo);
                let orig_vals = (!saved_limits.is_empty()).then(|| env.values.clone());
                let mut head = env.values.clone();
                let diag_start = self.diags.len();
                loop {
                    let heap_before = self.heap_version;
                    env.values.clone_from(&head);
                    self.bind_new(env, var.as_str(), AbsVal::default());
                    let _ = self.eval_expr(body, env);
                    env.undo_bindings_only(undo_mark, outer_len);
                    let mut changed = self.heap_version != heap_before;
                    for slot in 0..outer_len {
                        if head[slot].join(&env.values[slot]) {
                            changed = true;
                        }
                    }
                    env.values.truncate(outer_len);
                    if !changed {
                        break;
                    }
                    self.diags.truncate(diag_start);
                }
                env.branch_limits = saved_limits;
                env.value_undo = saved_undo;
                if let Some(orig) = orig_vals {
                    env.values = orig;
                    for (slot, val) in head.iter().enumerate() {
                        env.join_slot(slot, val);
                    }
                } else {
                    env.values = head;
                }
                AbsVal::default()
            }
            ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::Str(_)
            | ExprKind::RawStr(_, _)
            | ExprKind::TypeRef(_, _) => AbsVal::default(),
        }
    }

    fn eval_loop_stmt(&mut self, stmt: &'a Stmt, env: &mut Env<'a>) {
        let for_iter = match &stmt.kind {
            StmtKind::For(_, iter, _, _) => {
                let ival = self.eval_expr(iter, env);
                let ity = self.ap.type_info.expr_type(iter.id);
                let elem_ty = self.ap.elem_type_of(ity).unwrap_or(&Type::Unknown);
                Some((ival, elem_ty))
            }
            StmtKind::ForRange(_, s, e, _, _, _) => {
                let _ = self.eval_expr(s, env);
                let _ = self.eval_expr(e, env);
                None
            }
            _ => None,
        };
        let outer_len = env.values.len();
        let undo_mark = env.binding_undo.len();
        let saved_limits = std::mem::take(&mut env.branch_limits);
        let saved_undo = std::mem::take(&mut env.value_undo);
        let orig_vals = (!saved_limits.is_empty()).then(|| env.values.clone());
        let mut head = env.values.clone();
        let diag_start = self.diags.len();
        let final_exits = loop {
            let heap_before = self.heap_version;
            env.values.clone_from(&head);
            self.loops.push(LoopFrame {
                defer_depth: self.defer_scopes.len(),
                outer_len,
                backedges: Vec::new(),
                exits: Vec::new(),
            });
            let borrow_mark = self.frozen.len();
            let flow = self.eval_loop_once(stmt, for_iter.as_ref(), env);
            self.frozen.truncate(borrow_mark);
            let frame = self.loops.pop().unwrap();
            env.undo_bindings_only(undo_mark, outer_len);
            let mut changed = self.heap_version != heap_before;
            if flow == Flow::Fallthrough {
                for slot in 0..outer_len {
                    if head[slot].join(&env.values[slot]) {
                        changed = true;
                    }
                }
            }
            for be in &frame.backedges {
                for slot in 0..outer_len {
                    if head[slot].join(&be[slot]) {
                        changed = true;
                    }
                }
            }
            env.values.truncate(outer_len);
            if !changed {
                break frame.exits;
            }
            self.diags.truncate(diag_start);
        };
        for ex in &final_exits {
            for slot in 0..outer_len {
                head[slot].join(&ex[slot]);
            }
        }
        env.branch_limits = saved_limits;
        env.value_undo = saved_undo;
        if let Some(orig) = orig_vals {
            env.values = orig;
            for (slot, val) in head.iter().enumerate() {
                env.join_slot(slot, val);
            }
        } else {
            env.values = head;
        }
    }

    fn eval_loop_once(
        &mut self,
        stmt: &'a Stmt,
        for_iter: Option<&(AbsVal, &'a Type)>,
        env: &mut Env<'a>,
    ) -> Flow {
        let outer_len = env.values.len();
        match &stmt.kind {
            StmtKind::While(cond, _, body) => {
                let _ = self.eval_expr(cond, env);
                if let Some(frame) = self.loops.last_mut() {
                    frame.exits.push(env.values[..outer_len].to_vec());
                }
                self.eval_scoped_block(body, env)
            }
            StmtKind::WhileLet { pat, expr, body } => {
                let sval = self.eval_expr(expr, env);
                if let Some(frame) = self.loops.last_mut() {
                    frame.exits.push(env.values[..outer_len].to_vec());
                }
                let sty = self.ap.type_info.expr_type(expr.id);
                let undo_mark = env.binding_undo.len();
                self.defer_scopes.push(Vec::new());
                self.bind_pattern(pat, &sval, sty, env);
                let flow = self.eval_stmts(body, env);
                let scope_defers = self.defer_scopes.pop().unwrap_or_default();
                if flow == Flow::Fallthrough && !scope_defers.is_empty() {
                    self.run_defer_entries(&scope_defers, env);
                }
                env.undo_to(undo_mark, outer_len);
                flow
            }
            StmtKind::For(var, _, _, body) => {
                let elem_val = for_iter
                    .map(|(ival, ety)| self.project_index(ival, ety))
                    .unwrap_or_default();
                let undo_mark = env.binding_undo.len();
                self.defer_scopes.push(Vec::new());
                self.bind_new(env, var.as_str(), elem_val);
                let flow = self.eval_stmts(body, env);
                let scope_defers = self.defer_scopes.pop().unwrap_or_default();
                if flow == Flow::Fallthrough && !scope_defers.is_empty() {
                    self.run_defer_entries(&scope_defers, env);
                }
                env.undo_to(undo_mark, outer_len);
                flow
            }
            StmtKind::ForRange(var, _, _, _, _, body) => {
                let undo_mark = env.binding_undo.len();
                self.defer_scopes.push(Vec::new());
                self.bind_new(env, var.as_str(), AbsVal::default());
                let flow = self.eval_stmts(body, env);
                let scope_defers = self.defer_scopes.pop().unwrap_or_default();
                if flow == Flow::Fallthrough && !scope_defers.is_empty() {
                    self.run_defer_entries(&scope_defers, env);
                }
                env.undo_to(undo_mark, outer_len);
                flow
            }
            _ => Flow::Fallthrough,
        }
    }

    fn eval_scoped_block(&mut self, stmts: &'a [Stmt], env: &mut Env<'a>) -> Flow {
        let undo_mark = env.binding_undo.len();
        let slot_mark = env.values.len();
        let borrow_mark = self.frozen.len();
        self.defer_scopes.push(Vec::new());
        let flow = self.eval_stmts(stmts, env);
        let scope_defers = self.defer_scopes.pop().unwrap_or_default();
        if flow == Flow::Fallthrough && !scope_defers.is_empty() {
            self.run_defer_entries(&scope_defers, env);
        }
        env.undo_to(undo_mark, slot_mark);
        self.frozen.truncate(borrow_mark);
        flow
    }

    fn eval_stmts(&mut self, stmts: &'a [Stmt], env: &mut Env<'a>) -> Flow {
        let line = self.line;
        let flow = self.eval_stmts_inner(stmts, env);
        self.line = line;
        flow
    }

    fn eval_stmts_inner(&mut self, stmts: &'a [Stmt], env: &mut Env<'a>) -> Flow {
        for stmt in stmts {
            self.line = stmt.line;
            match &stmt.kind {
                StmtKind::Let(name, _, _, rhs) | StmtKind::ScopedLet(name, _, _, rhs) => {
                    let v = self.eval_expr(rhs, env);
                    self.bind_new(env, name.as_str(), v);
                }
                StmtKind::LetTuple(binds, _, rhs) => {
                    let v = self.eval_expr(rhs, env);
                    for (idx, b) in binds.iter().enumerate() {
                        if b.name == "_" {
                            continue;
                        }
                        let ev = v.project_field(&idx.to_string());
                        self.bind_new(env, b.name.as_str(), ev);
                    }
                }
                StmtKind::Assign(name, rhs) => {
                    let v = self.eval_expr(rhs, env);
                    self.record_slot_write(name, env);
                    if self.is_mut_param_slot(name, env) {
                        self.check_escape(&v);
                    }
                    Self::env_set(env, name, v);
                }
                StmtKind::FieldAssign(base, field, rhs) => {
                    let (bval, indexed_target) = self.eval_indexed_field_base(base, env);
                    let rval = self.eval_expr(rhs, env);
                    if let Some((cval, mut path_after_idx)) = indexed_target {
                        self.record_write(&cval);
                        path_after_idx.push(field.as_str());
                        self.store_into_direct_field(&cval, &path_after_idx, &rval);
                        if let Some((post_cval, post_path)) =
                            self.eval_indexed_field_post(base, env)
                        {
                            let mut full_post = post_path;
                            full_post.push(field.as_str());
                            self.store_into_direct_field(&post_cval, &full_post, &rval);
                        }
                    } else if let Some((root, mut path, _)) = Self::split_place_chain(base) {
                        self.record_slot_write(root, env);
                        path.push(field.as_str());
                        if self.is_mut_param_slot(root, env) {
                            self.check_escape(&rval);
                        }
                        if let Some(st) = Self::env_get_mut(env, root) {
                            st.set_field_path(&path, rval);
                        }
                    } else {
                        self.store_into_reachable(&bval, &rval);
                    }
                }
                StmtKind::IndexAssign(base, idx, rhs) => {
                    let bval = self.eval_expr(base, env);
                    let _ = self.eval_expr(idx, env);
                    let rval = self.eval_expr(rhs, env);
                    self.record_write(&bval);
                    let bty = self.ap.type_info.expr_type(base.id);
                    if self.ap.can_store_shared(bty) {
                        self.store_into_direct(&bval, &rval);
                    }
                }
                StmtKind::CompoundAssign(target, _, rhs) => {
                    match target {
                        CompoundTarget::Var(name) => self.record_slot_write(name, env),
                        CompoundTarget::Field(base, _) => {
                            let (_, container) = self.eval_indexed_field_base(base, env);
                            if let Some((container, _)) = container {
                                self.record_write(&container);
                            } else {
                                self.record_place_write(base, env, None);
                            }
                        }
                        CompoundTarget::Index(base, idx) => {
                            let target = self.eval_expr(base, env);
                            self.eval_expr(idx, env);
                            self.record_write(&target);
                        }
                    }
                    let _ = self.eval_expr(rhs, env);
                }
                StmtKind::Expr(e) | StmtKind::Assert(e) => {
                    let _ = self.eval_expr(e, env);
                }
                StmtKind::Return(opt) => {
                    if let Some(e) = opt {
                        let v = self.eval_expr(e, env);
                        self.check_escape(&v);
                        if !self.emit_diags {
                            self.ret_val.join(&v);
                        }
                    }
                    self.unwind_defers_from(0, env);
                    self.record_exit_mut_params(env);
                    return Flow::Jump;
                }
                StmtKind::Break => {
                    let min_depth = self
                        .loops
                        .last()
                        .map(|f| f.defer_depth)
                        .unwrap_or(self.defer_scopes.len());
                    self.unwind_defers_from(min_depth, env);
                    if let Some(frame) = self.loops.last_mut() {
                        let n = frame.outer_len;
                        frame.exits.push(env.values[..n].to_vec());
                    }
                    return Flow::Jump;
                }
                StmtKind::Continue => {
                    let min_depth = self
                        .loops
                        .last()
                        .map(|f| f.defer_depth)
                        .unwrap_or(self.defer_scopes.len());
                    self.unwind_defers_from(min_depth, env);
                    if let Some(frame) = self.loops.last_mut() {
                        let n = frame.outer_len;
                        frame.backedges.push(env.values[..n].to_vec());
                    }
                    return Flow::Jump;
                }
                StmtKind::If(c, t, e) => {
                    let _ = self.eval_expr(c, env);
                    let outer_len = env.values.len();
                    let val_mark = env.begin_branch(outer_len);
                    let tf = self.eval_scoped_block(t, env);
                    if e.is_empty() {
                        match tf {
                            Flow::Jump => {
                                env.rollback_branch(val_mark, outer_len);
                                env.end_branch();
                            }
                            Flow::Fallthrough => {
                                let then_changes = env.take_branch_changes_map(val_mark, outer_len);
                                env.end_branch();
                                for (slot, tval) in then_changes {
                                    env.join_slot(slot, &tval);
                                }
                            }
                        }
                    } else {
                        let then_changes = if tf == Flow::Fallthrough {
                            env.take_branch_changes_map(val_mark, outer_len)
                        } else {
                            env.rollback_branch(val_mark, outer_len);
                            FastMap::default()
                        };
                        let ef = self.eval_scoped_block(e, env);
                        match (tf, ef) {
                            (Flow::Jump, Flow::Jump) => {
                                env.rollback_branch(val_mark, outer_len);
                                env.end_branch();
                                return Flow::Jump;
                            }
                            (Flow::Fallthrough, Flow::Jump) => {
                                env.rollback_branch(val_mark, outer_len);
                                env.end_branch();
                                for (slot, tval) in then_changes {
                                    env.set_slot(slot, tval);
                                }
                            }
                            (Flow::Jump, Flow::Fallthrough) => {
                                let else_changes = env.take_branch_changes_map(val_mark, outer_len);
                                env.end_branch();
                                for (slot, eval) in else_changes {
                                    env.set_slot(slot, eval);
                                }
                            }
                            (Flow::Fallthrough, Flow::Fallthrough) => {
                                let else_changes = env.take_branch_changes_map(val_mark, outer_len);
                                env.end_branch();
                                env.commit_two_arms(then_changes, else_changes);
                            }
                        }
                    }
                }
                StmtKind::Match(scrut, arms) => {
                    let sval = self.eval_expr(scrut, env);
                    let sty = self.ap.type_info.expr_type(scrut.id);
                    let outer_len = env.values.len();
                    let val_mark = env.begin_branch(outer_len);
                    let mut fallthrough_count = 0usize;
                    let mut arm_changes: Vec<FastMap<usize, AbsVal>> = Vec::new();
                    for arm in arms {
                        let undo_mark = env.binding_undo.len();
                        let borrow_mark = self.frozen.len();
                        self.defer_scopes.push(Vec::new());
                        self.bind_pattern(&arm.pattern, &sval, sty, env);
                        let flow = self.eval_stmts(&arm.body, env);
                        let scope_defers = self.defer_scopes.pop().unwrap_or_default();
                        if flow == Flow::Fallthrough {
                            if !scope_defers.is_empty() {
                                self.run_defer_entries(&scope_defers, env);
                            }
                            fallthrough_count += 1;
                            env.undo_to(undo_mark, outer_len);
                            let changes = env.take_branch_changes_map(val_mark, outer_len);
                            if !changes.is_empty() {
                                arm_changes.push(changes);
                            }
                        } else {
                            env.undo_to(undo_mark, outer_len);
                            env.rollback_branch(val_mark, outer_len);
                        }
                        self.frozen.truncate(borrow_mark);
                    }
                    env.end_branch();
                    if fallthrough_count > 0 {
                        env.commit_multi_arms(fallthrough_count, arm_changes);
                    } else if !arms.is_empty() {
                        return Flow::Jump;
                    }
                }
                StmtKind::While(..)
                | StmtKind::WhileLet { .. }
                | StmtKind::For(..)
                | StmtKind::ForRange(..) => {
                    let borrow_mark = self.frozen.len();
                    self.eval_loop_stmt(stmt, env);
                    self.frozen.truncate(borrow_mark);
                }
                StmtKind::Defer(body) => {
                    if let Some(scope) = self.defer_scopes.last_mut() {
                        scope.push(DeferEntry {
                            bindings: env.bindings.clone(),
                            body: body.as_slice(),
                        });
                    }
                }
                StmtKind::Handle(..) => {
                    unreachable!("handler specialization must run before alias analysis")
                }
                StmtKind::Arena(body) | StmtKind::Scope(body) | StmtKind::Block(body) => {
                    let flow = self.eval_scoped_block(body, env);
                    if flow != Flow::Fallthrough {
                        return Flow::Jump;
                    }
                }
                StmtKind::Lock {
                    mutex,
                    binding,
                    body,
                    ..
                } => {
                    let origins = self.eval_expr(mutex, env);
                    let borrow_mark = self.frozen.len();
                    let outer_len = env.values.len();
                    let undo_mark = env.binding_undo.len();
                    let vid = self.bind_lock(mutex, binding, origins, env);
                    self.defer_scopes.push(Vec::new());
                    let flow = self.eval_stmts(body, env);
                    let scope_defers = self.defer_scopes.pop().unwrap_or_default();
                    if flow == Flow::Fallthrough && !scope_defers.is_empty() {
                        self.run_defer_entries(&scope_defers, env);
                    }
                    env.undo_to(undo_mark, outer_len);
                    self.frozen.truncate(borrow_mark);
                    self.end_lock(mutex, vid);
                    if flow != Flow::Fallthrough {
                        return Flow::Jump;
                    }
                }
                StmtKind::Spawn(_, args) => {
                    for a in args {
                        let value = self.eval_expr(&a.expr, env);
                        self.publish(&value);
                        if a.is_move && !self.frozen.is_empty() {
                            self.reject_frozen(&self.mut_arg_keys(&a.expr, env));
                        }
                    }
                }
            }
        }
        Flow::Fallthrough
    }

    fn normalize_loc(loc: &Loc) -> Loc {
        match loc {
            Loc::Param(i, p) => Loc::Param(*i, p.clone()),
            Loc::Fresh(chain) => Loc::Fresh(chain.clone()),
            Loc::Lock(id) => Loc::Fresh(FreshChain::two(0, *id)),
            Loc::SharedParam => Loc::Fresh(FreshChain::one(0)),
            Loc::StringView => Loc::StringView,
            Loc::View(owner) => Loc::View(Arc::new(Self::normalize_loc(owner))),
        }
    }

    fn normalize_val(val: &AbsVal) -> AbsVal {
        if val.is_empty() {
            return AbsVal::default();
        }
        let mut out = AbsVal::default();
        for loc in val.locs.iter() {
            out.locs.insert(Self::normalize_loc(loc));
        }
        if let Some(fields) = val.fields.as_deref() {
            for (k, v) in fields {
                let nv = Self::normalize_val(v);
                if !nv.is_empty() {
                    out.fields_mut().entry(k.clone()).or_default().join(&nv);
                }
            }
        }
        out.cap_depth(MAX_VAL_DEPTH);
        out
    }

    fn build_summary(&mut self) -> FuncSummary {
        let mut summary = FuncSummary {
            writes: std::mem::take(&mut self.writes),
            mut_places: std::mem::take(&mut self.mut_places),
            ret: Self::normalize_val(&self.ret_val),
            published: Self::normalize_val(&self.published),
            mut_rebind: self
                .exit_mut_params
                .iter()
                .map(|o| {
                    o.as_ref().and_then(|v| {
                        let nv = Self::normalize_val(v);
                        (!nv.is_empty()).then_some(nv)
                    })
                })
                .collect(),
            param_stores: FastMap::default(),
            fresh_stores: FastMap::default(),
            fresh_can_store: FastMap::default(),
        };
        for (loc, val) in &self.heap_edges {
            if val.is_empty() {
                continue;
            }
            let nloc = Self::normalize_loc(loc);
            let nval = Self::normalize_val(val);
            if nval.is_empty() {
                continue;
            }
            match nloc {
                Loc::Param(_, _) => {
                    summary.param_stores.entry(nloc).or_default().join(&nval);
                }
                Loc::Fresh(slot) => {
                    summary.fresh_stores.entry(slot).or_default().join(&nval);
                }
                _ => {}
            }
        }
        let may_have_fresh = !summary.ret.is_empty()
            || !summary.published.is_empty()
            || !summary.param_stores.is_empty()
            || !summary.fresh_stores.is_empty()
            || summary.mut_rebind.iter().any(Option::is_some);
        if may_have_fresh {
            for (loc, &cs) in &self.loc_can_store {
                if let Loc::Fresh(slot) = Self::normalize_loc(loc) {
                    let entry = summary.fresh_can_store.entry(slot).or_insert(false);
                    *entry |= cs;
                }
            }
        }
        summary
    }
}

#[derive(Default)]
struct FuncScratch<'a> {
    env: Env<'a>,
    param_is_mut: Vec<bool>,
    readonly: FastSet<usize>,
    exclusive: FastSet<usize>,
    heap_edges: FastMap<Loc, AbsVal>,
    param_heap_edges: FastMap<usize, Vec<Loc>>,
    loc_can_store: FastMap<Loc, bool>,
    lock_origins: FastMap<usize, AbsVal>,
    lock_slots: FastMap<usize, usize>,
    exit_mut_params: Vec<Option<AbsVal>>,
    loops: Vec<LoopFrame>,
    defer_scopes: Vec<Vec<DeferEntry<'a>>>,
    frozen: Vec<HashSet<AliasKey>>,
}

impl<'a> FuncScratch<'a> {
    fn clear(&mut self) {
        self.env.clear();
        self.param_is_mut.clear();
        self.readonly.clear();
        self.exclusive.clear();
        self.heap_edges.clear();
        self.param_heap_edges.clear();
        self.loc_can_store.clear();
        self.lock_origins.clear();
        self.lock_slots.clear();
        self.exit_mut_params.clear();
        self.loops.clear();
        self.defer_scopes.clear();
        self.frozen.clear();
    }
}

fn run_func_analysis_with<'a, 'b>(
    ap: &'b AliasProg<'a>,
    f: &'a FuncDef,
    func_label: &'b str,
    summaries: &'b [FuncSummary],
    emit_diags: bool,
    diags: &'b mut Vec<Diagnostic>,
    scratch: &mut FuncScratch<'a>,
) -> FuncSummary {
    scratch.clear();
    let mut env = std::mem::take(&mut scratch.env);
    let mut loc_can_store = std::mem::take(&mut scratch.loc_can_store);
    let mut param_is_mut = std::mem::take(&mut scratch.param_is_mut);
    let mut readonly = std::mem::take(&mut scratch.readonly);
    let mut exclusive = std::mem::take(&mut scratch.exclusive);
    let mut has_mut_param = false;
    for (idx, p) in f.params.iter().enumerate() {
        let include_shared =
            emit_diags && !p.is_mut && p.access != ParamAccess::NoaliasReadonly;
        let val = ap.build_param_val(idx, Vec::new(), &p.ty, include_shared, &mut loc_can_store);
        env.bindings.insert(p.name.as_str(), idx);
        env.var_ids.push(idx);
        env.values.push(val);
        param_is_mut.push(p.is_mut);
        if p.is_mut {
            has_mut_param = true;
        }
        if matches!(p.access, ParamAccess::Readonly | ParamAccess::NoaliasReadonly) {
            readonly.insert(idx);
        }
        if p.access == ParamAccess::NoaliasReadonly || p.access == ParamAccess::NoaliasMut {
            exclusive.insert(idx);
        }
    }
    let mut exit_mut_params = std::mem::take(&mut scratch.exit_mut_params);
    if !emit_diags && has_mut_param {
        exit_mut_params.resize(f.params.len(), None);
    }
    let mut analyzer = Analyzer {
        ap,
        summaries,
        func_label,
        param_is_mut,
        readonly,
        exclusive,
        line: f.line,
        emit_diags,
        diags,
        heap_edges: std::mem::take(&mut scratch.heap_edges),
        param_heap_edges: std::mem::take(&mut scratch.param_heap_edges),
        heap_version: 0,
        loc_can_store,
        ret_val: AbsVal::default(),
        published: AbsVal::default(),
        writes: LocSet::Empty,
        mut_places: Vec::new(),
        lock_origins: std::mem::take(&mut scratch.lock_origins),
        lock_slots: std::mem::take(&mut scratch.lock_slots),
        exit_mut_params,
        loops: std::mem::take(&mut scratch.loops),
        defer_scopes: std::mem::take(&mut scratch.defer_scopes),
        next_var: f.params.len(),
        frozen: std::mem::take(&mut scratch.frozen),
    };
    if analyzer.eval_scoped_block(&f.body, &mut env) == Flow::Fallthrough {
        analyzer.record_exit_mut_params(&env);
    }
    let summary = if emit_diags {
        FuncSummary::default()
    } else {
        analyzer.build_summary()
    };
    scratch.env = env;
    scratch.param_is_mut = analyzer.param_is_mut;
    scratch.readonly = analyzer.readonly;
    scratch.exclusive = analyzer.exclusive;
    scratch.heap_edges = analyzer.heap_edges;
    scratch.param_heap_edges = analyzer.param_heap_edges;
    scratch.loc_can_store = analyzer.loc_can_store;
    scratch.lock_origins = analyzer.lock_origins;
    scratch.lock_slots = analyzer.lock_slots;
    scratch.exit_mut_params = analyzer.exit_mut_params;
    scratch.loops = analyzer.loops;
    scratch.defer_scopes = analyzer.defer_scopes;
    scratch.frozen = analyzer.frozen;
    summary
}

fn run_test_analysis<'a, 'b>(
    ap: &'b AliasProg<'a>,
    t: &'a TestDef,
    label: &'b str,
    summaries: &'b [FuncSummary],
    diags: &'b mut Vec<Diagnostic>,
) {
    let mut analyzer = Analyzer {
        ap,
        summaries,
        func_label: label,
        param_is_mut: Vec::new(),
        readonly: FastSet::default(),
        exclusive: FastSet::default(),
        line: 1,
        emit_diags: true,
        diags,
        heap_edges: FastMap::default(),
        param_heap_edges: FastMap::default(),
        heap_version: 0,
        loc_can_store: FastMap::default(),
        ret_val: AbsVal::default(),
        published: AbsVal::default(),
        writes: LocSet::Empty,
        mut_places: Vec::new(),
        lock_origins: FastMap::default(),
        lock_slots: FastMap::default(),
        exit_mut_params: Vec::new(),
        loops: Vec::new(),
        defer_scopes: Vec::new(),
        next_var: 0,
        frozen: Vec::new(),
    };
    let mut env = Env::default();
    let _ = analyzer.eval_scoped_block(&t.body, &mut env);
}

fn run_fuzz_analysis<'a, 'b>(
    ap: &'b AliasProg<'a>,
    fz: &'a FuzzDef,
    label: &'b str,
    summaries: &'b [FuncSummary],
    diags: &'b mut Vec<Diagnostic>,
) {
    let mut analyzer = Analyzer {
        ap,
        summaries,
        func_label: label,
        param_is_mut: Vec::new(),
        readonly: FastSet::default(),
        exclusive: FastSet::default(),
        line: 1,
        emit_diags: true,
        diags,
        heap_edges: FastMap::default(),
        param_heap_edges: FastMap::default(),
        heap_version: 0,
        loc_can_store: FastMap::default(),
        ret_val: AbsVal::default(),
        published: AbsVal::default(),
        writes: LocSet::Empty,
        mut_places: Vec::new(),
        lock_origins: FastMap::default(),
        lock_slots: FastMap::default(),
        exit_mut_params: Vec::new(),
        loops: Vec::new(),
        defer_scopes: Vec::new(),
        next_var: 0,
        frozen: Vec::new(),
    };
    let mut env = Env::default();
    for p in &fz.params {
        analyzer.bind_new(&mut env, p.name.as_str(), AbsVal::default());
    }
    let _ = analyzer.eval_scoped_block(&fz.body, &mut env);
}

pub(super) enum DiagTask<'a> {
    Func(&'a FuncDef, Cow<'a, str>),
    Test(&'a TestDef, String),
    Fuzz(&'a FuzzDef, String),
}

fn run_diag_task<'a, 'b>(
    ap: &'b AliasProg<'a>,
    summaries: &'b [FuncSummary],
    task: &'b DiagTask<'a>,
    diags: &'b mut Vec<Diagnostic>,
    scratch: &mut FuncScratch<'a>,
) {
    match task {
        DiagTask::Func(f, label) => {
            let _ = run_func_analysis_with(ap, f, label.as_ref(), summaries, true, diags, scratch);
        }
        DiagTask::Test(t, label) => {
            run_test_analysis(ap, t, label, summaries, diags);
        }
        DiagTask::Fuzz(fz, label) => {
            run_fuzz_analysis(ap, fz, label, summaries, diags);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn is_dedup_diag(code: &str) -> bool {
    matches!(
        code,
        "readonly_mutation" | "readonly_escape" | "cannot_mutate_viewed"
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn merge_task_diags(diags: &mut Vec<Diagnostic>, batches: Vec<(usize, Vec<Diagnostic>)>) {
    if batches.is_empty() {
        return;
    }
    let mut seen: HashSet<(&'static str, usize, String)> = diags
        .iter()
        .filter(|d| is_dedup_diag(d.code))
        .map(|d| (d.code, d.line, d.func.clone()))
        .collect();
    for (_, batch) in batches {
        for d in batch {
            if is_dedup_diag(d.code) {
                if !seen.insert((d.code, d.line, d.func.clone())) {
                    continue;
                }
            }
            diags.push(d);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn run_diag_tasks_with<'a, F>(
    ap: &AliasProg<'a>,
    summaries: &[FuncSummary],
    tasks: &[DiagTask<'a>],
    workers: usize,
    diags: &mut Vec<Diagnostic>,
    mut spawn_worker: F,
) where
    F: for<'scope, 'env> FnMut(
        &'scope std::thread::Scope<'scope, 'env>,
        Box<dyn FnOnce() + Send + 'scope>,
    ) -> std::io::Result<()>,
{
    if workers <= 1 {
        let mut scratch = FuncScratch::default();
        for task in tasks {
            run_diag_task(ap, summaries, task, diags, &mut scratch);
        }
        return;
    }
    let next_idx = AtomicUsize::new(0);
    let mut worker_batches: Vec<Vec<(usize, Vec<Diagnostic>)>> =
        (0..workers).map(|_| Vec::new()).collect();
    let run_worker = |out: &mut Vec<(usize, Vec<Diagnostic>)>| {
        let mut scratch = FuncScratch::default();
        loop {
            let start = next_idx.fetch_add(PARALLEL_CHUNK, Ordering::Relaxed);
            if start >= tasks.len() {
                break;
            }
            let end = (start + PARALLEL_CHUNK).min(tasks.len());
            for (idx, task) in tasks[start..end].iter().enumerate() {
                let mut local = Vec::new();
                run_diag_task(ap, summaries, task, &mut local, &mut scratch);
                if !local.is_empty() {
                    out.push((start + idx, local));
                }
            }
        }
    };
    std::thread::scope(|scope| {
        let (first, rest) = worker_batches.split_first_mut().unwrap();
        for slot in rest {
            if spawn_worker(scope, Box::new(move || run_worker(slot))).is_err() {
                break;
            }
        }
        run_worker(first);
    });
    let mut all_batches: Vec<(usize, Vec<Diagnostic>)> = Vec::new();
    for mut wb in worker_batches {
        all_batches.append(&mut wb);
    }
    all_batches.sort_unstable_by_key(|(idx, _)| *idx);
    merge_task_diags(diags, all_batches);
}

#[cfg(not(target_arch = "wasm32"))]
fn run_diag_tasks<'a>(
    ap: &AliasProg<'a>,
    summaries: &[FuncSummary],
    tasks: &[DiagTask<'a>],
    diags: &mut Vec<Diagnostic>,
) {
    let workers = if tasks.len() >= PARALLEL_MIN_TASKS {
        let cap = if tasks.len() >= 1024 {
            MAX_PARALLEL_WORKERS
        } else if tasks.len() >= 128 {
            4
        } else {
            2
        };
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(tasks.len() / PARALLEL_CHUNK)
            .min(cap)
    } else {
        1
    };
    run_diag_tasks_with(ap, summaries, tasks, workers, diags, |scope, job| {
        std::thread::Builder::new()
            .spawn_scoped(scope, job)
            .map(|_| ())
    });
}

#[cfg(target_arch = "wasm32")]
fn run_diag_tasks<'a>(
    ap: &AliasProg<'a>,
    summaries: &[FuncSummary],
    tasks: &[DiagTask<'a>],
    diags: &mut Vec<Diagnostic>,
) {
    let mut scratch = FuncScratch::default();
    for task in tasks {
        run_diag_task(ap, summaries, task, diags, &mut scratch);
    }
}

pub(super) fn check_mut_aliases(
    prog: &Program,
    type_info: &TypeInfo,
    diags: &mut Vec<Diagnostic>,
) -> HashMap<String, HashSet<usize>> {
    let (ap, graph) = AliasProg::new(prog, type_info);
    let n = graph.func_order.len();
    let (sccs, scc_id) = tarjan_sccs(n, &graph.callee_offsets, &graph.callee_data);

    let mut summaries: Vec<FuncSummary> = vec![FuncSummary::default(); n];
    let mut dummy_diags = Vec::new();
    let mut scratch = FuncScratch::default();
    let mut in_queue = vec![false; n];
    let mut worklist: VecDeque<usize> = VecDeque::new();

    for (cid, comp) in sccs.iter().enumerate() {
        if comp.len() == 1 && !graph.has_self_edge[comp[0]] {
            let u = comp[0];
            let (ref key, fdef) = graph.func_order[u];
            summaries[u] = run_func_analysis_with(
                &ap,
                fdef,
                key.as_ref(),
                &summaries,
                false,
                &mut dummy_diags,
                &mut scratch,
            );
            continue;
        }
        let mut scc_callers: FastMap<usize, Vec<usize>> = FastMap::default();
        if comp.len() > 1 {
            for &u in comp {
                let start = graph.callee_offsets[u];
                let end = graph.callee_offsets[u + 1];
                for &v in &graph.callee_data[start..end] {
                    if scc_id[v] == cid {
                        scc_callers.entry(v).or_default().push(u);
                    }
                }
            }
        }
        for &u in comp {
            in_queue[u] = true;
            worklist.push_back(u);
        }
        while let Some(u) = worklist.pop_front() {
            in_queue[u] = false;
            let (ref key, fdef) = graph.func_order[u];
            let next = run_func_analysis_with(
                &ap,
                fdef,
                key.as_ref(),
                &summaries,
                false,
                &mut dummy_diags,
                &mut scratch,
            );
            if summaries[u].join(&next) {
                if comp.len() == 1 {
                    if !in_queue[u] {
                        in_queue[u] = true;
                        worklist.push_back(u);
                    }
                } else if let Some(callers) = scc_callers.get(&u) {
                    for &caller in callers {
                        if !in_queue[caller] {
                            in_queue[caller] = true;
                            worklist.push_back(caller);
                        }
                    }
                }
            }
        }
        let has_strong_rebind = comp.iter().any(|&u| {
            (0..summaries[u].mut_rebind.len()).any(|i| summaries[u].is_strong_rebind(i))
        });
        if has_strong_rebind {
            loop {
                let mut grew = false;
                for &u in comp {
                    let (ref key, fdef) = graph.func_order[u];
                    let needs_check = fdef
                        .params
                        .iter()
                        .enumerate()
                        .any(|(i, p)| p.is_mut && !summaries[u].is_strong_rebind(i));
                    if !needs_check {
                        continue;
                    }
                    let next = run_func_analysis_with(
                        &ap,
                        fdef,
                        key.as_ref(),
                        &summaries,
                        false,
                        &mut dummy_diags,
                        &mut scratch,
                    );
                    if summaries[u].mut_rebind.len() < next.mut_rebind.len() {
                        summaries[u].mut_rebind.resize(next.mut_rebind.len(), None);
                    }
                    for i in 0..next.mut_rebind.len() {
                        if next.is_strong_rebind(i) && !summaries[u].is_strong_rebind(i) {
                            summaries[u].mut_rebind[i] = next.mut_rebind[i].clone();
                            grew = true;
                        }
                    }
                }
                if !grew {
                    break;
                }
            }
            for &u in comp {
                summaries[u].clear_non_rebind();
                in_queue[u] = true;
                worklist.push_back(u);
            }
            while let Some(u) = worklist.pop_front() {
                in_queue[u] = false;
                let (ref key, fdef) = graph.func_order[u];
                let next = run_func_analysis_with(
                    &ap,
                    fdef,
                    key.as_ref(),
                    &summaries,
                    false,
                    &mut dummy_diags,
                    &mut scratch,
                );
                if summaries[u].join_non_rebind(&next) {
                    if comp.len() == 1 {
                        if !in_queue[u] {
                            in_queue[u] = true;
                            worklist.push_back(u);
                        }
                    } else if let Some(callers) = scc_callers.get(&u) {
                        for &caller in callers {
                            if !in_queue[caller] {
                                in_queue[caller] = true;
                                worklist.push_back(caller);
                            }
                        }
                    }
                }
            }
        }
    }

    let mut tasks: Vec<DiagTask> = Vec::with_capacity(prog.tests.len() + prog.fuzzes.len());
    for (u, (key, fdef)) in graph.func_order.iter().enumerate() {
        if graph.can_emit_diags[u] {
            tasks.push(DiagTask::Func(fdef, ap.display_name(key.as_ref())));
        }
    }
    for t in &prog.tests {
        tasks.push(DiagTask::Test(t, format!("test \"{}\"", t.name)));
    }
    for fz in &prog.fuzzes {
        tasks.push(DiagTask::Fuzz(fz, format!("fuzz \"{}\"", fz.name)));
    }

    if !tasks.is_empty() {
        run_diag_tasks(&ap, &summaries, &tasks, diags);
    }

    let mut result: HashMap<String, HashSet<usize>> = HashMap::with_capacity(n);
    for ((name, _), summary) in graph.func_order.into_iter().zip(summaries) {
        if summary.mut_places.is_empty() && summary.writes.is_empty() {
            continue;
        }
        let mut mutated: HashSet<usize> = HashSet::with_capacity(summary.mut_places.len() + 1);
        mutated.extend(summary.mut_places);
        for loc in summary.writes.iter() {
            if let Loc::Param(index, _) = loc {
                mutated.insert(*index);
            }
        }
        if !mutated.is_empty() {
            result.insert(name.into_owned(), mutated);
        }
    }
    result
}
