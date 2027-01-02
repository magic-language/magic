use std::ops::Range;

use crate::ast::{SimdKind, Type};

use super::{Arena, RuntimeTrap, Val, pop};

#[derive(Clone, Copy, Debug)]
pub enum SimdOp {
    Splat(SimdKind),
    Load(SimdKind, bool),
    Store(bool),
    Extract,
    Add,
    Sub,
    Mul,
    Min,
    Max,
    Eq,
    Lt,
    Fma,
    ScalarFma,
    Movemask,
    Any,
    All,
}

fn bounds() -> RuntimeTrap {
    RuntimeTrap::error("out of bounds")
}

fn span(len: usize, window: Option<(i64, i64)>, offset: i64, width: usize) -> Result<Range<usize>, RuntimeTrap> {
    let (lo, hi) = match window {
        Some((lo, hi)) => (usize::try_from(lo).map_err(|_| bounds())?, usize::try_from(hi).map_err(|_| bounds())?),
        None => (0, len),
    };
    let offset = usize::try_from(offset).map_err(|_| bounds())?;
    if lo > hi || hi > len || width > hi - lo || offset > hi - lo - width {
        return Err(bounds());
    }
    let start = lo + offset;
    Ok(start..start + width)
}

fn window(stack: &mut Vec<Val>, enabled: bool) -> Result<Option<(i64, i64)>, RuntimeTrap> {
    if enabled {
        let hi = pop(stack)?.as_i64()?;
        let lo = pop(stack)?.as_i64()?;
        Ok(Some((lo, hi)))
    } else {
        Ok(None)
    }
}

trait Lane: Copy + Default + PartialEq + PartialOrd {
    fn scalar(self) -> Val;
    fn read(value: &Val) -> Result<Self, RuntimeTrap>;
    fn arithmetic(self, rhs: Self, op: SimdOp) -> Result<Self, RuntimeTrap>;
}

macro_rules! scalar {
    ($ty:ty, $variant:ident) => {
        fn scalar(self) -> Val {
            Val::$variant(self)
        }

        fn read(value: &Val) -> Result<Self, RuntimeTrap> {
            match value {
                Val::$variant(value) => Ok(*value),
                _ => Err(RuntimeTrap::error("invalid SIMD lane type")),
            }
        }
    };
}

macro_rules! integer_lane {
    ($ty:ty, $variant:ident) => {
        impl Lane for $ty {
            scalar!($ty, $variant);

            fn arithmetic(self, rhs: Self, op: SimdOp) -> Result<Self, RuntimeTrap> {
                match op {
                    SimdOp::Add => self.checked_add(rhs),
                    SimdOp::Sub => self.checked_sub(rhs),
                    SimdOp::Mul => self.checked_mul(rhs),
                    SimdOp::Min => Some(self.min(rhs)),
                    SimdOp::Max => Some(self.max(rhs)),
                    _ => unreachable!(),
                }.ok_or_else(|| RuntimeTrap::error("integer overflow"))
            }
        }
    };
}

macro_rules! float_lane {
    ($ty:ty, $variant:ident, $nan:expr) => {
        impl Lane for $ty {
            scalar!($ty, $variant);

            fn arithmetic(self, rhs: Self, op: SimdOp) -> Result<Self, RuntimeTrap> {
                let value = match op {
                    SimdOp::Add => self + rhs,
                    SimdOp::Sub => self - rhs,
                    SimdOp::Mul => self * rhs,
                    SimdOp::Min if self == 0.0 && rhs == 0.0 => Self::from_bits(self.to_bits() | rhs.to_bits()),
                    SimdOp::Max if self == 0.0 && rhs == 0.0 => Self::from_bits(self.to_bits() & rhs.to_bits()),
                    SimdOp::Min => self.min(rhs),
                    SimdOp::Max => self.max(rhs),
                    _ => unreachable!(),
                };
                Ok(if value.is_nan() { Self::from_bits($nan) } else { value })
            }
        }
    };
}

integer_lane!(u8, U8);
integer_lane!(i64, Int);
float_lane!(f32, F32, 0x7fc0_0000);
float_lane!(f64, F64, 0x7ff8_0000_0000_0000);

fn fused_f32(a: f32, b: f32, c: f32) -> f32 {
    let value = a.mul_add(b, c);
    if value.is_nan() { f32::from_bits(0x7fc0_0000) } else { value }
}

fn fused_f64(a: f64, b: f64, c: f64) -> f64 {
    let value = a.mul_add(b, c);
    if value.is_nan() { f64::from_bits(0x7ff8_0000_0000_0000) } else { value }
}

pub(super) fn scalar_fma(a: Val, b: Val, c: Val) -> Result<Val, RuntimeTrap> {
    match (a, b, c) {
        (Val::F32(x), Val::F32(y), Val::F32(z)) => Ok(Val::F32(fused_f32(x, y, z))),
        (Val::F64(x), Val::F64(y), Val::F64(z)) => Ok(Val::F64(fused_f64(x, y, z))),
        _ => Err(RuntimeTrap::error("fma expects matching f32 or f64 arguments")),
    }
}

fn load<T: Lane, const N: usize>(
    base: Val, window: Option<(i64, i64)>, offset: i64, arena: &Arena,
) -> Result<[T; N], RuntimeTrap> {
    fn read<T: Lane, const N: usize>(values: &[Val], window: Option<(i64, i64)>, offset: i64) -> Result<[T; N], RuntimeTrap> {
        let mut lanes = [T::default(); N];
        for (lane, value) in lanes.iter_mut().zip(&values[span(values.len(), window, offset, N)?]) {
            *lane = T::read(value)?;
        }
        Ok(lanes)
    }
    let mut lanes = [T::default(); N];
    match base {
        Val::List(items) => return read(&items.lock().unwrap(), window, offset),
        Val::ArenaList(list) => {
            for (lane, index) in lanes.iter_mut().zip(span(list.len(arena), window, offset, N)?) {
                *lane = T::read(&list.scalar(arena, index))?;
            }
        }
        Val::Array(items) => return read(&items, window, offset),
        Val::View(view) => {
            let range = span(view.len(), window, offset, N)?;
            view.with_span(arena, |bytes| {
                for (lane, index) in lanes.iter_mut().zip(range) {
                    *lane = T::read(&Val::U8(bytes.get(index).ok_or_else(bounds)?))?;
                }
                Ok(())
            })??;
        }
        Val::Bytes(bytes, range) => {
            let bytes = &bytes[range];
            for (lane, index) in lanes.iter_mut().zip(span(bytes.len(), window, offset, N)?) {
                *lane = T::read(&Val::U8(bytes[index]))?;
            }
        }
        _ => return Err(RuntimeTrap::error("invalid SIMD load source")),
    }
    Ok(lanes)
}

fn store<T: Lane, const N: usize>(
    lanes: [T; N], base: Val, window: Option<(i64, i64)>, offset: i64, arena: &mut Arena,
) -> Result<(), RuntimeTrap> {
    fn write<T: Lane, const N: usize>(values: &mut [Val], lanes: [T; N], window: Option<(i64, i64)>, offset: i64) -> Result<(), RuntimeTrap> {
        let range = span(values.len(), window, offset, N)?;
        for (slot, lane) in values[range].iter_mut().zip(lanes) {
            *slot = lane.scalar();
        }
        Ok(())
    }
    match base {
        Val::List(items) => write(&mut items.lock().unwrap(), lanes, window, offset),
        Val::ArenaList(list) => {
            for (index, lane) in span(list.len(arena), window, offset, N)?.zip(lanes) {
                list.write(arena, index, &lane.scalar());
            }
            Ok(())
        }
        _ => Err(RuntimeTrap::error("invalid SIMD store destination")),
    }
}

fn binary<T: Lane, const N: usize>(
    mut lhs: [T; N], rhs: [T; N], op: SimdOp, vector: impl FnOnce([T; N]) -> Val,
) -> Result<Val, RuntimeTrap> {
    if matches!(op, SimdOp::Eq | SimdOp::Lt) {
        let mut bits = 0u32;
        for (i, (left, right)) in lhs.into_iter().zip(rhs).enumerate() {
            let set = if matches!(op, SimdOp::Eq) { left == right } else { left < right };
            bits |= u32::from(set) << i;
        }
        return Ok(Val::Mask(N as u8, bits));
    }
    for (left, right) in lhs.iter_mut().zip(rhs) {
        *left = left.arithmetic(right, op)?;
    }
    Ok(vector(lhs))
}

fn ternary<T: Copy, const N: usize>(
    a: [T; N], b: [T; N], c: [T; N], f: impl Fn(T, T, T) -> T, vector: impl FnOnce([T; N]) -> Val,
) -> Val {
    let mut out = a;
    for i in 0..N {
        out[i] = f(a[i], b[i], c[i]);
    }
    vector(out)
}

impl SimdOp {
    pub(super) fn lookup(name: &str, ty: &Type) -> Option<Self> {
        let kind = || match ty {
            Type::Simd(kind) => *kind,
            _ => unreachable!(),
        };
        Some(match name {
            "simd_splat" => Self::Splat(kind()),
            "simd_load" => Self::Load(kind(), false),
            "simd_load_window" => Self::Load(kind(), true),
            "simd_store" => Self::Store(false),
            "simd_store_window" => Self::Store(true),
            "simd_extract" => Self::Extract,
            "simd_add" => Self::Add,
            "simd_sub" => Self::Sub,
            "simd_mul" => Self::Mul,
            "simd_min" => Self::Min,
            "simd_max" => Self::Max,
            "simd_eq" => Self::Eq,
            "simd_lt" => Self::Lt,
            "simd_fma" => Self::Fma,
            "simd_movemask" => Self::Movemask,
            "simd_any" => Self::Any,
            "simd_all" => Self::All,
            _ => return None,
        })
    }

    pub(super) fn run(self, stack: &mut Vec<Val>, arena: &mut Arena) -> Result<(), RuntimeTrap> {
        let value = match self {
            Self::Splat(kind) => {
                let scalar = pop(stack)?;
                match kind {
                    SimdKind::U8x16 => Val::SimdU8x16([u8::read(&scalar)?; 16]),
                    SimdKind::U8x32 => Val::SimdU8x32([u8::read(&scalar)?; 32]),
                    SimdKind::I64x4 => Val::SimdI64x4([i64::read(&scalar)?; 4]),
                    SimdKind::F32x4 => Val::SimdF32x4([f32::read(&scalar)?; 4]),
                    SimdKind::F32x8 => Val::SimdF32x8([f32::read(&scalar)?; 8]),
                    SimdKind::F64x2 => Val::SimdF64x2([f64::read(&scalar)?; 2]),
                }
            }
            Self::Load(kind, has_window) => {
                let offset = pop(stack)?.as_i64()?;
                let window = window(stack, has_window)?;
                let base = pop(stack)?;
                match kind {
                    SimdKind::U8x16 => Val::SimdU8x16(load(base, window, offset, arena)?),
                    SimdKind::U8x32 => Val::SimdU8x32(load(base, window, offset, arena)?),
                    SimdKind::I64x4 => Val::SimdI64x4(load(base, window, offset, arena)?),
                    SimdKind::F32x4 => Val::SimdF32x4(load(base, window, offset, arena)?),
                    SimdKind::F32x8 => Val::SimdF32x8(load(base, window, offset, arena)?),
                    SimdKind::F64x2 => Val::SimdF64x2(load(base, window, offset, arena)?),
                }
            }
            Self::Store(has_window) => {
                let offset = pop(stack)?.as_i64()?;
                let window = window(stack, has_window)?;
                let base = pop(stack)?;
                match pop(stack)? {
                    Val::SimdU8x16(x) => store(x, base, window, offset, arena)?,
                    Val::SimdU8x32(x) => store(x, base, window, offset, arena)?,
                    Val::SimdI64x4(x) => store(x, base, window, offset, arena)?,
                    Val::SimdF32x4(x) => store(x, base, window, offset, arena)?,
                    Val::SimdF32x8(x) => store(x, base, window, offset, arena)?,
                    Val::SimdF64x2(x) => store(x, base, window, offset, arena)?,
                    _ => return Err(RuntimeTrap::error("expected SIMD vector")),
                }
                Val::Void
            }
            Self::Extract => {
                let index = usize::try_from(pop(stack)?.as_i64()?).map_err(|_| bounds())?;
                fn extract<T: Lane>(lanes: &[T], index: usize) -> Result<Val, RuntimeTrap> {
                    Ok(lanes.get(index).ok_or_else(bounds)?.scalar())
                }
                match pop(stack)? {
                    Val::SimdU8x16(x) => extract(&x, index)?,
                    Val::SimdU8x32(x) => extract(&x, index)?,
                    Val::SimdI64x4(x) => extract(&x, index)?,
                    Val::SimdF32x4(x) => extract(&x, index)?,
                    Val::SimdF32x8(x) => extract(&x, index)?,
                    Val::SimdF64x2(x) => extract(&x, index)?,
                    _ => return Err(RuntimeTrap::error("expected SIMD vector")),
                }
            }
            Self::Movemask | Self::Any | Self::All => {
                let Val::Mask(width, bits) = pop(stack)? else {
                    return Err(RuntimeTrap::error("expected SIMD mask"));
                };
                match self {
                    Self::Movemask => Val::Int(i64::from(bits)),
                    Self::Any => Val::Bool(bits != 0),
                    Self::All => Val::Bool(bits == u32::MAX >> (32 - width)),
                    _ => unreachable!(),
                }
            }
            Self::Fma => {
                let c = pop(stack)?;
                let b = pop(stack)?;
                match (pop(stack)?, b, c) {
                    (Val::SimdF32x4(a), Val::SimdF32x4(b), Val::SimdF32x4(c)) => ternary(a, b, c, fused_f32, Val::SimdF32x4),
                    (Val::SimdF32x8(a), Val::SimdF32x8(b), Val::SimdF32x8(c)) => ternary(a, b, c, fused_f32, Val::SimdF32x8),
                    (Val::SimdF64x2(a), Val::SimdF64x2(b), Val::SimdF64x2(c)) => ternary(a, b, c, fused_f64, Val::SimdF64x2),
                    _ => return Err(RuntimeTrap::error("expected matching SIMD vectors")),
                }
            }
            Self::ScalarFma => {
                let c = pop(stack)?;
                let b = pop(stack)?;
                let a = pop(stack)?;
                scalar_fma(a, b, c)?
            }
            _ => {
                let rhs = pop(stack)?;
                match (pop(stack)?, rhs) {
                    (Val::SimdU8x16(a), Val::SimdU8x16(b)) => binary(a, b, self, Val::SimdU8x16)?,
                    (Val::SimdU8x32(a), Val::SimdU8x32(b)) => binary(a, b, self, Val::SimdU8x32)?,
                    (Val::SimdI64x4(a), Val::SimdI64x4(b)) => binary(a, b, self, Val::SimdI64x4)?,
                    (Val::SimdF32x4(a), Val::SimdF32x4(b)) => binary(a, b, self, Val::SimdF32x4)?,
                    (Val::SimdF32x8(a), Val::SimdF32x8(b)) => binary(a, b, self, Val::SimdF32x8)?,
                    (Val::SimdF64x2(a), Val::SimdF64x2(b)) => binary(a, b, self, Val::SimdF64x2)?,
                    _ => return Err(RuntimeTrap::error("expected matching SIMD vectors")),
                }
            }
        };
        stack.push(value);
        Ok(())
    }
}
