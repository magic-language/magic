use std::ops::Range;
use std::sync::{Arc, Mutex, Weak};

use super::{Arena, RuntimeCtx, RuntimeTrap, Val, lexical_arena::ArenaList, pop};

#[derive(Debug, Clone)]
enum Owner {
    Bytes(Weak<Mutex<Vec<Val>>>),
    Text(Weak<str>),
    ArenaBytes(ArenaList),
}

#[derive(Debug, Clone)]
pub struct View {
    owner: Owner,
    span: Range<usize>,
}

impl View {
    fn bytes(owner: &Arc<Mutex<Vec<Val>>>) -> Self {
        Self { owner: Owner::Bytes(Arc::downgrade(owner)), span: 0..owner.lock().unwrap().len() }
    }

    pub(super) fn with_span<T>(&self, arena: &Arena, f: impl FnOnce(Span<'_>) -> T) -> Result<T, RuntimeTrap> {
        let expired = || RuntimeTrap::error("view owner is no longer live");
        match &self.owner {
            Owner::Bytes(owner) => {
                let owner = owner.upgrade().ok_or_else(expired)?;
                let bytes = owner.lock().unwrap();
                Ok(f(Span::List(bytes.get(self.span.clone()).ok_or_else(expired)?)))
            }
            Owner::ArenaBytes(owner) => {
                Ok(f(Span::Bytes(owner.byte_span(arena, self.span.clone()).ok_or_else(expired)?)))
            }
            Owner::Text(owner) => {
                let owner = owner.upgrade().ok_or_else(expired)?;
                Ok(f(Span::Bytes(owner.as_bytes().get(self.span.clone()).ok_or_else(expired)?)))
            }
        }
    }

    fn subview(&self, a: usize, b: usize) -> View {
        View { owner: self.owner.clone(), span: self.span.start + a..self.span.start + b }
    }

    pub(super) fn len(&self) -> usize {
        self.span.len()
    }

    pub(super) fn get(&self, index: i64, arena: &Arena) -> Result<u8, RuntimeTrap> {
        self.with_span(arena, |span| span.get(index as usize))?
            .ok_or_else(|| RuntimeTrap::invalid_access(index, self.len()))
    }

    pub(super) fn equal(&self, other: &Self, arena: &Arena) -> Result<bool, RuntimeTrap> {
        Ok(self.len() == other.len() && self.matches(other, 0, arena)?)
    }

    fn matches(&self, other: &Self, at: usize, arena: &Arena) -> Result<bool, RuntimeTrap> {
        if let (Owner::Bytes(x), Owner::Bytes(y)) = (&self.owner, &other.owner)
            && Weak::ptr_eq(x, y)
        {
            let owner = x.upgrade().ok_or_else(|| RuntimeTrap::error("view owner is no longer live"))?;
            let lock = owner.lock().unwrap();
            let left = lock.get(self.span.start + at..self.span.end);
            let right = lock.get(other.span.clone());
            let (Some(left), Some(right)) = (left, right) else {
                return Err(RuntimeTrap::error("view owner is no longer live"));
            };
            return Ok(Span::List(left).starts_with(Span::List(right)));
        }
        self.with_span(arena, |left| other.with_span(arena, |right| left.matches(right, at)))?
    }
}

#[derive(Clone, Copy)]
pub(super) enum Span<'a> {
    Bytes(&'a [u8]),
    List(&'a [Val]),
}

impl Span<'_> {
    fn len(self) -> usize {
        match self {
            Self::Bytes(bytes) => bytes.len(),
            Self::List(bytes) => bytes.len(),
        }
    }

    pub(super) fn get(self, at: usize) -> Option<u8> {
        match self {
            Self::Bytes(bytes) => bytes.get(at).copied(),
            Self::List(bytes) => match bytes.get(at) {
                Some(Val::U8(byte)) => Some(*byte),
                _ => None,
            },
        }
    }

    fn at(self, at: usize) -> u8 {
        self.get(at).expect("checked byte span")
    }

    fn matches(self, other: Self, at: usize) -> bool {
        (0..other.len()).all(|i| self.at(at + i) == other.at(i))
    }

    fn starts_with(self, other: Self) -> bool {
        self.matches(other, 0)
    }

    fn find(self, byte: u8, start: usize) -> Option<usize> {
        (start..self.len()).find(|&i| self.at(i) == byte)
    }

    fn boundary(self, at: usize) -> bool {
        at == self.len() || self.at(at) & 0xc0 != 0x80
    }

    fn utf8(self) -> bool {
        let mut at = 0;
        while at < self.len() {
            let width = match self.at(at) {
                0..=127 => 1,
                0xc2..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf4 => 4,
                _ => return false,
            };
            if width > self.len() - at {
                return false;
            }
            let mut bytes = [0; 4];
            for (i, byte) in bytes[..width].iter_mut().enumerate() {
                *byte = self.at(at + i);
            }
            if std::str::from_utf8(&bytes[..width]).is_err() {
                return false;
            }
            at += width;
        }
        true
    }

    fn parse_i64(self) -> Option<i64> {
        let first = self.get(0)?;
        let start = usize::from(matches!(first, b'+' | b'-'));
        if start == self.len() {
            return None;
        }
        let negative = first == b'-';
        let mut value = 0i64;
        for i in start..self.len() {
            let digit = self.at(i).checked_sub(b'0').filter(|&x| x < 10)?;
            value = value.checked_mul(10)?;
            value = if negative {
                value.checked_sub(i64::from(digit))?
            } else {
                value.checked_add(i64::from(digit))?
            };
        }
        Some(value)
    }
}

#[derive(Clone, Copy, Debug)]
pub enum ViewOp {
    BorrowBytes,
    BorrowText,
    Len,
    Slice(bool),
    StartsWith,
    EndsWith,
    Find,
    Split(bool),
    Parse,
    Utf8,
    Owned(bool),
}

impl ViewOp {
    pub(super) fn lookup(name: &str) -> Option<Self> {
        Some(match name {
            "bytes_view" => Self::BorrowBytes,
            "str_view" => Self::BorrowText,
            "view_len" => Self::Len,
            "view_slice" => Self::Slice(false),
            "text_view_slice" => Self::Slice(true),
            "view_starts_with" => Self::StartsWith,
            "view_ends_with" => Self::EndsWith,
            "view_find_byte" => Self::Find,
            "view_split_once" => Self::Split(false),
            "text_view_split_once" => Self::Split(true),
            "view_parse_i64" => Self::Parse,
            "view_utf8" => Self::Utf8,
            "view_to_owned" => Self::Owned(false),
            "text_view_to_owned" => Self::Owned(true),
            _ => return None,
        })
    }

    pub(super) fn run(self, stack: &mut Vec<Val>, rt: &mut RuntimeCtx) -> Result<(), RuntimeTrap> {
        let pop_view = |stack: &mut Vec<Val>| match pop(stack)? {
            Val::View(view) => Ok(view),
            _ => Err(RuntimeTrap::error("expected view")),
        };
        let some = |v| Val::Some(Box::new(v));
        let result = match self {
            Self::BorrowBytes => {
                let view = match pop(stack)? {
                    Val::List(owner) => View::bytes(&owner),
                    Val::ArenaList(owner) => {
                        let span = 0..owner.len(&rt.arena);
                        View { owner: Owner::ArenaBytes(owner), span }
                    }
                    _ => return Err(RuntimeTrap::error("expected byte list")),
                };
                Val::View(view)
            }
            Self::BorrowText => {
                let Val::Str(owner) = pop(stack)? else { return Err(RuntimeTrap::error("expected text")) };
                let (owner, span) = owner.borrow_parts();
                Val::View(View { owner: Owner::Text(owner), span })
            }
            Self::Len => Val::Int(pop_view(stack)?.len() as i64),
            Self::Slice(text) => {
                let hi = pop(stack)?.as_i64()?;
                let lo = pop(stack)?.as_i64()?;
                let view = pop_view(stack)?;
                if lo < 0 || lo > hi || hi as u64 > view.len() as u64 {
                    return Err(RuntimeTrap::error("view slice out of bounds"));
                }
                let (lo, hi) = (lo as usize, hi as usize);
                if text && !view.with_span(&rt.arena, |span| span.boundary(lo) && span.boundary(hi))? {
                    return Err(RuntimeTrap::error("view slice must start and end at a UTF-8 boundary"));
                }
                Val::View(view.subview(lo, hi))
            }
            Self::StartsWith | Self::EndsWith => {
                let other = pop_view(stack)?;
                let view = pop_view(stack)?;
                let matched = if let Some(left) = view.len().checked_sub(other.len()) {
                    view.matches(&other, if matches!(self, Self::EndsWith) { left } else { 0 }, &rt.arena)?
                } else {
                    false
                };
                Val::Bool(matched)
            }
            Self::Find => {
                let start = pop(stack)?.as_i64()? as usize;
                let byte = pop(stack)?.as_i64()? as u8;
                let view = pop_view(stack)?;
                rt.charge_fuel(view.len().saturating_sub(start) as u64)?;
                let found = view.with_span(&rt.arena, |s| s.find(byte, start))?;
                Val::Int(found.map_or(-1, |i| i as i64))
            }
            Self::Split(text) => {
                let byte = pop(stack)?.as_i64()? as u8;
                let view = pop_view(stack)?;
                if text && !byte.is_ascii() {
                    Val::None
                } else {
                    rt.charge_fuel(view.len() as u64)?;
                    match view.with_span(&rt.arena, |s| s.find(byte, 0))? {
                        Some(at) => some(Val::Struct(rt.fields(vec![
                            Val::View(view.subview(0, at)), Val::View(view.subview(at + 1, view.len())),
                        ])?)),
                        None => Val::None,
                    }
                }
            }
            Self::Parse => {
                let view = pop_view(stack)?;
                rt.charge_fuel(view.len() as u64)?;
                view.with_span(&rt.arena, |span| span.parse_i64())?.map_or(Val::None, |i| some(Val::Int(i)))
            }
            Self::Utf8 => {
                let view = pop_view(stack)?;
                rt.charge_fuel(view.len() as u64)?;
                if view.with_span(&rt.arena, |span| span.utf8())? { some(Val::View(view)) } else { Val::None }
            }
            Self::Owned(text) => {
                let view = pop_view(stack)?;
                if text {
                    rt.charge_heap(view.len())?;
                    let bytes: Vec<_> = view.with_span(&rt.arena, |s| (0..s.len()).map(|i| s.at(i)).collect())?;
                    let string = String::from_utf8(bytes).map_err(|_| RuntimeTrap::error("invalid UTF-8 view"))?;
                    Val::Str(string.into())
                } else {
                    rt.charge_heap(view.len().saturating_mul(16))?;
                    let bytes = view.with_span(&rt.arena, |s| (0..s.len()).map(|i| Val::U8(s.at(i))).collect())?;
                    Val::List(Arc::new(Mutex::new(bytes)))
                }
            }
        };
        stack.push(result);
        Ok(())
    }
}
