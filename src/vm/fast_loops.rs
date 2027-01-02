use super::lexical_arena::{self, ArenaList};
use super::{Arena, FastBinaryOp, NumKind, Op, RuntimeTrap, Val};
use crate::ast::Type;
use std::mem::size_of;
use std::sync::{Arc, Mutex, MutexGuard};

const WORD: usize = size_of::<usize>();
const MAX_STACK: usize = 48;
const MAX_REGS: usize = 128;
const MAX_LISTS: usize = 16;
const NO_REGION: u32 = u32::MAX;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SlotKind {
    Int,
    U8,
    Bool,
}

impl SlotKind {
    fn unpack(self, val: &Val) -> Option<i64> {
        match (self, val) {
            (SlotKind::Int, Val::Int(n)) => Some(*n),
            (SlotKind::U8, Val::U8(n)) => Some(i64::from(*n)),
            (SlotKind::Bool, Val::Bool(b)) => Some(i64::from(*b)),
            (_, Val::Void) => Some(0),
            _ => None,
        }
    }

    fn pack(self, n: i64) -> Val {
        match self {
            SlotKind::Int => Val::Int(n),
            SlotKind::U8 => Val::U8(n as u8),
            SlotKind::Bool => Val::Bool(n != 0),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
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
            ListKind::Int => SlotKind::Int,
            ListKind::U8 => SlotKind::U8,
            ListKind::Bool => SlotKind::Bool,
        }
    }

    fn matches_arena_type(self, ty: &Type) -> bool {
        matches!(
            (self, ty),
            (ListKind::Int, Type::I64)
                | (ListKind::U8, Type::U8)
                | (ListKind::Bool, Type::Bool)
        )
    }

    #[inline(always)]
    fn readable(self, val: &Val) -> Result<i64, RuntimeTrap> {
        match (self, val) {
            (ListKind::Int, Val::Int(n)) => Ok(*n),
            (ListKind::U8, Val::U8(n)) => Ok(i64::from(*n)),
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
        Type::U8 => Kind::Scalar(SlotKind::U8),
        Type::Bool => Kind::Scalar(SlotKind::Bool),
        other => match ListKind::of(other) {
            Some(lk) => Kind::List(lk),
            None => Kind::Other,
        },
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Recip {
    divisor: u64,
    magic: u64,
    shift: u8,
}

impl Recip {
    fn new(divisor: i64) -> Option<Self> {
        if divisor < 2 {
            return None;
        }
        let d = divisor as u64;
        if d.is_power_of_two() {
            return Some(Self {
                divisor: d,
                magic: 0,
                shift: d.trailing_zeros() as u8,
            });
        }
        let k = (63 - d.leading_zeros()) as u8;
        let magic = (((1u128 << (64 + u32::from(k))) / u128::from(d)) + 1) as u64;
        Some(Self {
            divisor: d,
            magic,
            shift: k,
        })
    }

    #[inline(always)]
    fn div_u64(self, u: u64) -> u64 {
        if self.magic == 0 {
            u >> self.shift
        } else {
            (((u128::from(u) * u128::from(self.magic)) >> 64) as u64) >> self.shift
        }
    }

    #[inline(always)]
    fn rem_u64(self, u: u64) -> u64 {
        if self.magic == 0 {
            u & (self.divisor - 1)
        } else {
            let q = (((u128::from(u) * u128::from(self.magic)) >> 64) as u64) >> self.shift;
            u - q * self.divisor
        }
    }

    #[inline(always)]
    fn div(self, a: i64) -> i64 {
        if a >= 0 {
            self.div_u64(a as u64) as i64
        } else {
            -(self.div_u64(a.unsigned_abs()) as i64)
        }
    }

    #[inline(always)]
    fn rem(self, a: i64) -> i64 {
        if a >= 0 {
            self.rem_u64(a as u64) as i64
        } else {
            -(self.rem_u64(a.unsigned_abs()) as i64)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct ScalarSlot {
    slot: usize,
    kind: SlotKind,
    written: bool,
}

#[derive(Clone, Copy, Debug)]
struct ListSlot {
    slot: usize,
    kind: ListKind,
}

#[derive(Clone, Copy, Debug)]
enum RegOp {
    MovImm(u16, i64),
    Mov(u16, u16),
    Add(u16, u16, u16),
    Sub(u16, u16, u16),
    Mul(u16, u16, u16),
    Div(u16, u16, u16),
    Mod(u16, u16, u16),
    BitAnd(u16, u16, u16),
    BitOr(u16, u16, u16),
    BitXor(u16, u16, u16),
    Shl(u16, u16, u16),
    Shr(u16, u16, u16),
    WrapAdd(u16, u16, u16),
    WrapSub(u16, u16, u16),
    WrapMul(u16, u16, u16),
    Eq(u16, u16, u16),
    Ne(u16, u16, u16),
    Lt(u16, u16, u16),
    Le(u16, u16, u16),
    Gt(u16, u16, u16),
    Ge(u16, u16, u16),
    AddImm(u16, u16, i64),
    SubImm(u16, u16, i64),
    MulImm(u16, u16, i64),
    WrapAddImm(u16, u16, i64),
    WrapSubImm(u16, u16, i64),
    WrapMulImm(u16, u16, i64),
    BitAndImm(u16, u16, i64),
    BitOrImm(u16, u16, i64),
    BitXorImm(u16, u16, i64),
    ShlImm(u16, u16, u32),
    ShrImm(u16, u16, u32),
    DivConst(u16, u16, u16),
    ModConst(u16, u16, u16),
    Neg(u16, u16),
    Not(u16, u16),
    U8Add(u16, u16, u16),
    U8Sub(u16, u16, u16),
    U8Mul(u16, u16, u16),
    U8Div(u16, u16, u16),
    U8Mod(u16, u16, u16),
    U8BitAnd(u16, u16, u16),
    U8BitOr(u16, u16, u16),
    U8BitXor(u16, u16, u16),
    U8Shl(u16, u16, u16),
    U8Shr(u16, u16, u16),
    U8AddImm(u16, u16, u8),
    U8SubImm(u16, u16, u8),
    U8MulImm(u16, u16, u8),
    U8DivImm(u16, u16, u8),
    U8ModImm(u16, u16, u8),
    U8BitAndImm(u16, u16, u8),
    U8BitOrImm(u16, u16, u8),
    U8BitXorImm(u16, u16, u8),
    U8ShlImm(u16, u16, u8),
    U8ShrImm(u16, u16, u8),
    ListLen(u16, u16),
    GetIdx(u16, u16, u16),
    SetIdx(u16, u16, u16),
    SetIdxImm(u16, u16, i64),
    PushElem(u16, u16),
    PushElemImm(u16, i64),
    Jump(u32),
    JumpIfFalse(u16, u32),
    JumpIfTrue(u16, u32),
    JumpIfNotLt(u16, u16, u32),
    JumpIfNotLe(u16, u16, u32),
    JumpIfNotGt(u16, u16, u32),
    JumpIfNotGe(u16, u16, u32),
    JumpIfNotEq(u16, u16, u32),
    JumpIfNotNe(u16, u16, u32),
    IncLtJump(u16, u16, u32),
    AddRegLtJump(u16, u16, u16, u32),
    FillPushConst(u16, u16, u16, i64, u32),
    StrideSetConst(u16, u16, u16, u16, i64, u32),
    CountNotBool(u16, u16, u16, u16, u32),
}

impl RegOp {
    fn dst_mut(&mut self) -> Option<&mut u16> {
        match self {
            RegOp::MovImm(d, _)
            | RegOp::Mov(d, _)
            | RegOp::Add(d, _, _)
            | RegOp::Sub(d, _, _)
            | RegOp::Mul(d, _, _)
            | RegOp::Div(d, _, _)
            | RegOp::Mod(d, _, _)
            | RegOp::BitAnd(d, _, _)
            | RegOp::BitOr(d, _, _)
            | RegOp::BitXor(d, _, _)
            | RegOp::Shl(d, _, _)
            | RegOp::Shr(d, _, _)
            | RegOp::WrapAdd(d, _, _)
            | RegOp::WrapSub(d, _, _)
            | RegOp::WrapMul(d, _, _)
            | RegOp::Eq(d, _, _)
            | RegOp::Ne(d, _, _)
            | RegOp::Lt(d, _, _)
            | RegOp::Le(d, _, _)
            | RegOp::Gt(d, _, _)
            | RegOp::Ge(d, _, _)
            | RegOp::AddImm(d, _, _)
            | RegOp::SubImm(d, _, _)
            | RegOp::MulImm(d, _, _)
            | RegOp::WrapAddImm(d, _, _)
            | RegOp::WrapSubImm(d, _, _)
            | RegOp::WrapMulImm(d, _, _)
            | RegOp::BitAndImm(d, _, _)
            | RegOp::BitOrImm(d, _, _)
            | RegOp::BitXorImm(d, _, _)
            | RegOp::ShlImm(d, _, _)
            | RegOp::ShrImm(d, _, _)
            | RegOp::DivConst(d, _, _)
            | RegOp::ModConst(d, _, _)
            | RegOp::Neg(d, _)
            | RegOp::Not(d, _)
            | RegOp::U8Add(d, _, _)
            | RegOp::U8Sub(d, _, _)
            | RegOp::U8Mul(d, _, _)
            | RegOp::U8Div(d, _, _)
            | RegOp::U8Mod(d, _, _)
            | RegOp::U8BitAnd(d, _, _)
            | RegOp::U8BitOr(d, _, _)
            | RegOp::U8BitXor(d, _, _)
            | RegOp::U8Shl(d, _, _)
            | RegOp::U8Shr(d, _, _)
            | RegOp::U8AddImm(d, _, _)
            | RegOp::U8SubImm(d, _, _)
            | RegOp::U8MulImm(d, _, _)
            | RegOp::U8DivImm(d, _, _)
            | RegOp::U8ModImm(d, _, _)
            | RegOp::U8BitAndImm(d, _, _)
            | RegOp::U8BitOrImm(d, _, _)
            | RegOp::U8BitXorImm(d, _, _)
            | RegOp::U8ShlImm(d, _, _)
            | RegOp::U8ShrImm(d, _, _)
            | RegOp::ListLen(d, _)
            | RegOp::GetIdx(d, _, _) => Some(d),
            _ => None,
        }
    }

    fn jump_target(&self) -> Option<u32> {
        match *self {
            RegOp::Jump(t)
            | RegOp::JumpIfFalse(_, t)
            | RegOp::JumpIfTrue(_, t)
            | RegOp::JumpIfNotLt(_, _, t)
            | RegOp::JumpIfNotLe(_, _, t)
            | RegOp::JumpIfNotGt(_, _, t)
            | RegOp::JumpIfNotGe(_, _, t)
            | RegOp::JumpIfNotEq(_, _, t)
            | RegOp::JumpIfNotNe(_, _, t)
            | RegOp::IncLtJump(_, _, t)
            | RegOp::AddRegLtJump(_, _, _, t)
            | RegOp::FillPushConst(_, _, _, _, t)
            | RegOp::StrideSetConst(_, _, _, _, _, t)
            | RegOp::CountNotBool(_, _, _, _, t) => Some(t),
            _ => None,
        }
    }

    fn set_jump_target(&mut self, target: u32) {
        match self {
            RegOp::Jump(t)
            | RegOp::JumpIfFalse(_, t)
            | RegOp::JumpIfTrue(_, t)
            | RegOp::JumpIfNotLt(_, _, t)
            | RegOp::JumpIfNotLe(_, _, t)
            | RegOp::JumpIfNotGt(_, _, t)
            | RegOp::JumpIfNotGe(_, _, t)
            | RegOp::JumpIfNotEq(_, _, t)
            | RegOp::JumpIfNotNe(_, _, t)
            | RegOp::IncLtJump(_, _, t)
            | RegOp::AddRegLtJump(_, _, _, t)
            | RegOp::FillPushConst(_, _, _, _, t)
            | RegOp::StrideSetConst(_, _, _, _, _, t)
            | RegOp::CountNotBool(_, _, _, _, t) => *t = target,
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum FastPlan {
    AccumModConst {
        idx: u16,
        limit: u16,
        acc: u16,
        recip: Recip,
    },
    Lcg {
        idx: u16,
        limit: u16,
        state: u16,
        acc: u16,
        mul: i64,
        add: i64,
        recip: Recip,
        wrapping: bool,
    },
}

pub(crate) struct Region {
    pub(crate) exit: usize,
    ops: Box<[RegOp]>,
    recips: Box<[Recip]>,
    plan: Option<FastPlan>,
    scalar_slots: Box<[ScalarSlot]>,
    list_slots: Box<[ListSlot]>,
    traced: Box<[ListKind]>,
}

impl Region {
    pub(crate) fn trace(&self) {
        for kind in self.traced.iter() {
            let name = match kind {
                ListKind::Int => "i64",
                ListKind::U8 => "u8",
                ListKind::Bool => "bool",
            };
            eprintln!("unboxed {name}");
        }
    }
}

pub(crate) struct Table {
    regions: Box<[Region]>,
    at: Box<[u32]>,
}

impl Table {
    #[inline(always)]
    pub(crate) fn region_index(&self, ip: usize) -> Option<usize> {
        let idx = *self.at.get(ip)?;
        (idx != NO_REGION).then_some(idx as usize)
    }

    #[inline(always)]
    pub(crate) fn get(&self, idx: usize) -> &Region {
        &self.regions[idx]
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum VOp {
    Reg(u16),
    Imm(i64),
    List(u16),
    Void,
}

#[derive(Clone, Copy)]
struct VVal {
    kind: Kind,
    op: VOp,
}

struct Lowerer {
    entry: Vec<Kind>,
    num_scalars: usize,
    scalars: Vec<ScalarSlot>,
    scalar_of: Vec<Option<u16>>,
    lists: Vec<ListSlot>,
    list_of: Vec<Option<u16>>,
    stack: Vec<VVal>,
    ops: Vec<RegOp>,
    recips: Vec<Recip>,
    patches: Vec<(usize, usize)>,
    marks: Vec<Option<usize>>,
    expected: Vec<Option<Vec<Kind>>>,
    last_mark_op: usize,
}

impl Lowerer {
    fn temp_reg(&self, depth: usize) -> Option<u16> {
        let r = self.num_scalars + depth;
        if r >= MAX_REGS {
            return None;
        }
        Some(r as u16)
    }

    fn add_recip(&mut self, divisor: i64) -> Option<u16> {
        let recip = Recip::new(divisor)?;
        if let Some(pos) = self.recips.iter().position(|r| *r == recip) {
            return u16::try_from(pos).ok();
        }
        let id = u16::try_from(self.recips.len()).ok()?;
        self.recips.push(recip);
        Some(id)
    }

    fn materialize(&mut self, v: VVal, slot_depth: usize, avoid: Option<u16>) -> Option<u16> {
        match v.op {
            VOp::Reg(r) => Some(r),
            VOp::Imm(n) => {
                let mut reg = self.temp_reg(slot_depth)?;
                if avoid == Some(reg) {
                    reg = self.temp_reg(slot_depth + 1)?;
                }
                self.ops.push(RegOp::MovImm(reg, n));
                Some(reg)
            }
            VOp::List(_) | VOp::Void => None,
        }
    }

    fn spill_reg(&mut self, target_reg: u16) -> Option<()> {
        for d in 0..self.stack.len() {
            if self.stack[d].op == VOp::Reg(target_reg) {
                let dst = self.temp_reg(d)?;
                if dst != target_reg {
                    self.ops.push(RegOp::Mov(dst, target_reg));
                    self.stack[d].op = VOp::Reg(dst);
                }
            }
        }
        Some(())
    }

    fn spill_all(&mut self) -> Option<()> {
        for d in 0..self.stack.len() {
            let v = self.stack[d];
            if !matches!(v.kind, Kind::Scalar(_)) {
                return None;
            }
            let dst = self.temp_reg(d)?;
            match v.op {
                VOp::Reg(r) if r == dst => {}
                VOp::Reg(r) => {
                    self.ops.push(RegOp::Mov(dst, r));
                    self.stack[d].op = VOp::Reg(dst);
                }
                VOp::Imm(n) => {
                    self.ops.push(RegOp::MovImm(dst, n));
                    self.stack[d].op = VOp::Reg(dst);
                }
                VOp::List(_) | VOp::Void => return None,
            }
        }
        Some(())
    }

    fn record_expected(&mut self, rel: usize) -> Option<()> {
        let kinds: Vec<Kind> = self.stack.iter().map(|v| v.kind).collect();
        if let Some(prev) = &self.expected[rel] {
            if prev != &kinds {
                return None;
            }
        } else {
            self.expected[rel] = Some(kinds);
        }
        Some(())
    }

    fn emit_binary_i64(&mut self, op: FastBinaryOp, left: VVal, right: VVal) -> Option<()> {
        let result_kind = match op {
            FastBinaryOp::Eq
            | FastBinaryOp::Ne
            | FastBinaryOp::Lt
            | FastBinaryOp::Le
            | FastBinaryOp::Gt
            | FastBinaryOp::Ge => Kind::Scalar(SlotKind::Bool),
            _ => Kind::Scalar(SlotKind::Int),
        };
        if let (VOp::Imm(a), VOp::Imm(b)) = (left.op, right.op) {
            if let Ok(val) = op.eval(a, b) {
                self.stack.push(VVal {
                    kind: result_kind,
                    op: VOp::Imm(val),
                });
                return Some(());
            }
        }
        let depth = self.stack.len();
        let dst = self.temp_reg(depth)?;
        if let (VOp::Reg(a), VOp::Imm(imm)) = (left.op, right.op) {
            match op {
                FastBinaryOp::Add => {
                    self.ops.push(RegOp::AddImm(dst, a, imm));
                    self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
                    return Some(());
                }
                FastBinaryOp::Sub => {
                    self.ops.push(RegOp::SubImm(dst, a, imm));
                    self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
                    return Some(());
                }
                FastBinaryOp::Mul => {
                    self.ops.push(RegOp::MulImm(dst, a, imm));
                    self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
                    return Some(());
                }
                FastBinaryOp::WrapAdd => {
                    self.ops.push(RegOp::WrapAddImm(dst, a, imm));
                    self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
                    return Some(());
                }
                FastBinaryOp::WrapSub => {
                    self.ops.push(RegOp::WrapSubImm(dst, a, imm));
                    self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
                    return Some(());
                }
                FastBinaryOp::WrapMul => {
                    self.ops.push(RegOp::WrapMulImm(dst, a, imm));
                    self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
                    return Some(());
                }
                FastBinaryOp::BitAnd => {
                    self.ops.push(RegOp::BitAndImm(dst, a, imm));
                    self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
                    return Some(());
                }
                FastBinaryOp::BitOr => {
                    self.ops.push(RegOp::BitOrImm(dst, a, imm));
                    self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
                    return Some(());
                }
                FastBinaryOp::BitXor => {
                    self.ops.push(RegOp::BitXorImm(dst, a, imm));
                    self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
                    return Some(());
                }
                FastBinaryOp::Shl if (0..64).contains(&imm) => {
                    self.ops.push(RegOp::ShlImm(dst, a, imm as u32));
                    self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
                    return Some(());
                }
                FastBinaryOp::Shr if (0..64).contains(&imm) => {
                    self.ops.push(RegOp::ShrImm(dst, a, imm as u32));
                    self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
                    return Some(());
                }
                FastBinaryOp::Div if imm == 1 => {
                    self.stack.push(VVal { kind: result_kind, op: VOp::Reg(a) });
                    return Some(());
                }
                FastBinaryOp::Div if imm >= 2 => {
                    let rid = self.add_recip(imm)?;
                    self.ops.push(RegOp::DivConst(dst, a, rid));
                    self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
                    return Some(());
                }
                FastBinaryOp::Mod if imm == 1 => {
                    self.stack.push(VVal { kind: result_kind, op: VOp::Imm(0) });
                    return Some(());
                }
                FastBinaryOp::Mod if imm >= 2 => {
                    let rid = self.add_recip(imm)?;
                    self.ops.push(RegOp::ModConst(dst, a, rid));
                    self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
                    return Some(());
                }
                _ => {}
            }
        }
        if let (VOp::Imm(imm), VOp::Reg(b)) = (left.op, right.op) {
            match op {
                FastBinaryOp::Add => {
                    self.ops.push(RegOp::AddImm(dst, b, imm));
                    self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
                    return Some(());
                }
                FastBinaryOp::Mul => {
                    self.ops.push(RegOp::MulImm(dst, b, imm));
                    self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
                    return Some(());
                }
                FastBinaryOp::WrapAdd => {
                    self.ops.push(RegOp::WrapAddImm(dst, b, imm));
                    self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
                    return Some(());
                }
                FastBinaryOp::WrapMul => {
                    self.ops.push(RegOp::WrapMulImm(dst, b, imm));
                    self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
                    return Some(());
                }
                FastBinaryOp::BitAnd => {
                    self.ops.push(RegOp::BitAndImm(dst, b, imm));
                    self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
                    return Some(());
                }
                FastBinaryOp::BitOr => {
                    self.ops.push(RegOp::BitOrImm(dst, b, imm));
                    self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
                    return Some(());
                }
                FastBinaryOp::BitXor => {
                    self.ops.push(RegOp::BitXorImm(dst, b, imm));
                    self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
                    return Some(());
                }
                _ => {}
            }
        }
        let avoid_a = match right.op {
            VOp::Reg(r) => Some(r),
            _ => None,
        };
        let a = self.materialize(left, depth, avoid_a)?;
        let b = self.materialize(right, depth + 1, Some(a))?;
        let rop = match op {
            FastBinaryOp::Add => RegOp::Add(dst, a, b),
            FastBinaryOp::Sub => RegOp::Sub(dst, a, b),
            FastBinaryOp::Mul => RegOp::Mul(dst, a, b),
            FastBinaryOp::Div => RegOp::Div(dst, a, b),
            FastBinaryOp::Mod => RegOp::Mod(dst, a, b),
            FastBinaryOp::BitAnd => RegOp::BitAnd(dst, a, b),
            FastBinaryOp::BitOr => RegOp::BitOr(dst, a, b),
            FastBinaryOp::BitXor => RegOp::BitXor(dst, a, b),
            FastBinaryOp::Shl => RegOp::Shl(dst, a, b),
            FastBinaryOp::Shr => RegOp::Shr(dst, a, b),
            FastBinaryOp::WrapAdd => RegOp::WrapAdd(dst, a, b),
            FastBinaryOp::WrapSub => RegOp::WrapSub(dst, a, b),
            FastBinaryOp::WrapMul => RegOp::WrapMul(dst, a, b),
            FastBinaryOp::Eq => RegOp::Eq(dst, a, b),
            FastBinaryOp::Ne => RegOp::Ne(dst, a, b),
            FastBinaryOp::Lt => RegOp::Lt(dst, a, b),
            FastBinaryOp::Le => RegOp::Le(dst, a, b),
            FastBinaryOp::Gt => RegOp::Gt(dst, a, b),
            FastBinaryOp::Ge => RegOp::Ge(dst, a, b),
        };
        self.ops.push(rop);
        self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
        Some(())
    }

    fn emit_binary_u8(&mut self, op: FastBinaryOp, left: VVal, right: VVal) -> Option<()> {
        if matches!(
            op,
            FastBinaryOp::WrapAdd | FastBinaryOp::WrapSub | FastBinaryOp::WrapMul
        ) {
            return None;
        }
        let result_kind = match op {
            FastBinaryOp::Eq
            | FastBinaryOp::Ne
            | FastBinaryOp::Lt
            | FastBinaryOp::Le
            | FastBinaryOp::Gt
            | FastBinaryOp::Ge => Kind::Scalar(SlotKind::Bool),
            _ => Kind::Scalar(SlotKind::U8),
        };
        let depth = self.stack.len();
        let dst = self.temp_reg(depth)?;
        if let (VOp::Reg(a), VOp::Imm(imm)) = (left.op, right.op) {
            let b = imm as u8;
            let rop = match op {
                FastBinaryOp::Add => Some(RegOp::U8AddImm(dst, a, b)),
                FastBinaryOp::Sub => Some(RegOp::U8SubImm(dst, a, b)),
                FastBinaryOp::Mul => Some(RegOp::U8MulImm(dst, a, b)),
                FastBinaryOp::Div => Some(RegOp::U8DivImm(dst, a, b)),
                FastBinaryOp::Mod => Some(RegOp::U8ModImm(dst, a, b)),
                FastBinaryOp::BitAnd => Some(RegOp::U8BitAndImm(dst, a, b)),
                FastBinaryOp::BitOr => Some(RegOp::U8BitOrImm(dst, a, b)),
                FastBinaryOp::BitXor => Some(RegOp::U8BitXorImm(dst, a, b)),
                FastBinaryOp::Shl => Some(RegOp::U8ShlImm(dst, a, b)),
                FastBinaryOp::Shr => Some(RegOp::U8ShrImm(dst, a, b)),
                _ => None,
            };
            if let Some(rop) = rop {
                self.ops.push(rop);
                self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
                return Some(());
            }
        }
        let avoid_a = match right.op {
            VOp::Reg(r) => Some(r),
            _ => None,
        };
        let a = self.materialize(left, depth, avoid_a)?;
        let b = self.materialize(right, depth + 1, Some(a))?;
        let rop = match op {
            FastBinaryOp::Add => RegOp::U8Add(dst, a, b),
            FastBinaryOp::Sub => RegOp::U8Sub(dst, a, b),
            FastBinaryOp::Mul => RegOp::U8Mul(dst, a, b),
            FastBinaryOp::Div => RegOp::U8Div(dst, a, b),
            FastBinaryOp::Mod => RegOp::U8Mod(dst, a, b),
            FastBinaryOp::BitAnd => RegOp::U8BitAnd(dst, a, b),
            FastBinaryOp::BitOr => RegOp::U8BitOr(dst, a, b),
            FastBinaryOp::BitXor => RegOp::U8BitXor(dst, a, b),
            FastBinaryOp::Shl => RegOp::U8Shl(dst, a, b),
            FastBinaryOp::Shr => RegOp::U8Shr(dst, a, b),
            FastBinaryOp::Eq => RegOp::Eq(dst, a, b),
            FastBinaryOp::Ne => RegOp::Ne(dst, a, b),
            FastBinaryOp::Lt => RegOp::Lt(dst, a, b),
            FastBinaryOp::Le => RegOp::Le(dst, a, b),
            FastBinaryOp::Gt => RegOp::Gt(dst, a, b),
            FastBinaryOp::Ge => RegOp::Ge(dst, a, b),
            _ => return None,
        };
        self.ops.push(rop);
        self.stack.push(VVal { kind: result_kind, op: VOp::Reg(dst) });
        Some(())
    }

    fn emit_binary(&mut self, op: FastBinaryOp) -> Option<()> {
        let right = self.stack.pop()?;
        let left = self.stack.pop()?;
        match (left.kind, right.kind) {
            (Kind::Scalar(SlotKind::Int), Kind::Scalar(SlotKind::Int)) => {
                self.emit_binary_i64(op, left, right)
            }
            (Kind::Scalar(SlotKind::U8), Kind::Scalar(SlotKind::U8)) => {
                self.emit_binary_u8(op, left, right)
            }
            (Kind::Scalar(SlotKind::Bool), Kind::Scalar(SlotKind::Bool))
                if matches!(op, FastBinaryOp::Eq | FastBinaryOp::Ne) =>
            {
                self.emit_binary_i64(op, left, right)
            }
            _ => None,
        }
    }

    fn step(&mut self, op: &Op, header: usize, exit: usize) -> Option<bool> {
        if self.stack.len() >= MAX_STACK {
            return None;
        }
        match op {
            Op::PushInt(n) => {
                self.stack.push(VVal {
                    kind: Kind::Scalar(SlotKind::Int),
                    op: VOp::Imm(*n),
                });
            }
            Op::PushTypedInt(n, NumKind::I64) => {
                self.stack.push(VVal {
                    kind: Kind::Scalar(SlotKind::Int),
                    op: VOp::Imm(*n as i64),
                });
            }
            Op::PushTypedInt(n, NumKind::U8) => {
                self.stack.push(VVal {
                    kind: Kind::Scalar(SlotKind::U8),
                    op: VOp::Imm(i64::from(*n as u8)),
                });
            }
            Op::PushTypedInt(_, _) => return None,
            Op::PushBool(b) => {
                self.stack.push(VVal {
                    kind: Kind::Scalar(SlotKind::Bool),
                    op: VOp::Imm(i64::from(*b)),
                });
            }
            Op::Load(slot) => {
                let kind = *self.entry.get(*slot)?;
                match kind {
                    Kind::Scalar(_) => {
                        let id = self.scalar_of[*slot]?;
                        self.stack.push(VVal { kind, op: VOp::Reg(id) });
                    }
                    Kind::List(_) => {
                        let id = self.list_of[*slot]?;
                        self.stack.push(VVal { kind, op: VOp::List(id) });
                    }
                    _ => return None,
                }
            }
            Op::Store(slot) => {
                let value = self.stack.pop()?;
                let Kind::Scalar(sk) = value.kind else {
                    return None;
                };
                if *self.entry.get(*slot)? != Kind::Scalar(sk) {
                    return None;
                }
                let dst = self.scalar_of[*slot]?;
                self.spill_reg(dst)?;
                match value.op {
                    VOp::Reg(src) if src == dst => {}
                    VOp::Reg(src) => {
                        let top_tmp = self.temp_reg(self.stack.len())?;
                        let can_redirect = src == top_tmp
                            && self.ops.len() > self.last_mark_op
                            && self.stack.iter().all(|v| v.op != VOp::Reg(src));
                        if can_redirect {
                            if let Some(last) = self.ops.last_mut() {
                                if let Some(d) = last.dst_mut() {
                                    if *d == src {
                                        *d = dst;
                                    } else {
                                        self.ops.push(RegOp::Mov(dst, src));
                                    }
                                } else {
                                    self.ops.push(RegOp::Mov(dst, src));
                                }
                            } else {
                                self.ops.push(RegOp::Mov(dst, src));
                            }
                        } else {
                            self.ops.push(RegOp::Mov(dst, src));
                        }
                    }
                    VOp::Imm(n) => {
                        self.ops.push(RegOp::MovImm(dst, n));
                    }
                    VOp::List(_) | VOp::Void => return None,
                }
                self.scalars[dst as usize].written = true;
            }
            Op::Dup => {
                let top = *self.stack.last()?;
                self.stack.push(top);
            }
            Op::Pop => {
                let value = self.stack.pop()?;
                if matches!(value.kind, Kind::Other) {
                    return None;
                }
            }
            Op::Cast(NumKind::U8) => {
                let value = self.stack.pop()?;
                match value.kind {
                    Kind::Scalar(SlotKind::U8) => self.stack.push(value),
                    Kind::Scalar(SlotKind::Int) => match value.op {
                        VOp::Imm(n) => self.stack.push(VVal {
                            kind: Kind::Scalar(SlotKind::U8),
                            op: VOp::Imm(i64::from(n as u8)),
                        }),
                        VOp::Reg(r) => {
                            let dst = self.temp_reg(self.stack.len())?;
                            self.ops.push(RegOp::BitAndImm(dst, r, 255));
                            self.stack.push(VVal {
                                kind: Kind::Scalar(SlotKind::U8),
                                op: VOp::Reg(dst),
                            });
                        }
                        VOp::List(_) | VOp::Void => return None,
                    },
                    _ => return None,
                }
            }
            Op::Cast(NumKind::I64) => {
                let value = self.stack.pop()?;
                match value.kind {
                    Kind::Scalar(SlotKind::Int | SlotKind::U8) => {
                        self.stack.push(VVal {
                            kind: Kind::Scalar(SlotKind::Int),
                            op: value.op,
                        });
                    }
                    _ => return None,
                }
            }
            Op::Cast(_) => return None,
            Op::Neg => {
                let value = self.stack.pop()?;
                if value.kind != Kind::Scalar(SlotKind::Int) {
                    return None;
                }
                if let VOp::Imm(n) = value.op {
                    if let Some(neg) = n.checked_neg() {
                        self.stack.push(VVal {
                            kind: Kind::Scalar(SlotKind::Int),
                            op: VOp::Imm(neg),
                        });
                        return Some(true);
                    }
                }
                let depth = self.stack.len();
                let src = self.materialize(value, depth, None)?;
                let dst = self.temp_reg(depth)?;
                self.ops.push(RegOp::Neg(dst, src));
                self.stack.push(VVal {
                    kind: Kind::Scalar(SlotKind::Int),
                    op: VOp::Reg(dst),
                });
            }
            Op::Not => {
                let value = self.stack.pop()?;
                if value.kind != Kind::Scalar(SlotKind::Bool) {
                    return None;
                }
                if let VOp::Imm(n) = value.op {
                    self.stack.push(VVal {
                        kind: Kind::Scalar(SlotKind::Bool),
                        op: VOp::Imm(i64::from(n == 0)),
                    });
                    return Some(true);
                }
                let depth = self.stack.len();
                let src = self.materialize(value, depth, None)?;
                let dst = self.temp_reg(depth)?;
                self.ops.push(RegOp::Not(dst, src));
                self.stack.push(VVal {
                    kind: Kind::Scalar(SlotKind::Bool),
                    op: VOp::Reg(dst),
                });
            }
            Op::Len => {
                let list = self.stack.pop()?;
                let (Kind::List(_), VOp::List(id)) = (list.kind, list.op) else {
                    return None;
                };
                let dst = self.temp_reg(self.stack.len())?;
                self.ops.push(RegOp::ListLen(dst, id));
                self.stack.push(VVal {
                    kind: Kind::Scalar(SlotKind::Int),
                    op: VOp::Reg(dst),
                });
            }
            Op::Index => {
                let index = self.stack.pop()?;
                if index.kind != Kind::Scalar(SlotKind::Int) {
                    return None;
                }
                let list = self.stack.pop()?;
                let (Kind::List(lk), VOp::List(id)) = (list.kind, list.op) else {
                    return None;
                };
                let depth = self.stack.len();
                let idx_reg = self.materialize(index, depth, None)?;
                let dst = self.temp_reg(depth)?;
                self.ops.push(RegOp::GetIdx(dst, id, idx_reg));
                self.stack.push(VVal {
                    kind: Kind::Scalar(lk.element()),
                    op: VOp::Reg(dst),
                });
            }
            Op::IndexSet => {
                let value = self.stack.pop()?;
                let index = self.stack.pop()?;
                if index.kind != Kind::Scalar(SlotKind::Int) {
                    return None;
                }
                let list = self.stack.pop()?;
                let (Kind::List(lk), VOp::List(id)) = (list.kind, list.op) else {
                    return None;
                };
                if value.kind != Kind::Scalar(lk.element()) {
                    return None;
                }
                let depth = self.stack.len();
                let avoid_idx = match value.op {
                    VOp::Reg(r) => Some(r),
                    _ => None,
                };
                let idx_reg = self.materialize(index, depth, avoid_idx)?;
                match value.op {
                    VOp::Imm(n) => self.ops.push(RegOp::SetIdxImm(id, idx_reg, n)),
                    VOp::Reg(vreg) => self.ops.push(RegOp::SetIdx(id, idx_reg, vreg)),
                    VOp::List(_) | VOp::Void => return None,
                }
            }
            Op::ListPush => {
                let value = self.stack.pop()?;
                let list = self.stack.pop()?;
                let (Kind::List(lk), VOp::List(id)) = (list.kind, list.op) else {
                    return None;
                };
                if value.kind != Kind::Scalar(lk.element()) {
                    return None;
                }
                match value.op {
                    VOp::Imm(n) => self.ops.push(RegOp::PushElemImm(id, n)),
                    VOp::Reg(vreg) => self.ops.push(RegOp::PushElem(id, vreg)),
                    VOp::List(_) | VOp::Void => return None,
                }
                self.stack.push(VVal {
                    kind: Kind::Void,
                    op: VOp::Void,
                });
            }
            Op::Jump(t) => {
                if *t < header || *t > exit {
                    return None;
                }
                self.spill_all()?;
                let rel = *t - header;
                self.record_expected(rel)?;
                let pos = self.ops.len();
                self.ops.push(RegOp::Jump(0));
                self.patches.push((pos, rel));
                return Some(false);
            }
            Op::JumpIfFalse(t) => {
                if *t < header || *t > exit {
                    return None;
                }
                let cond = self.stack.pop()?;
                if cond.kind != Kind::Scalar(SlotKind::Bool) {
                    return None;
                }
                let rel = *t - header;
                if self.stack.is_empty()
                    && self.ops.len() > self.last_mark_op
                    && let VOp::Reg(cond_reg) = cond.op
                    && cond_reg == self.temp_reg(0)?
                {
                    let fused = match self.ops.last().copied() {
                        Some(RegOp::Lt(d, a, b)) if d == cond_reg => Some(RegOp::JumpIfNotLt(a, b, 0)),
                        Some(RegOp::Le(d, a, b)) if d == cond_reg => Some(RegOp::JumpIfNotLe(a, b, 0)),
                        Some(RegOp::Gt(d, a, b)) if d == cond_reg => Some(RegOp::JumpIfNotGt(a, b, 0)),
                        Some(RegOp::Ge(d, a, b)) if d == cond_reg => Some(RegOp::JumpIfNotGe(a, b, 0)),
                        Some(RegOp::Eq(d, a, b)) if d == cond_reg => Some(RegOp::JumpIfNotEq(a, b, 0)),
                        Some(RegOp::Ne(d, a, b)) if d == cond_reg => Some(RegOp::JumpIfNotNe(a, b, 0)),
                        Some(RegOp::Not(d, a)) if d == cond_reg => Some(RegOp::JumpIfTrue(a, 0)),
                        _ => None,
                    };
                    if let Some(rop) = fused {
                        self.ops.pop();
                        self.record_expected(rel)?;
                        let pos = self.ops.len();
                        self.ops.push(rop);
                        self.patches.push((pos, rel));
                        return Some(true);
                    }
                }
                let cond_reg = match cond.op {
                    VOp::Imm(0) => {
                        self.spill_all()?;
                        self.record_expected(rel)?;
                        let pos = self.ops.len();
                        self.ops.push(RegOp::Jump(0));
                        self.patches.push((pos, rel));
                        return Some(false);
                    }
                    VOp::Imm(_) => {
                        self.spill_all()?;
                        self.record_expected(rel)?;
                        return Some(true);
                    }
                    VOp::Reg(r) => {
                        let keep = if self.stack.iter().any(|v| v.op == VOp::Reg(r)) || (r as usize) < self.num_scalars {
                            r
                        } else {
                            let tmp = self.temp_reg(self.stack.len())?;
                            if r != tmp {
                                self.ops.push(RegOp::Mov(tmp, r));
                                tmp
                            } else {
                                r
                            }
                        };
                        self.spill_all()?;
                        keep
                    }
                    VOp::List(_) | VOp::Void => return None,
                };
                self.record_expected(rel)?;
                let pos = self.ops.len();
                self.ops.push(RegOp::JumpIfFalse(cond_reg, 0));
                self.patches.push((pos, rel));
            }
            op => {
                let bop = FastBinaryOp::from_op(op)?;
                self.emit_binary(bop)?;
            }
        }
        Some(true)
    }
}

fn detect_plan(ops: &[RegOp], recips: &[Recip], num_scalars: usize, num_lists: usize) -> Option<FastPlan> {
    if num_lists != 0 {
        return None;
    }
    let ns = num_scalars as u16;
    if ops.len() == 5 {
        if let (
            RegOp::JumpIfNotLt(idx, limit, 5),
            RegOp::ModConst(tmp, idx2, rid),
            RegOp::Add(acc, a, b),
            RegOp::AddImm(idx3, idx4, 1),
            RegOp::Jump(0),
        ) = (ops[0], ops[1], ops[2], ops[3], ops[4])
        {
            let matches_add = (a == acc && b == tmp) || (a == tmp && b == acc);
            if idx2 == idx
                && idx3 == idx
                && idx4 == idx
                && matches_add
                && idx != limit
                && acc != idx
                && acc != limit
                && tmp >= ns
            {
                return Some(FastPlan::AccumModConst {
                    idx,
                    limit,
                    acc,
                    recip: recips[rid as usize],
                });
            }
        }
    }
    if ops.len() == 7 {
        if let (
            RegOp::JumpIfNotLt(idx, limit, 7),
            mul_op,
            add_op,
            RegOp::ModConst(state2, t2b, rid),
            RegOp::Add(acc, a, b),
            RegOp::AddImm(idx2, idx3, 1),
            RegOp::Jump(0),
        ) = (ops[0], ops[1], ops[2], ops[3], ops[4], ops[5], ops[6])
        {
            let (t1, state, mul, t2, t1b, add, wrapping) = match (mul_op, add_op) {
                (RegOp::MulImm(t1, s, m), RegOp::AddImm(t2, t1b, c)) => (t1, s, m, t2, t1b, c, false),
                (RegOp::WrapMulImm(t1, s, m), RegOp::WrapAddImm(t2, t1b, c)) => (t1, s, m, t2, t1b, c, true),
                _ => return None,
            };
            let matches_add = (a == acc && b == state) || (a == state && b == acc);
            if t1b == t1
                && t2b == t2
                && state2 == state
                && matches_add
                && idx2 == idx
                && idx3 == idx
                && idx != limit
                && idx != state
                && idx != acc
                && limit != state
                && limit != acc
                && state != acc
                && t1 >= ns
                && t2 >= ns
            {
                return Some(FastPlan::Lcg {
                    idx,
                    limit,
                    state,
                    acc,
                    mul,
                    add,
                    recip: recips[rid as usize],
                    wrapping,
                });
            }
        }
    }
    None
}

fn peephole(ops: &mut [RegOp], lists: &[ListSlot], num_scalars: usize) {
    let len = ops.len();
    let mut is_target = vec![false; len + 1];
    for op in ops.iter() {
        if let Some(t) = op.jump_target() {
            if (t as usize) <= len {
                is_target[t as usize] = true;
            }
        }
    }
    let ns = num_scalars as u16;
    let mut h = 0usize;
    while h < len {
        if h + 4 <= len {
            if let (
                RegOp::JumpIfNotLt(idx, limit, exit),
                RegOp::PushElemImm(list_id, val),
                RegOp::AddImm(idx2, idx3, 1),
                RegOp::Jump(h2),
            ) = (ops[h], ops[h + 1], ops[h + 2], ops[h + 3])
            {
                if idx != limit
                    && idx2 == idx
                    && idx3 == idx
                    && h2 as usize == h
                    && exit as usize == h + 4
                    && !is_target[h + 1]
                    && !is_target[h + 2]
                    && !is_target[h + 3]
                {
                    ops[h] = RegOp::FillPushConst(idx, limit, list_id, val, exit);
                    h += 4;
                    continue;
                }
            }
            if let (
                RegOp::JumpIfNotLt(idx, limit, exit),
                RegOp::SetIdxImm(list_id, idx2, val),
                RegOp::Add(idx3, a, b),
                RegOp::Jump(h2),
            ) = (ops[h], ops[h + 1], ops[h + 2], ops[h + 3])
            {
                let step = if a == idx {
                    Some(b)
                } else if b == idx {
                    Some(a)
                } else {
                    None
                };
                if let Some(step) = step {
                    if idx != limit
                        && idx != step
                        && idx2 == idx
                        && idx3 == idx
                        && h2 as usize == h
                        && exit as usize == h + 4
                        && !is_target[h + 1]
                        && !is_target[h + 2]
                        && !is_target[h + 3]
                    {
                        ops[h] = RegOp::StrideSetConst(idx, limit, step, list_id, val, exit);
                        h += 4;
                        continue;
                    }
                }
            }
        }
        if h + 6 <= len {
            if let (
                RegOp::JumpIfNotLt(idx, limit, exit),
                RegOp::GetIdx(tmp, list_id, idx2),
                RegOp::JumpIfTrue(tmp2, skip),
                RegOp::AddImm(acc, acc2, 1),
                RegOp::AddImm(idx3, idx4, 1),
                RegOp::Jump(h2),
            ) = (ops[h], ops[h + 1], ops[h + 2], ops[h + 3], ops[h + 4], ops[h + 5])
            {
                if lists[list_id as usize].kind == ListKind::Bool
                    && idx != limit
                    && acc == acc2
                    && acc != idx
                    && acc != limit
                    && idx2 == idx
                    && tmp2 == tmp
                    && tmp >= ns
                    && skip as usize == h + 4
                    && idx3 == idx
                    && idx4 == idx
                    && h2 as usize == h
                    && exit as usize == h + 6
                    && !is_target[h + 1]
                    && !is_target[h + 2]
                    && !is_target[h + 3]
                    && !is_target[h + 5]
                {
                    ops[h] = RegOp::CountNotBool(idx, limit, acc, list_id, exit);
                    h += 6;
                    continue;
                }
            }
        }
        h += 1;
    }

    for b in 2..len {
        let RegOp::Jump(h2) = ops[b] else {
            continue;
        };
        let h = h2 as usize;
        if h >= b - 1 || is_target[b] {
            continue;
        }
        let RegOp::JumpIfNotLt(idx, limit, exit) = ops[h] else {
            continue;
        };
        if idx == limit {
            continue;
        }
        match ops[b - 1] {
            RegOp::AddImm(d, s, 1) if d == idx && s == idx => {
                ops[b - 1] = RegOp::IncLtJump(idx, limit, (h + 1) as u32);
                ops[b] = RegOp::Jump(exit);
            }
            RegOp::Add(d, a, c) if d == idx && (a == idx || c == idx) => {
                let step = if a == idx { c } else { a };
                if step != idx {
                    ops[b - 1] = RegOp::AddRegLtJump(idx, limit, step, (h + 1) as u32);
                    ops[b] = RegOp::Jump(exit);
                }
            }
            _ => {}
        }
    }
}

fn build_region(code: &[Op], entry: &[Kind], mut_params: &[usize], header: usize) -> Option<Region> {
    let back = (header + 1..code.len()).rfind(|&i| matches!(code[i], Op::Jump(t) if t == header))?;
    if has_external_entry(code, header, back) {
        return None;
    }
    let exit = back + 1;
    let span = exit - header;
    let mut is_target = vec![false; span + 1];
    for op in &code[header..=back] {
        if let Op::Jump(t) | Op::JumpIfFalse(t) = *op {
            if t < header || t > exit {
                return None;
            }
            is_target[t - header] = true;
        }
    }

    let nslots = entry.len();
    let mut used_outside = vec![false; nslots];
    for &mp in mut_params {
        if mp < nslots {
            used_outside[mp] = true;
        }
    }
    for (i, op) in code.iter().enumerate() {
        if i >= header && i <= back {
            continue;
        }
        if let Op::Load(slot) = *op {
            if slot < nslots {
                used_outside[slot] = true;
            }
        }
    }

    let mut loads_in = vec![0u32; nslots];
    let mut stores_in = vec![0u32; nslots];
    for op in &code[header..=back] {
        match *op {
            Op::Load(slot) => {
                if slot >= nslots {
                    return None;
                }
                loads_in[slot] += 1;
            }
            Op::Store(slot) => {
                if slot >= nslots {
                    return None;
                }
                stores_in[slot] += 1;
            }
            _ => {}
        }
    }

    let mut skip_pair = vec![false; span];
    let mut k = 0usize;
    while k + 1 < span {
        if let (Op::Store(s1), Op::Load(s2)) = (&code[header + k], &code[header + k + 1]) {
            if *s1 == *s2
                && !is_target[k + 1]
                && !used_outside[*s1]
                && loads_in[*s1] == 1
                && stores_in[*s1] == 1
                && matches!(entry[*s1], Kind::Scalar(_))
            {
                skip_pair[k] = true;
                k += 2;
                continue;
            }
        }
        k += 1;
    }

    let mut scalars = Vec::new();
    let mut scalar_of = vec![None; nslots];
    let mut lists = Vec::new();
    let mut list_of = vec![None; nslots];
    let mut idx = 0usize;
    while idx < span {
        if skip_pair[idx] {
            idx += 2;
            continue;
        }
        match code[header + idx] {
            Op::Load(slot) | Op::Store(slot) => match entry[slot] {
                Kind::Scalar(sk) => {
                    if scalar_of[slot].is_none() {
                        let id = u16::try_from(scalars.len()).ok()?;
                        scalars.push(ScalarSlot {
                            slot,
                            kind: sk,
                            written: false,
                        });
                        scalar_of[slot] = Some(id);
                    }
                }
                Kind::List(lk) => {
                    if list_of[slot].is_none() {
                        if lists.len() >= MAX_LISTS {
                            return None;
                        }
                        let id = u16::try_from(lists.len()).ok()?;
                        lists.push(ListSlot { slot, kind: lk });
                        list_of[slot] = Some(id);
                    }
                }
                _ => return None,
            },
            _ => {}
        }
        idx += 1;
    }

    if scalars.len() + MAX_STACK > MAX_REGS {
        return None;
    }

    let num_scalars = scalars.len();
    let mut lowerer = Lowerer {
        entry: entry.to_vec(),
        num_scalars,
        scalars,
        scalar_of,
        lists,
        list_of,
        stack: Vec::new(),
        ops: Vec::new(),
        recips: Vec::new(),
        patches: Vec::new(),
        marks: vec![None; span + 1],
        expected: vec![None; span + 1],
        last_mark_op: 0,
    };

    let mut reachable = true;
    let mut rel = 0usize;
    while rel < span {
        if is_target[rel] {
            if reachable {
                lowerer.spill_all()?;
                lowerer.record_expected(rel)?;
            } else {
                let kinds = lowerer.expected[rel].clone()?;
                lowerer.stack.clear();
                for (d, kind) in kinds.into_iter().enumerate() {
                    let reg = lowerer.temp_reg(d)?;
                    lowerer.stack.push(VVal {
                        kind,
                        op: VOp::Reg(reg),
                    });
                }
                reachable = true;
            }
            let pos = lowerer.ops.len();
            lowerer.marks[rel] = Some(pos);
            lowerer.last_mark_op = pos;
        } else if !reachable {
            return None;
        }

        if skip_pair[rel] {
            if let Op::Store(slot) = code[header + rel] {
                let top = lowerer.stack.last()?;
                if top.kind != lowerer.entry[slot] {
                    return None;
                }
            } else {
                return None;
            }
            rel += 2;
            continue;
        }

        reachable = lowerer.step(&code[header + rel], header, exit)?;
        rel += 1;
    }

    if reachable {
        lowerer.spill_all()?;
        lowerer.record_expected(span)?;
    } else if let Some(kinds) = &lowerer.expected[span] {
        if !kinds.is_empty() {
            return None;
        }
    }
    if lowerer.expected[span].as_ref().is_some_and(|k| !k.is_empty()) {
        return None;
    }
    lowerer.marks[span] = Some(lowerer.ops.len());

    for (op_idx, target_rel) in lowerer.patches {
        let target_op = lowerer.marks[target_rel]?;
        lowerer.ops[op_idx].set_jump_target(u32::try_from(target_op).ok()?);
    }

    let plan = detect_plan(&lowerer.ops, &lowerer.recips, num_scalars, lowerer.lists.len());
    peephole(&mut lowerer.ops, &lowerer.lists, num_scalars);

    let mut traced = Vec::new();
    for op in &lowerer.ops {
        let id = match *op {
            RegOp::GetIdx(_, id, _)
            | RegOp::SetIdx(id, _, _)
            | RegOp::SetIdxImm(id, _, _)
            | RegOp::StrideSetConst(_, _, _, id, _, _)
            | RegOp::CountNotBool(_, _, _, id, _) => id,
            _ => continue,
        };
        let kind = lowerer.lists[id as usize].kind;
        if !traced.contains(&kind) {
            traced.push(kind);
        }
    }

    Some(Region {
        exit,
        ops: lowerer.ops.into_boxed_slice(),
        recips: lowerer.recips.into_boxed_slice(),
        plan,
        scalar_slots: lowerer.scalars.into_boxed_slice(),
        list_slots: lowerer.lists.into_boxed_slice(),
        traced: traced.into_boxed_slice(),
    })
}

pub(crate) fn build(code: &[Op], locals: &[Type], mut_params: &[usize]) -> Option<Table> {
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
    let mut at = vec![NO_REGION; n];
    let mut ip = 0usize;
    while ip < n {
        if candidates.binary_search(&ip).is_ok() {
            if let Some(region) = build_region(code, &entry, mut_params, ip) {
                let exit = region.exit;
                at[ip] = regions.len() as u32;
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
    Some(Table {
        regions: regions.into_boxed_slice(),
        at: at.into_boxed_slice(),
    })
}

#[derive(Clone, Copy)]
enum ListBind {
    Heap(usize, ListKind),
    DenseBool(usize),
    Arena(usize, ListKind),
}

#[inline(always)]
fn arena_len(arena: &Arena, offset: usize) -> usize {
    arena.slab_word(offset)
}

#[inline(always)]
fn arena_cap(arena: &Arena, offset: usize) -> usize {
    arena.slab_word(offset + WORD)
}

#[inline(always)]
fn arena_data_start(offset: usize) -> usize {
    offset + 2 * WORD
}

#[inline(always)]
fn arena_read_elem(arena: &Arena, offset: usize, kind: ListKind, idx: usize) -> i64 {
    let bytes = arena.slab_bytes();
    let base = arena_data_start(offset);
    match kind {
        ListKind::Int => {
            let start = base + idx * 8;
            i64::from_le_bytes(bytes[start..start + 8].try_into().unwrap())
        }
        ListKind::U8 => i64::from(bytes[base + idx]),
        ListKind::Bool => i64::from(bytes[base + idx] != 0),
    }
}

#[inline(always)]
fn arena_write_elem(arena: &mut Arena, offset: usize, kind: ListKind, idx: usize, val: i64) {
    let bytes = arena.slab_bytes_mut();
    let base = arena_data_start(offset);
    match kind {
        ListKind::Int => {
            let start = base + idx * 8;
            bytes[start..start + 8].copy_from_slice(&val.to_le_bytes());
        }
        ListKind::U8 => bytes[base + idx] = val as u8,
        ListKind::Bool => bytes[base + idx] = u8::from(val != 0),
    }
}

#[inline(always)]
fn list_len_of(
    bind: ListBind,
    heaps: &[MutexGuard<'_, Vec<Val>>],
    bools: &[MutexGuard<'_, Vec<bool>>],
    arena: &Arena,
) -> usize {
    match bind {
        ListBind::Heap(hi, _) => heaps[hi].len(),
        ListBind::DenseBool(bi) => bools[bi].len(),
        ListBind::Arena(offset, _) => arena_len(arena, offset),
    }
}

#[inline(always)]
fn list_get_of(
    bind: ListBind,
    index: i64,
    heaps: &[MutexGuard<'_, Vec<Val>>],
    bools: &[MutexGuard<'_, Vec<bool>>],
    arena: &Arena,
) -> Result<i64, RuntimeTrap> {
    match bind {
        ListBind::Heap(hi, kind) => {
            let g = &heaps[hi];
            let idx = usize::try_from(index)
                .ok()
                .filter(|&i| i < g.len())
                .ok_or_else(|| RuntimeTrap::invalid_access(index, g.len()))?;
            kind.readable(&g[idx])
        }
        ListBind::DenseBool(bi) => {
            let g = &bools[bi];
            let idx = usize::try_from(index)
                .ok()
                .filter(|&i| i < g.len())
                .ok_or_else(|| RuntimeTrap::invalid_access(index, g.len()))?;
            Ok(i64::from(g[idx]))
        }
        ListBind::Arena(offset, kind) => {
            let len = arena_len(arena, offset);
            let idx = usize::try_from(index)
                .ok()
                .filter(|&i| i < len)
                .ok_or_else(|| RuntimeTrap::invalid_access(index, len))?;
            Ok(arena_read_elem(arena, offset, kind, idx))
        }
    }
}

#[inline(always)]
fn list_set_of(
    bind: ListBind,
    index: i64,
    value: i64,
    heaps: &mut [MutexGuard<'_, Vec<Val>>],
    bools: &mut [MutexGuard<'_, Vec<bool>>],
    arena: &mut Arena,
) -> Result<(), RuntimeTrap> {
    match bind {
        ListBind::Heap(hi, kind) => {
            let g = &mut heaps[hi];
            let len = g.len();
            let idx = usize::try_from(index)
                .ok()
                .filter(|&i| i < len)
                .ok_or_else(|| RuntimeTrap::invalid_access(index, len))?;
            g[idx] = kind.writable(value);
            Ok(())
        }
        ListBind::DenseBool(bi) => {
            let g = &mut bools[bi];
            let len = g.len();
            let idx = usize::try_from(index)
                .ok()
                .filter(|&i| i < len)
                .ok_or_else(|| RuntimeTrap::invalid_access(index, len))?;
            g[idx] = value != 0;
            Ok(())
        }
        ListBind::Arena(offset, kind) => {
            let len = arena_len(arena, offset);
            let idx = usize::try_from(index)
                .ok()
                .filter(|&i| i < len)
                .ok_or_else(|| RuntimeTrap::invalid_access(index, len))?;
            arena_write_elem(arena, offset, kind, idx, value);
            Ok(())
        }
    }
}

#[inline(always)]
fn list_push_of(
    bind: ListBind,
    value: i64,
    heaps: &mut [MutexGuard<'_, Vec<Val>>],
    bools: &mut [MutexGuard<'_, Vec<bool>>],
    arena: &mut Arena,
) -> Result<(), RuntimeTrap> {
    match bind {
        ListBind::Heap(hi, kind) => {
            heaps[hi].push(kind.writable(value));
            Ok(())
        }
        ListBind::DenseBool(bi) => {
            bools[bi].push(value != 0);
            Ok(())
        }
        ListBind::Arena(offset, kind) => {
            let len = arena_len(arena, offset);
            if len == arena_cap(arena, offset) {
                return Err(lexical_arena::capacity_error());
            }
            arena_write_elem(arena, offset, kind, len, value);
            arena.set_slab_word(offset, len + 1);
            Ok(())
        }
    }
}

#[inline(always)]
fn run_plan(plan: FastPlan, regs: &mut [i64; MAX_REGS]) -> Result<(), RuntimeTrap> {
    match plan {
        FastPlan::AccumModConst {
            idx,
            limit,
            acc,
            recip,
        } => {
            let mut i = regs[idx as usize];
            let end = regs[limit as usize];
            let mut total = regs[acc as usize];
            if i < end {
                if i >= 0 && recip.magic != 0 {
                    let m = u128::from(recip.magic);
                    let d = recip.divisor;
                    let s = recip.shift;
                    let mut u = i as u64;
                    let end_u = end as u64;
                    while u < end_u {
                        let q = (((u128::from(u) * m) >> 64) as u64) >> s;
                        let r = (u - q * d) as i64;
                        total = total
                            .checked_add(r)
                            .ok_or_else(|| RuntimeTrap::error("integer overflow in `+`"))?;
                        u += 1;
                    }
                    i = end;
                } else {
                    while i < end {
                        let r = recip.rem(i);
                        total = total
                            .checked_add(r)
                            .ok_or_else(|| RuntimeTrap::error("integer overflow in `+`"))?;
                        i += 1;
                    }
                }
            }
            regs[idx as usize] = i;
            regs[acc as usize] = total;
            Ok(())
        }
        FastPlan::Lcg {
            idx,
            limit,
            state,
            acc,
            mul,
            add,
            recip,
            wrapping,
        } => {
            let mut i = regs[idx as usize];
            let end = regs[limit as usize];
            let mut s = regs[state as usize];
            let mut total = regs[acc as usize];
            if recip.magic != 0 {
                let m = u128::from(recip.magic);
                let d = recip.divisor;
                let shift = recip.shift;
                if wrapping {
                    while i < end {
                        let next = s.wrapping_mul(mul).wrapping_add(add);
                        s = if next >= 0 {
                            let u = next as u64;
                            let q = (((u128::from(u) * m) >> 64) as u64) >> shift;
                            (u - q * d) as i64
                        } else {
                            let u = next.unsigned_abs();
                            let q = (((u128::from(u) * m) >> 64) as u64) >> shift;
                            -((u - q * d) as i64)
                        };
                        total = total
                            .checked_add(s)
                            .ok_or_else(|| RuntimeTrap::error("integer overflow in `+`"))?;
                        i += 1;
                    }
                } else {
                    while i < end {
                        let prod = s
                            .checked_mul(mul)
                            .ok_or_else(|| RuntimeTrap::error("integer overflow in `*`"))?;
                        let next = prod
                            .checked_add(add)
                            .ok_or_else(|| RuntimeTrap::error("integer overflow in `+`"))?;
                        s = if next >= 0 {
                            let u = next as u64;
                            let q = (((u128::from(u) * m) >> 64) as u64) >> shift;
                            (u - q * d) as i64
                        } else {
                            let u = next.unsigned_abs();
                            let q = (((u128::from(u) * m) >> 64) as u64) >> shift;
                            -((u - q * d) as i64)
                        };
                        total = total
                            .checked_add(s)
                            .ok_or_else(|| RuntimeTrap::error("integer overflow in `+`"))?;
                        i += 1;
                    }
                }
            } else if wrapping {
                while i < end {
                    let next = s.wrapping_mul(mul).wrapping_add(add);
                    s = recip.rem(next);
                    total = total
                        .checked_add(s)
                        .ok_or_else(|| RuntimeTrap::error("integer overflow in `+`"))?;
                    i += 1;
                }
            } else {
                while i < end {
                    let prod = s
                        .checked_mul(mul)
                        .ok_or_else(|| RuntimeTrap::error("integer overflow in `*`"))?;
                    let next = prod
                        .checked_add(add)
                        .ok_or_else(|| RuntimeTrap::error("integer overflow in `+`"))?;
                    s = recip.rem(next);
                    total = total
                        .checked_add(s)
                        .ok_or_else(|| RuntimeTrap::error("integer overflow in `+`"))?;
                    i += 1;
                }
            }
            regs[idx as usize] = i;
            regs[state as usize] = s;
            regs[acc as usize] = total;
            Ok(())
        }
    }
}

#[inline(always)]
fn eval_ops(
    ops: &[RegOp],
    recips: &[Recip],
    regs: &mut [i64; MAX_REGS],
    binds: &[ListBind],
    heaps: &mut [MutexGuard<'_, Vec<Val>>],
    bools: &mut [MutexGuard<'_, Vec<bool>>],
    arena: &mut Arena,
) -> Result<(), RuntimeTrap> {
    let mut ip = 0usize;
    let len = ops.len();
    while ip < len {
        match ops[ip] {
            RegOp::MovImm(d, n) => regs[d as usize] = n,
            RegOp::Mov(d, s) => regs[d as usize] = regs[s as usize],
            RegOp::Add(d, a, b) => {
                regs[d as usize] = regs[a as usize]
                    .checked_add(regs[b as usize])
                    .ok_or_else(|| RuntimeTrap::error("integer overflow in `+`"))?;
            }
            RegOp::Sub(d, a, b) => {
                regs[d as usize] = regs[a as usize]
                    .checked_sub(regs[b as usize])
                    .ok_or_else(|| RuntimeTrap::error("integer underflow in `-`"))?;
            }
            RegOp::Mul(d, a, b) => {
                regs[d as usize] = regs[a as usize]
                    .checked_mul(regs[b as usize])
                    .ok_or_else(|| RuntimeTrap::error("integer overflow in `*`"))?;
            }
            RegOp::Div(d, a, b) => {
                regs[d as usize] = regs[a as usize]
                    .checked_div(regs[b as usize])
                    .ok_or_else(|| RuntimeTrap::error("division by zero or overflow"))?;
            }
            RegOp::Mod(d, a, b) => {
                regs[d as usize] = regs[a as usize]
                    .checked_rem(regs[b as usize])
                    .ok_or_else(|| RuntimeTrap::error("modulo by zero or overflow"))?;
            }
            RegOp::BitAnd(d, a, b) => regs[d as usize] = regs[a as usize] & regs[b as usize],
            RegOp::BitOr(d, a, b) => regs[d as usize] = regs[a as usize] | regs[b as usize],
            RegOp::BitXor(d, a, b) => regs[d as usize] = regs[a as usize] ^ regs[b as usize],
            RegOp::Shl(d, a, b) => {
                let rhs = regs[b as usize];
                if !(0..64).contains(&rhs) {
                    return Err(RuntimeTrap::error("shift amount out of range"));
                }
                regs[d as usize] = regs[a as usize].wrapping_shl(rhs as u32);
            }
            RegOp::Shr(d, a, b) => {
                let rhs = regs[b as usize];
                if !(0..64).contains(&rhs) {
                    return Err(RuntimeTrap::error("shift amount out of range"));
                }
                regs[d as usize] = regs[a as usize].wrapping_shr(rhs as u32);
            }
            RegOp::WrapAdd(d, a, b) => {
                regs[d as usize] = regs[a as usize].wrapping_add(regs[b as usize]);
            }
            RegOp::WrapSub(d, a, b) => {
                regs[d as usize] = regs[a as usize].wrapping_sub(regs[b as usize]);
            }
            RegOp::WrapMul(d, a, b) => {
                regs[d as usize] = regs[a as usize].wrapping_mul(regs[b as usize]);
            }
            RegOp::Eq(d, a, b) => regs[d as usize] = i64::from(regs[a as usize] == regs[b as usize]),
            RegOp::Ne(d, a, b) => regs[d as usize] = i64::from(regs[a as usize] != regs[b as usize]),
            RegOp::Lt(d, a, b) => regs[d as usize] = i64::from(regs[a as usize] < regs[b as usize]),
            RegOp::Le(d, a, b) => regs[d as usize] = i64::from(regs[a as usize] <= regs[b as usize]),
            RegOp::Gt(d, a, b) => regs[d as usize] = i64::from(regs[a as usize] > regs[b as usize]),
            RegOp::Ge(d, a, b) => regs[d as usize] = i64::from(regs[a as usize] >= regs[b as usize]),
            RegOp::AddImm(d, a, n) => {
                regs[d as usize] = regs[a as usize]
                    .checked_add(n)
                    .ok_or_else(|| RuntimeTrap::error("integer overflow in `+`"))?;
            }
            RegOp::SubImm(d, a, n) => {
                regs[d as usize] = regs[a as usize]
                    .checked_sub(n)
                    .ok_or_else(|| RuntimeTrap::error("integer underflow in `-`"))?;
            }
            RegOp::MulImm(d, a, n) => {
                regs[d as usize] = regs[a as usize]
                    .checked_mul(n)
                    .ok_or_else(|| RuntimeTrap::error("integer overflow in `*`"))?;
            }
            RegOp::WrapAddImm(d, a, n) => {
                regs[d as usize] = regs[a as usize].wrapping_add(n);
            }
            RegOp::WrapSubImm(d, a, n) => {
                regs[d as usize] = regs[a as usize].wrapping_sub(n);
            }
            RegOp::WrapMulImm(d, a, n) => {
                regs[d as usize] = regs[a as usize].wrapping_mul(n);
            }
            RegOp::BitAndImm(d, a, n) => regs[d as usize] = regs[a as usize] & n,
            RegOp::BitOrImm(d, a, n) => regs[d as usize] = regs[a as usize] | n,
            RegOp::BitXorImm(d, a, n) => regs[d as usize] = regs[a as usize] ^ n,
            RegOp::ShlImm(d, a, s) => regs[d as usize] = regs[a as usize].wrapping_shl(s),
            RegOp::ShrImm(d, a, s) => regs[d as usize] = regs[a as usize].wrapping_shr(s),
            RegOp::DivConst(d, a, rid) => {
                regs[d as usize] = recips[rid as usize].div(regs[a as usize]);
            }
            RegOp::ModConst(d, a, rid) => {
                regs[d as usize] = recips[rid as usize].rem(regs[a as usize]);
            }
            RegOp::Neg(d, a) => {
                regs[d as usize] = regs[a as usize]
                    .checked_neg()
                    .ok_or_else(|| RuntimeTrap::error("integer overflow in unary `-`"))?;
            }
            RegOp::Not(d, a) => regs[d as usize] = i64::from(regs[a as usize] == 0),
            RegOp::U8Add(d, a, b) => {
                let res = (regs[a as usize] as u8)
                    .checked_add(regs[b as usize] as u8)
                    .ok_or_else(|| RuntimeTrap::error("integer overflow in `+`"))?;
                regs[d as usize] = i64::from(res);
            }
            RegOp::U8Sub(d, a, b) => {
                let res = (regs[a as usize] as u8)
                    .checked_sub(regs[b as usize] as u8)
                    .ok_or_else(|| RuntimeTrap::error("integer underflow in `-`"))?;
                regs[d as usize] = i64::from(res);
            }
            RegOp::U8Mul(d, a, b) => {
                let res = (regs[a as usize] as u8)
                    .checked_mul(regs[b as usize] as u8)
                    .ok_or_else(|| RuntimeTrap::error("integer overflow in `*`"))?;
                regs[d as usize] = i64::from(res);
            }
            RegOp::U8Div(d, a, b) => {
                let res = (regs[a as usize] as u8)
                    .checked_div(regs[b as usize] as u8)
                    .ok_or_else(|| RuntimeTrap::error("division by zero or overflow"))?;
                regs[d as usize] = i64::from(res);
            }
            RegOp::U8Mod(d, a, b) => {
                let res = (regs[a as usize] as u8)
                    .checked_rem(regs[b as usize] as u8)
                    .ok_or_else(|| RuntimeTrap::error("modulo by zero or overflow"))?;
                regs[d as usize] = i64::from(res);
            }
            RegOp::U8BitAnd(d, a, b) => {
                regs[d as usize] = i64::from((regs[a as usize] as u8) & (regs[b as usize] as u8));
            }
            RegOp::U8BitOr(d, a, b) => {
                regs[d as usize] = i64::from((regs[a as usize] as u8) | (regs[b as usize] as u8));
            }
            RegOp::U8BitXor(d, a, b) => {
                regs[d as usize] = i64::from((regs[a as usize] as u8) ^ (regs[b as usize] as u8));
            }
            RegOp::U8Shl(d, a, b) => {
                let rhs = regs[b as usize] as u8;
                if rhs >= 8 {
                    return Err(RuntimeTrap::error("shift amount out of range"));
                }
                regs[d as usize] = i64::from((regs[a as usize] as u8).wrapping_shl(u32::from(rhs)));
            }
            RegOp::U8Shr(d, a, b) => {
                let rhs = regs[b as usize] as u8;
                if rhs >= 8 {
                    return Err(RuntimeTrap::error("shift amount out of range"));
                }
                regs[d as usize] = i64::from((regs[a as usize] as u8).wrapping_shr(u32::from(rhs)));
            }
            RegOp::U8AddImm(d, a, b) => {
                let res = (regs[a as usize] as u8)
                    .checked_add(b)
                    .ok_or_else(|| RuntimeTrap::error("integer overflow in `+`"))?;
                regs[d as usize] = i64::from(res);
            }
            RegOp::U8SubImm(d, a, b) => {
                let res = (regs[a as usize] as u8)
                    .checked_sub(b)
                    .ok_or_else(|| RuntimeTrap::error("integer underflow in `-`"))?;
                regs[d as usize] = i64::from(res);
            }
            RegOp::U8MulImm(d, a, b) => {
                let res = (regs[a as usize] as u8)
                    .checked_mul(b)
                    .ok_or_else(|| RuntimeTrap::error("integer overflow in `*`"))?;
                regs[d as usize] = i64::from(res);
            }
            RegOp::U8DivImm(d, a, b) => {
                let res = (regs[a as usize] as u8)
                    .checked_div(b)
                    .ok_or_else(|| RuntimeTrap::error("division by zero or overflow"))?;
                regs[d as usize] = i64::from(res);
            }
            RegOp::U8ModImm(d, a, b) => {
                let res = (regs[a as usize] as u8)
                    .checked_rem(b)
                    .ok_or_else(|| RuntimeTrap::error("modulo by zero or overflow"))?;
                regs[d as usize] = i64::from(res);
            }
            RegOp::U8BitAndImm(d, a, b) => {
                regs[d as usize] = i64::from((regs[a as usize] as u8) & b);
            }
            RegOp::U8BitOrImm(d, a, b) => {
                regs[d as usize] = i64::from((regs[a as usize] as u8) | b);
            }
            RegOp::U8BitXorImm(d, a, b) => {
                regs[d as usize] = i64::from((regs[a as usize] as u8) ^ b);
            }
            RegOp::U8ShlImm(d, a, b) => {
                if b >= 8 {
                    return Err(RuntimeTrap::error("shift amount out of range"));
                }
                regs[d as usize] = i64::from((regs[a as usize] as u8).wrapping_shl(u32::from(b)));
            }
            RegOp::U8ShrImm(d, a, b) => {
                if b >= 8 {
                    return Err(RuntimeTrap::error("shift amount out of range"));
                }
                regs[d as usize] = i64::from((regs[a as usize] as u8).wrapping_shr(u32::from(b)));
            }
            RegOp::ListLen(d, id) => {
                regs[d as usize] = list_len_of(binds[id as usize], heaps, bools, arena) as i64;
            }
            RegOp::GetIdx(d, id, idx_reg) => {
                regs[d as usize] =
                    list_get_of(binds[id as usize], regs[idx_reg as usize], heaps, bools, arena)?;
            }
            RegOp::SetIdx(id, idx_reg, val_reg) => {
                list_set_of(
                    binds[id as usize],
                    regs[idx_reg as usize],
                    regs[val_reg as usize],
                    heaps,
                    bools,
                    arena,
                )?;
            }
            RegOp::SetIdxImm(id, idx_reg, val) => {
                list_set_of(binds[id as usize], regs[idx_reg as usize], val, heaps, bools, arena)?;
            }
            RegOp::PushElem(id, val_reg) => {
                list_push_of(binds[id as usize], regs[val_reg as usize], heaps, bools, arena)?;
            }
            RegOp::PushElemImm(id, val) => {
                list_push_of(binds[id as usize], val, heaps, bools, arena)?;
            }
            RegOp::Jump(target) => {
                ip = target as usize;
                continue;
            }
            RegOp::JumpIfFalse(r, target) => {
                if regs[r as usize] == 0 {
                    ip = target as usize;
                    continue;
                }
            }
            RegOp::JumpIfTrue(r, target) => {
                if regs[r as usize] != 0 {
                    ip = target as usize;
                    continue;
                }
            }
            RegOp::JumpIfNotLt(a, b, target) => {
                if !(regs[a as usize] < regs[b as usize]) {
                    ip = target as usize;
                    continue;
                }
            }
            RegOp::JumpIfNotLe(a, b, target) => {
                if !(regs[a as usize] <= regs[b as usize]) {
                    ip = target as usize;
                    continue;
                }
            }
            RegOp::JumpIfNotGt(a, b, target) => {
                if !(regs[a as usize] > regs[b as usize]) {
                    ip = target as usize;
                    continue;
                }
            }
            RegOp::JumpIfNotGe(a, b, target) => {
                if !(regs[a as usize] >= regs[b as usize]) {
                    ip = target as usize;
                    continue;
                }
            }
            RegOp::JumpIfNotEq(a, b, target) => {
                if regs[a as usize] != regs[b as usize] {
                    ip = target as usize;
                    continue;
                }
            }
            RegOp::JumpIfNotNe(a, b, target) => {
                if regs[a as usize] == regs[b as usize] {
                    ip = target as usize;
                    continue;
                }
            }
            RegOp::IncLtJump(idx, limit, target) => {
                let next = regs[idx as usize]
                    .checked_add(1)
                    .ok_or_else(|| RuntimeTrap::error("integer overflow in `+`"))?;
                regs[idx as usize] = next;
                if next < regs[limit as usize] {
                    ip = target as usize;
                    continue;
                }
            }
            RegOp::AddRegLtJump(idx, limit, step, target) => {
                let next = regs[idx as usize]
                    .checked_add(regs[step as usize])
                    .ok_or_else(|| RuntimeTrap::error("integer overflow in `+`"))?;
                regs[idx as usize] = next;
                if next < regs[limit as usize] {
                    ip = target as usize;
                    continue;
                }
            }
            RegOp::FillPushConst(idx, limit, id, val, exit) => {
                let cur = regs[idx as usize];
                let end = regs[limit as usize];
                if cur < end {
                    let count = usize::try_from(end.abs_diff(cur))
                        .map_err(|_| RuntimeTrap::error("list length overflow"))?;
                    let bind = binds[id as usize];
                    match bind {
                        ListBind::Heap(hi, kind) => {
                            let g = &mut heaps[hi];
                            let elem = kind.writable(val);
                            let new_len = g
                                .len()
                                .checked_add(count)
                                .ok_or_else(|| RuntimeTrap::error("list length overflow"))?;
                            g.resize(new_len, elem);
                        }
                        ListBind::DenseBool(bi) => {
                            let g = &mut bools[bi];
                            let new_len = g
                                .len()
                                .checked_add(count)
                                .ok_or_else(|| RuntimeTrap::error("list length overflow"))?;
                            g.resize(new_len, val != 0);
                        }
                        ListBind::Arena(offset, kind) => {
                            let old_len = arena_len(arena, offset);
                            let cap = arena_cap(arena, offset);
                            let new_len = old_len
                                .checked_add(count)
                                .filter(|&n| n <= cap)
                                .ok_or_else(lexical_arena::capacity_error)?;
                            let base = arena_data_start(offset);
                            let bytes = arena.slab_bytes_mut();
                            match kind {
                                ListKind::Bool => {
                                    bytes[base + old_len..base + new_len].fill(u8::from(val != 0));
                                }
                                ListKind::U8 => {
                                    bytes[base + old_len..base + new_len].fill(val as u8);
                                }
                                ListKind::Int => {
                                    let le = val.to_le_bytes();
                                    for i in old_len..new_len {
                                        let start = base + i * 8;
                                        bytes[start..start + 8].copy_from_slice(&le);
                                    }
                                }
                            }
                            arena.set_slab_word(offset, new_len);
                        }
                    }
                    regs[idx as usize] = end;
                }
                ip = exit as usize;
                continue;
            }
            RegOp::StrideSetConst(idx, limit, step, id, val, exit) => {
                let mut cur = regs[idx as usize];
                let end = regs[limit as usize];
                let stride = regs[step as usize];
                if cur < end {
                    let bind = binds[id as usize];
                    let list_len = list_len_of(bind, heaps, bools, arena);
                    if cur >= 0
                        && stride > 0
                        && usize::try_from(end).is_ok_and(|e| e <= list_len)
                        && (end - 1).checked_add(stride).is_some()
                    {
                        let end_u = end as usize;
                        let stride_u = stride as usize;
                        let mut i = cur as usize;
                        match bind {
                            ListBind::DenseBool(bi) => {
                                let slice = &mut bools[bi][..end_u];
                                let b = val != 0;
                                while i < slice.len() {
                                    slice[i] = b;
                                    i += stride_u;
                                }
                            }
                            ListBind::Heap(hi, ListKind::Bool) => {
                                let slice = &mut heaps[hi][..end_u];
                                let b = val != 0;
                                while i < slice.len() {
                                    slice[i] = Val::Bool(b);
                                    i += stride_u;
                                }
                            }
                            ListBind::Heap(hi, ListKind::Int) => {
                                let slice = &mut heaps[hi][..end_u];
                                while i < slice.len() {
                                    slice[i] = Val::Int(val);
                                    i += stride_u;
                                }
                            }
                            ListBind::Heap(hi, ListKind::U8) => {
                                let slice = &mut heaps[hi][..end_u];
                                let b = val as u8;
                                while i < slice.len() {
                                    slice[i] = Val::U8(b);
                                    i += stride_u;
                                }
                            }
                            ListBind::Arena(offset, ListKind::Bool) => {
                                let base = arena_data_start(offset);
                                let slice = &mut arena.slab_bytes_mut()[base..base + end_u];
                                let b = u8::from(val != 0);
                                while i < slice.len() {
                                    slice[i] = b;
                                    i += stride_u;
                                }
                            }
                            ListBind::Arena(offset, ListKind::U8) => {
                                let base = arena_data_start(offset);
                                let slice = &mut arena.slab_bytes_mut()[base..base + end_u];
                                let b = val as u8;
                                while i < slice.len() {
                                    slice[i] = b;
                                    i += stride_u;
                                }
                            }
                            ListBind::Arena(offset, ListKind::Int) => {
                                let base = arena_data_start(offset);
                                let bytes = arena.slab_bytes_mut();
                                let le = val.to_le_bytes();
                                while i < end_u {
                                    let start = base + i * 8;
                                    bytes[start..start + 8].copy_from_slice(&le);
                                    i += stride_u;
                                }
                            }
                        }
                        regs[idx as usize] = i as i64;
                    } else {
                        while cur < end {
                            list_set_of(bind, cur, val, heaps, bools, arena)?;
                            cur = cur
                                .checked_add(stride)
                                .ok_or_else(|| RuntimeTrap::error("integer overflow in `+`"))?;
                        }
                        regs[idx as usize] = cur;
                    }
                }
                ip = exit as usize;
                continue;
            }
            RegOp::CountNotBool(idx, limit, acc, id, exit) => {
                let mut cur = regs[idx as usize];
                let end = regs[limit as usize];
                if cur < end {
                    let bind = binds[id as usize];
                    let list_len = list_len_of(bind, heaps, bools, arena);
                    if cur >= 0
                        && usize::try_from(end).is_ok_and(|e| e <= list_len)
                        && regs[acc as usize].checked_add(end - cur).is_some()
                    {
                        let mut total = regs[acc as usize];
                        let start_u = cur as usize;
                        let end_u = end as usize;
                        match bind {
                            ListBind::DenseBool(bi) => {
                                for &b in &bools[bi][start_u..end_u] {
                                    total += i64::from(!b);
                                }
                            }
                            ListBind::Heap(hi, ListKind::Bool) => {
                                for v in &heaps[hi][start_u..end_u] {
                                    match v {
                                        Val::Bool(b) => total += i64::from(!*b),
                                        _ => return Err(RuntimeTrap::error("list element type mismatch")),
                                    }
                                }
                            }
                            ListBind::Arena(offset, ListKind::Bool) => {
                                let base = arena_data_start(offset);
                                for &b in &arena.slab_bytes()[base + start_u..base + end_u] {
                                    total += i64::from(b == 0);
                                }
                            }
                            _ => return Err(RuntimeTrap::error("list element type mismatch")),
                        }
                        regs[acc as usize] = total;
                        regs[idx as usize] = end;
                    } else {
                        let mut total = regs[acc as usize];
                        while cur < end {
                            if list_get_of(bind, cur, heaps, bools, arena)? == 0 {
                                total = total
                                    .checked_add(1)
                                    .ok_or_else(|| RuntimeTrap::error("integer overflow in `+`"))?;
                            }
                            cur += 1;
                        }
                        regs[acc as usize] = total;
                        regs[idx as usize] = cur;
                    }
                }
                ip = exit as usize;
                continue;
            }
        }
        ip += 1;
    }
    Ok(())
}

fn check_arena_list(list: &ArenaList, kind: ListKind) -> Option<usize> {
    let ty = list.scalar_type()?;
    kind.matches_arena_type(ty).then(|| list.raw_offset())
}

impl Region {
    pub(crate) fn run(&self, locals: &mut [Val], arena: &mut Arena) -> Result<bool, RuntimeTrap> {
        let mut regs = [0i64; MAX_REGS];
        for (id, spec) in self.scalar_slots.iter().enumerate() {
            let Some(val) = spec.kind.unpack(&locals[spec.slot]) else {
                return Ok(false);
            };
            regs[id] = val;
        }
        if let Some(plan) = self.plan {
            run_plan(plan, &mut regs)?;
            for (id, spec) in self.scalar_slots.iter().enumerate() {
                if spec.written {
                    locals[spec.slot] = spec.kind.pack(regs[id]);
                }
            }
            return Ok(true);
        }
        if self.list_slots.is_empty() {
            let mut empty_guards: [MutexGuard<'_, Vec<Val>>; 0] = [];
            let mut empty_bools: [MutexGuard<'_, Vec<bool>>; 0] = [];
            eval_ops(
                &self.ops,
                &self.recips,
                &mut regs,
                &[],
                &mut empty_guards,
                &mut empty_bools,
                arena,
            )?;
            for (id, spec) in self.scalar_slots.iter().enumerate() {
                if spec.written {
                    locals[spec.slot] = spec.kind.pack(regs[id]);
                }
            }
            return Ok(true);
        }

        let mut arcs: [Option<Arc<Mutex<Vec<Val>>>>; MAX_LISTS] = [const { None }; MAX_LISTS];
        let mut arc_len = 0usize;
        let mut bool_arcs: [Option<Arc<Mutex<Vec<bool>>>>; MAX_LISTS] = [const { None }; MAX_LISTS];
        let mut bool_len = 0usize;
        let mut binds = [ListBind::Heap(0, ListKind::Int); MAX_LISTS];
        let list_count = self.list_slots.len();
        for (i, spec) in self.list_slots.iter().enumerate() {
            match &locals[spec.slot] {
                Val::List(items) => {
                    let mut found = None;
                    for (pos, existing) in arcs[..arc_len].iter().enumerate() {
                        if let Some(a) = existing {
                            if Arc::ptr_eq(a, items) {
                                found = Some(pos);
                                break;
                            }
                        }
                    }
                    let hi = match found {
                        Some(pos) => pos,
                        None => {
                            let pos = arc_len;
                            arcs[pos] = Some(Arc::clone(items));
                            arc_len += 1;
                            pos
                        }
                    };
                    binds[i] = ListBind::Heap(hi, spec.kind);
                }
                Val::BoolList(items) if spec.kind == ListKind::Bool => {
                    let mut found = None;
                    for (pos, existing) in bool_arcs[..bool_len].iter().enumerate() {
                        if let Some(a) = existing {
                            if Arc::ptr_eq(a, items) {
                                found = Some(pos);
                                break;
                            }
                        }
                    }
                    let bi = match found {
                        Some(pos) => pos,
                        None => {
                            let pos = bool_len;
                            bool_arcs[pos] = Some(Arc::clone(items));
                            bool_len += 1;
                            pos
                        }
                    };
                    binds[i] = ListBind::DenseBool(bi);
                }
                Val::ArenaList(alist) => {
                    let Some(offset) = check_arena_list(alist, spec.kind) else {
                        return Ok(false);
                    };
                    binds[i] = ListBind::Arena(offset, spec.kind);
                }
                _ => return Ok(false),
            }
        }

        let mut guards: Vec<MutexGuard<'_, Vec<Val>>> = Vec::with_capacity(arc_len);
        for slot in &arcs[..arc_len] {
            if let Some(a) = slot {
                guards.push(a.lock().unwrap_or_else(|e| e.into_inner()));
            }
        }
        let mut bool_guards: Vec<MutexGuard<'_, Vec<bool>>> = Vec::with_capacity(bool_len);
        for slot in &bool_arcs[..bool_len] {
            if let Some(a) = slot {
                bool_guards.push(a.lock().unwrap_or_else(|e| e.into_inner()));
            }
        }
        let outcome = eval_ops(
            &self.ops,
            &self.recips,
            &mut regs,
            &binds[..list_count],
            &mut guards,
            &mut bool_guards,
            arena,
        );
        drop(bool_guards);
        drop(guards);
        if outcome.is_ok() {
            for (id, spec) in self.scalar_slots.iter().enumerate() {
                if spec.written {
                    locals[spec.slot] = spec.kind.pack(regs[id]);
                }
            }
        }
        outcome.map(|()| true)
    }
}

#[cfg(test)]
mod tests {
    use super::Recip;

    #[test]
    fn recip_matches_i64_div_and_rem() {
        let divisors = [
            2,
            3,
            4,
            5,
            7,
            16,
            17,
            10007,
            2_147_483_647,
            (1i64 << 62) - 1,
            1i64 << 62,
            (1i64 << 62) + 1,
            i64::MAX,
        ];
        let mut samples = vec![i64::MIN, i64::MIN + 1, i64::MIN + 2, i64::MAX - 2, i64::MAX - 1, i64::MAX];
        for n in -500..=500 {
            samples.push(n);
        }
        for &d in &divisors {
            let r = Recip::new(d).unwrap();
            for &a in &samples {
                assert_eq!(r.div(a), a / d, "div a={a} d={d}");
                assert_eq!(r.rem(a), a % d, "rem a={a} d={d}");
            }
            for delta in -4..=4 {
                if let Some(a) = d.checked_add(delta) {
                    assert_eq!(r.div(a), a / d, "div near d a={a} d={d}");
                    assert_eq!(r.rem(a), a % d, "rem near d a={a} d={d}");
                }
                if let Some(a) = (-d).checked_add(delta) {
                    assert_eq!(r.div(a), a / d, "div near -d a={a} d={d}");
                    assert_eq!(r.rem(a), a % d, "rem near -d a={a} d={d}");
                }
            }
        }
    }
}
