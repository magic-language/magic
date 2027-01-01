use super::{FastBinaryOp, NumKind, Op, RuntimeTrap, Val};
use crate::ast::Type;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlotKind {
    Int,
    Bool,
}

impl SlotKind {
    fn unpack(self, val: &Val) -> Option<i64> {
        match (self, val) {
            (SlotKind::Int, Val::Int(n)) => Some(*n),
            (SlotKind::Bool, Val::Bool(b)) => Some(i64::from(*b)),
            (_, Val::Void) => Some(0),
            _ => None,
        }
    }

    fn pack(self, n: i64) -> Val {
        match self {
            SlotKind::Int => Val::Int(n),
            SlotKind::Bool => Val::Bool(n != 0),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListKind {
    Int,
    U8,
    Bool,
}

impl ListKind {
    fn of(ty: &Type) -> Option<Self> {
        match ty {
            Type::List(inner) => match inner.as_ref() {
                Type::I64 => Some(ListKind::Int),
                Type::U8 => Some(ListKind::U8),
                Type::Bool => Some(ListKind::Bool),
                _ => None,
            },
            _ => None,
        }
    }

    fn element(self) -> SlotKind {
        match self {
            ListKind::Bool => SlotKind::Bool,
            _ => SlotKind::Int,
        }
    }

    #[inline(always)]
    fn readable(self, val: &Val) -> Result<i64, RuntimeTrap> {
        match (self, val) {
            (ListKind::Int, Val::Int(n)) => Ok(*n),
            (ListKind::U8, Val::U8(n)) => Ok(i64::from(*n)),
            (ListKind::U8, Val::Int(n)) => Ok(*n),
            (ListKind::Bool, Val::Bool(b)) => Ok(i64::from(*b)),
            _ => Err(RuntimeTrap::error("list element type mismatch")),
        }
    }

    #[inline(always)]
    fn writable(self, n: i64) -> Val {
        match self {
            ListKind::Int => Val::Int(n),
            ListKind::U8 => Val::U8(n as u8),
            ListKind::Bool => Val::Bool(n != 0),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Scalar(SlotKind),
    List(ListKind),
    Void,
    Other,
}

fn kind_of(ty: &Type) -> Kind {
    match ty {
        Type::I64 => Kind::Scalar(SlotKind::Int),
        Type::Bool => Kind::Scalar(SlotKind::Bool),
        other => match ListKind::of(other) {
            Some(lk) => Kind::List(lk),
            None => Kind::Other,
        },
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct ScalarSlot {
    pub(crate) slot: usize,
    pub(crate) kind: SlotKind,
    pub(crate) written: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct ListSlot {
    pub(crate) slot: usize,
    pub(crate) kind: ListKind,
}

#[derive(Clone, Copy)]
enum ROp {
    Push(i64),
    Load(u16),
    Store(u16),
    Bin(FastBinaryOp),
    Neg,
    Not,
    Drop,
    ListLen(u16),
    GetIdx(u16),
    SetIdx(u16),
    PushElem(u16),
    Jump(u32),
    BranchFalse(u32),
}

#[derive(Clone, Copy)]
struct SVal {
    kind: Kind,
    id: u16,
}

const NO_ID: u16 = u16::MAX;
const MAX_STACK: usize = 48;
const MAX_SCALARS: usize = 256;

pub(crate) struct Region {
    pub(crate) exit: usize,
    ops: Box<[ROp]>,
    scalar_slots: Box<[ScalarSlot]>,
    list_slots: Box<[ListSlot]>,
}

pub(crate) struct Table {
    regions: Vec<Region>,
    at: HashMap<usize, u32>,
}

impl Table {
    pub(crate) fn region(&self, ip: usize) -> Option<&Region> {
        Some(&self.regions[*self.at.get(&ip)? as usize])
    }
}

fn has_external_entry(code: &[Op], header: usize, back: usize) -> bool {
    for (i, op) in code.iter().enumerate() {
        if i >= header && i <= back {
            continue;
        }
        let target = match op {
            Op::Jump(t) | Op::JumpIfFalse(t) => Some(*t),
            _ => None,
        };
        if let Some(t) = target {
            if t > header && t <= back {
                return true;
            }
        }
    }
    false
}

struct Sim {
    kinds: Vec<Kind>,
    stack: Vec<SVal>,
    scalars: Vec<ScalarSlot>,
    scalar_of: Vec<Option<u16>>,
    lists: Vec<ListSlot>,
    list_of: Vec<Option<u16>>,
    ops: Vec<ROp>,
    patches: Vec<(usize, u32, bool)>,
    marks: HashMap<usize, u32>,
    expected_depth: HashMap<usize, usize>,
    overflow: bool,
}

impl Sim {
    fn new(entry: &[Kind]) -> Self {
        Sim {
            kinds: entry.to_vec(),
            stack: Vec::new(),
            scalars: Vec::new(),
            scalar_of: vec![None; entry.len()],
            lists: Vec::new(),
            list_of: vec![None; entry.len()],
            ops: Vec::new(),
            patches: Vec::new(),
            marks: HashMap::new(),
            expected_depth: HashMap::new(),
            overflow: false,
        }
    }

    fn record_target_depth(&mut self, target: usize, depth: usize) -> Option<()> {
        if let Some(&prev) = self.expected_depth.get(&target) {
            if prev != depth {
                return None;
            }
        } else {
            self.expected_depth.insert(target, depth);
        }
        Some(())
    }

    fn mark(&mut self, ip: usize) -> Option<()> {
        if let Some(&depth) = self.expected_depth.get(&ip) {
            if self.stack.len() != depth {
                return None;
            }
        } else {
            self.expected_depth.insert(ip, self.stack.len());
        }
        let target = self.ops.len() as u32;
        self.marks.insert(ip, target);
        let mut keep = Vec::new();
        for (idx, dest, is_jump) in self.patches.drain(..) {
            if dest == ip as u32 {
                self.ops[idx] = if is_jump {
                    ROp::Jump(target)
                } else {
                    ROp::BranchFalse(target)
                };
            } else {
                keep.push((idx, dest, is_jump));
            }
        }
        self.patches = keep;
        Some(())
    }

    fn emit_jump(&mut self, target: usize, is_jump: bool) -> Option<()> {
        self.record_target_depth(target, self.stack.len())?;
        if let Some(&resolved) = self.marks.get(&target) {
            self.ops.push(if is_jump { ROp::Jump(resolved) } else { ROp::BranchFalse(resolved) });
        } else {
            let placeholder = self.ops.len();
            self.ops.push(if is_jump { ROp::Jump(0) } else { ROp::BranchFalse(0) });
            self.patches.push((placeholder, target as u32, is_jump));
        }
        Some(())
    }

    fn push(&mut self, kind: Kind, id: u16) {
        if self.stack.len() >= MAX_STACK {
            self.overflow = true;
            return;
        }
        self.stack.push(SVal { kind, id });
    }

    fn pop(&mut self) -> Option<SVal> {
        self.stack.pop()
    }

    fn pop_scalar(&mut self, kind: SlotKind) -> Option<()> {
        (self.pop()?.kind == Kind::Scalar(kind)).then_some(())
    }

    fn scalar_id(&mut self, slot: usize, kind: SlotKind, written: bool) -> Option<u16> {
        if let Some(id) = self.scalar_of[slot] {
            if self.scalars[id as usize].kind != kind {
                return None;
            }
            if written {
                self.scalars[id as usize].written = true;
            }
            return Some(id);
        }
        if self.scalars.len() >= MAX_SCALARS {
            return None;
        }
        let id = u16::try_from(self.scalars.len()).ok()?;
        self.scalars.push(ScalarSlot { slot, kind, written });
        self.scalar_of[slot] = Some(id);
        Some(id)
    }

    fn list_id(&mut self, slot: usize) -> Option<u16> {
        if let Some(id) = self.list_of[slot] {
            return Some(id);
        }
        let Kind::List(kind) = *self.kinds.get(slot)? else {
            return None;
        };
        let id = u16::try_from(self.lists.len()).ok()?;
        self.lists.push(ListSlot { slot, kind });
        self.list_of[slot] = Some(id);
        Some(id)
    }

    fn binary(&mut self, op: FastBinaryOp) -> Option<()> {
        let right = self.pop()?;
        let left = self.pop()?;
        let result = match (op, left.kind, right.kind) {
            (FastBinaryOp::Eq | FastBinaryOp::Ne, a, b) if matches!(a, Kind::Scalar(_)) && a == b => Kind::Scalar(SlotKind::Bool),
            (FastBinaryOp::Lt | FastBinaryOp::Le | FastBinaryOp::Gt | FastBinaryOp::Ge, Kind::Scalar(SlotKind::Int), Kind::Scalar(SlotKind::Int)) => Kind::Scalar(SlotKind::Bool),
            (
                FastBinaryOp::Add
                | FastBinaryOp::Sub
                | FastBinaryOp::Mul
                | FastBinaryOp::Div
                | FastBinaryOp::Mod
                | FastBinaryOp::BitAnd
                | FastBinaryOp::BitOr
                | FastBinaryOp::BitXor
                | FastBinaryOp::Shl
                | FastBinaryOp::Shr
                | FastBinaryOp::WrapAdd
                | FastBinaryOp::WrapSub
                | FastBinaryOp::WrapMul,
                Kind::Scalar(SlotKind::Int),
                Kind::Scalar(SlotKind::Int),
            ) => Kind::Scalar(SlotKind::Int),
            _ => return None,
        };
        self.ops.push(ROp::Bin(op));
        self.push(result, NO_ID);
        Some(())
    }

    fn step(&mut self, op: &Op, header: usize, exit: usize) -> Option<()> {
        match op {
            Op::PushInt(n) => {
                self.push(Kind::Scalar(SlotKind::Int), NO_ID);
                self.ops.push(ROp::Push(*n));
            }
            Op::PushTypedInt(n, NumKind::I64) => {
                self.push(Kind::Scalar(SlotKind::Int), NO_ID);
                self.ops.push(ROp::Push(*n as i64));
            }
            Op::PushBool(b) => {
                self.push(Kind::Scalar(SlotKind::Bool), NO_ID);
                self.ops.push(ROp::Push(i64::from(*b)));
            }
            Op::Load(slot) => {
                let kind = *self.kinds.get(*slot)?;
                match kind {
                    Kind::Scalar(k) => {
                        let id = self.scalar_id(*slot, k, false)?;
                        self.ops.push(ROp::Load(id));
                        self.push(kind, id);
                    }
                    Kind::List(_) => {
                        let id = self.list_id(*slot)?;
                        self.push(kind, id);
                    }
                    _ => return None,
                }
            }
            Op::Store(slot) => {
                let value = self.pop()?;
                let Kind::Scalar(kind) = value.kind else {
                    return None;
                };
                if *self.kinds.get(*slot)? != Kind::Scalar(kind) {
                    return None;
                }
                let id = self.scalar_id(*slot, kind, true)?;
                self.ops.push(ROp::Store(id));
            }
            Op::Pop => {
                let value = self.pop()?;
                match value.kind {
                    Kind::Scalar(_) => self.ops.push(ROp::Drop),
                    Kind::List(_) | Kind::Void => {}
                    Kind::Other => return None,
                }
            }
            Op::Neg => {
                self.pop_scalar(SlotKind::Int)?;
                self.ops.push(ROp::Neg);
                self.push(Kind::Scalar(SlotKind::Int), NO_ID);
            }
            Op::Not => {
                self.pop_scalar(SlotKind::Bool)?;
                self.ops.push(ROp::Not);
                self.push(Kind::Scalar(SlotKind::Bool), NO_ID);
            }
            Op::Len => {
                let info = self.pop()?;
                let Kind::List(_) = info.kind else {
                    return None;
                };
                (info.id != NO_ID).then_some(())?;
                self.ops.push(ROp::ListLen(info.id));
                self.push(Kind::Scalar(SlotKind::Int), NO_ID);
            }
            Op::Index => {
                self.pop_scalar(SlotKind::Int)?;
                let info = self.pop()?;
                let Kind::List(lk) = info.kind else {
                    return None;
                };
                (info.id != NO_ID).then_some(())?;
                self.ops.push(ROp::GetIdx(info.id));
                self.push(Kind::Scalar(lk.element()), NO_ID);
            }
            Op::IndexSet => {
                let value = self.pop()?;
                self.pop_scalar(SlotKind::Int)?;
                let info = self.pop()?;
                let Kind::List(lk) = info.kind else {
                    return None;
                };
                (info.id != NO_ID).then_some(())?;
                (value.kind == Kind::Scalar(lk.element())).then_some(())?;
                self.ops.push(ROp::SetIdx(info.id));
            }
            Op::ListPush => {
                let value = self.pop()?;
                let info = self.pop()?;
                let Kind::List(lk) = info.kind else {
                    return None;
                };
                (info.id != NO_ID).then_some(())?;
                (value.kind == Kind::Scalar(lk.element())).then_some(())?;
                self.ops.push(ROp::PushElem(info.id));
                self.push(Kind::Void, NO_ID);
            }
            Op::Jump(t) => {
                if *t < header || *t > exit {
                    return None;
                }
                self.emit_jump(*t, true)?;
            }
            Op::JumpIfFalse(t) => {
                self.pop_scalar(SlotKind::Bool)?;
                if *t < header || *t > exit {
                    return None;
                }
                self.emit_jump(*t, false)?;
            }
            op => {
                let op = FastBinaryOp::from_op(op)?;
                self.binary(op)?;
            }
        }
        Some(())
    }
}

fn build_region(code: &[Op], entry: &[Kind], header: usize) -> Option<Region> {
    let back = (header + 1..code.len()).rfind(|&i| matches!(code[i], Op::Jump(t) if t == header))?;
    if has_external_entry(code, header, back) {
        return None;
    }
    let exit = back + 1;
    let mut sim = Sim::new(entry);
    for i in header..=back {
        sim.mark(i)?;
        sim.step(&code[i], header, exit)?;
    }
    sim.mark(exit)?;
    if !sim.stack.is_empty() || !sim.patches.is_empty() || sim.overflow || sim.scalars.len() > MAX_SCALARS {
        return None;
    }
    Some(Region {
        exit,
        ops: sim.ops.into_boxed_slice(),
        scalar_slots: sim.scalars.into_boxed_slice(),
        list_slots: sim.lists.into_boxed_slice(),
    })
}

pub(crate) fn build(code: &[Op], locals: &[Type]) -> Option<Table> {
    let n = code.len();
    if n == 0 {
        return None;
    }
    let entry: Vec<Kind> = locals.iter().map(kind_of).collect();
    let mut candidates: Vec<usize> = code
        .iter()
        .enumerate()
        .filter_map(|(i, op)| match op {
            Op::Jump(t) if *t < i => Some(*t),
            _ => None,
        })
        .collect();
    candidates.sort_unstable();
    candidates.dedup();
    let mut regions: Vec<Region> = Vec::new();
    let mut at = HashMap::new();
    let mut ip = 0usize;
    while ip < n {
        if candidates.binary_search(&ip).is_ok() {
            if let Some(region) = build_region(code, &entry, ip) {
                let exit = region.exit;
                at.insert(ip, regions.len() as u32);
                regions.push(region);
                ip = exit;
                continue;
            }
        }
        ip += 1;
    }
    if regions.is_empty() {
        return None;
    }
    Some(Table { regions, at })
}

type NumList = Arc<Mutex<Vec<Val>>>;

#[inline(always)]
fn eval_ops(
    ops: &[ROp],
    scalars: &mut [i64; MAX_SCALARS],
    lists: &mut [MutexGuard<'_, Vec<Val>>],
    list_map: &[usize],
    list_kinds: &[ListKind],
) -> Result<(), RuntimeTrap> {
    let mut vals = [0i64; MAX_STACK];
    let mut sp = 0usize;
    let mut ip = 0usize;
    let len = ops.len();
    while ip < len {
        match ops[ip] {
            ROp::Push(n) => {
                vals[sp] = n;
                sp += 1;
            }
            ROp::Load(id) => {
                vals[sp] = scalars[id as usize];
                sp += 1;
            }
            ROp::Store(id) => {
                sp -= 1;
                scalars[id as usize] = vals[sp];
            }
            ROp::Bin(op) => {
                sp -= 1;
                let b = vals[sp];
                let a = vals[sp - 1];
                vals[sp - 1] = op.eval(a, b).map_err(RuntimeTrap::error)?;
            }
            ROp::Neg => {
                let n = vals[sp - 1];
                vals[sp - 1] = n.checked_neg().ok_or_else(|| RuntimeTrap::error("integer overflow in unary `-`"))?;
            }
            ROp::Not => {
                vals[sp - 1] = i64::from(vals[sp - 1] == 0);
            }
            ROp::Drop => {
                sp -= 1;
            }
            ROp::ListLen(id) => {
                let g = &lists[list_map[id as usize]];
                vals[sp] = g.len() as i64;
                sp += 1;
            }
            ROp::GetIdx(id) => {
                let index = vals[sp - 1];
                let g = &lists[list_map[id as usize]];
                let kind = list_kinds[id as usize];
                let val = usize::try_from(index)
                    .ok()
                    .and_then(|i| g.get(i))
                    .map(|v| kind.readable(v))
                    .transpose()?
                    .ok_or_else(|| RuntimeTrap::invalid_access(index, g.len()))?;
                vals[sp - 1] = val;
            }
            ROp::SetIdx(id) => {
                sp -= 2;
                let index = vals[sp];
                let value = vals[sp + 1];
                let g = &mut lists[list_map[id as usize]];
                let kind = list_kinds[id as usize];
                let glen = g.len();
                let idx = usize::try_from(index)
                    .ok()
                    .filter(|i| *i < glen)
                    .ok_or_else(|| RuntimeTrap::invalid_access(index, glen))?;
                g[idx] = kind.writable(value);
            }
            ROp::PushElem(id) => {
                sp -= 1;
                let value = vals[sp];
                let g = &mut lists[list_map[id as usize]];
                let kind = list_kinds[id as usize];
                g.push(kind.writable(value));
            }
            ROp::Jump(target) => {
                ip = target as usize;
                continue;
            }
            ROp::BranchFalse(target) => {
                sp -= 1;
                if vals[sp] == 0 {
                    ip = target as usize;
                    continue;
                }
            }
        }
        ip += 1;
    }
    Ok(())
}

impl Region {
    pub(crate) fn run(&self, locals: &mut [Val]) -> Result<bool, RuntimeTrap> {
        let mut scalars = [0i64; MAX_SCALARS];
        for (id, spec) in self.scalar_slots.iter().enumerate() {
            scalars[id] = spec
                .kind
                .unpack(&locals[spec.slot])
                .ok_or_else(|| RuntimeTrap::error("loop fast path type mismatch"))?;
        }
        let mut arcs: Vec<NumList> = Vec::with_capacity(self.list_slots.len());
        let mut list_map: Vec<usize> = Vec::with_capacity(self.list_slots.len());
        let mut list_kinds: Vec<ListKind> = Vec::with_capacity(self.list_slots.len());
        for spec in self.list_slots.iter() {
            let Val::List(items) = &locals[spec.slot] else {
                if matches!(locals[spec.slot], Val::ArenaList(_)) {
                    return Ok(false);
                }
                return Err(RuntimeTrap::error("loop fast path type mismatch"));
            };
            if let Some(pos) = arcs.iter().position(|a| Arc::ptr_eq(a, items)) {
                list_map.push(pos);
            } else {
                list_map.push(arcs.len());
                arcs.push(Arc::clone(items));
            }
            list_kinds.push(spec.kind);
        }
        let mut guards: Vec<MutexGuard<'_, Vec<Val>>> = Vec::with_capacity(arcs.len());
        for a in &arcs {
            guards.push(a.lock().unwrap_or_else(|e| e.into_inner()));
        }
        let outcome = eval_ops(&self.ops, &mut scalars, &mut guards, &list_map, &list_kinds);
        drop(guards);
        for (id, spec) in self.scalar_slots.iter().enumerate() {
            if spec.written {
                locals[spec.slot] = spec.kind.pack(scalars[id]);
            }
        }
        outcome.map(|()| true)
    }
}
