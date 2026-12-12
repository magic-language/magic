use std::cmp::Ordering;
use std::hash::{Hash, Hasher};
use std::ops::{Deref, Range};
use std::sync::{Arc, Weak};

#[derive(Debug, Clone)]
pub struct Text {
    data: Arc<str>,
    bytes: Range<usize>,
}

impl Text {
    pub(super) fn borrow_parts(&self) -> (Weak<str>, Range<usize>) {
        (Arc::downgrade(&self.data), self.bytes.clone())
    }

    pub fn view(&self, range: Range<usize>) -> Option<Self> {
        self.get(range.clone())?;
        let start = self.bytes.start;
        Some(Self { data: self.data.clone(), bytes: start + range.start..start + range.end })
    }
}

impl<T: Into<Arc<str>>> From<T> for Text {
    fn from(value: T) -> Self {
        let data = value.into();
        Self { bytes: 0..data.len(), data }
    }
}

impl Deref for Text {
    type Target = str;

    fn deref(&self) -> &str {
        &self.data[self.bytes.clone()]
    }
}

impl PartialEq for Text {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for Text {}

impl Hash for Text {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (**self).hash(state);
    }
}

impl Ord for Text {
    fn cmp(&self, other: &Self) -> Ordering {
        (**self).cmp(other)
    }
}

impl PartialOrd for Text {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
