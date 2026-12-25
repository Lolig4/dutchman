//! Results of costly computations that depend on their arguments alone, kept for the next pass
//! over the same history: a pass repeats everything before the step that changed.
use std::collections::BTreeMap;
use std::sync::Mutex;

use sha2::{Digest, Sha256};

/// The digest of everything a computation reads.
pub(crate) struct Key(Sha256);

impl Key {
    pub(crate) fn new() -> Self {
        Self(Sha256::new())
    }

    /// Adds one argument. Each is digested by itself, so two of them cannot run together.
    pub(crate) fn with(mut self, argument: &[u8]) -> Self {
        self.0.update(Sha256::digest(argument));
        self
    }

    pub(crate) fn number(self, argument: f64) -> Self {
        self.with(&argument.to_bits().to_le_bytes())
    }

    /// Adds a JSON argument; `None` when it cannot be written, and then nothing is kept.
    pub(crate) fn json<T: serde::Serialize + ?Sized>(self, argument: &T) -> Option<Self> {
        Some(self.with(&serde_json::to_vec(argument).ok()?))
    }
}

/// The kept results of one computation.
pub(crate) struct Memo<T>(Mutex<BTreeMap<[u8; 32], T>>);

impl<T: Clone> Memo<T> {
    /// The most results kept; further ones are computed each time.
    const LIMIT: usize = 1024;

    pub(crate) const fn new() -> Self {
        Self(Mutex::new(BTreeMap::new()))
    }

    /// The result kept under `key`, or what `compute` gives. Without a key it is computed.
    pub(crate) fn get(&self, key: Option<Key>, compute: impl FnOnce() -> T) -> T {
        let Some(key) = key else {
            return compute();
        };
        let key: [u8; 32] = key.0.finalize().into();
        let known = self.0.lock().ok().and_then(|kept| kept.get(&key).cloned());
        if let Some(known) = known {
            return known;
        }
        let result = compute();
        if let Ok(mut kept) = self.0.lock() {
            if kept.len() < Self::LIMIT {
                kept.insert(key, result.clone());
            }
        }
        result
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{Key, Memo};

    #[test]
    fn the_same_arguments_are_computed_once_and_others_each_for_themselves() {
        let memo = Memo::new();
        let runs = std::cell::Cell::new(0);
        let asked = |key: Option<Key>| {
            memo.get(key, || {
                runs.set(runs.get() + 1);
                runs.get()
            })
        };
        assert_eq!(asked(Some(Key::new().with(b"ab").with(b"c"))), 1);
        assert_eq!(asked(Some(Key::new().with(b"ab").with(b"c"))), 1);
        assert_eq!(asked(Some(Key::new().with(b"a").with(b"bc"))), 2);
        assert_eq!(asked(Some(Key::new().number(0.0))), 3);
        assert_eq!(asked(Some(Key::new().number(-0.0))), 4);
        assert_eq!(asked(None), 5);
        assert_eq!(asked(None), 6);
    }
}
