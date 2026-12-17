//! Deterministic proof work, independent of elapsed time.
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// Calibration: three empty measured CLI inspections on 2026-12-14 took
/// 0.3631, 0.0085 and 0.0085 seconds (cold launch included). Round the largest
/// up to 0.5 s per call: the former 120 s allowance becomes 240 calls.
/// These are fixed policy numbers, never recalibrated on the user's machine.
pub(crate) const CALL_COST_MS: u128 = 500;

pub(crate) const TRANSPORT_STOP: &str =
    "verification stopped; the built design is kept and remaining features are not checked";

#[derive(Debug)]
pub(crate) struct Budget {
    left: AtomicUsize,
    limit: usize,
    name: &'static str,
    exhausted: std::sync::atomic::AtomicBool,
}

impl Budget {
    pub(crate) fn new(limit: usize, name: &'static str) -> Self {
        #[cfg(test)]
        let limit = TEST_LIMIT.with(|slot| {
            slot.get()
                .filter(|(key, _)| *key == name)
                .map_or(limit, |(_, n)| n)
        });
        Self {
            left: AtomicUsize::new(limit),
            limit,
            name,
            exhausted: std::sync::atomic::AtomicBool::new(false),
        }
    }
    pub(crate) fn calls(allowance: Duration, name: &'static str) -> Self {
        let limit = usize::try_from(allowance.as_millis() / CALL_COST_MS).unwrap_or(usize::MAX);
        Self::new(limit, name)
    }
    pub(crate) fn charge(&self) -> Result<(), String> {
        // compare_exchange is available on the Rust 1.88 floor as well as newer
        // compilers, where fetch_update has been renamed.
        let mut left = self.left.load(Ordering::Relaxed);
        loop {
            let Some(next) = left.checked_sub(1) else {
                self.exhausted.store(true, Ordering::Relaxed);
                return Err(self.reason());
            };
            match self
                .left
                .compare_exchange_weak(left, next, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => return Ok(()),
                Err(actual) => left = actual,
            }
        }
    }
    pub(crate) fn refusal(&self) -> Option<String> {
        self.exhausted
            .load(Ordering::Relaxed)
            .then(|| self.reason())
    }
    pub(crate) fn reason(&self) -> String {
        format!(
            "{} exhausted its work budget of {} proof steps",
            self.name, self.limit
        )
    }
}

#[cfg(test)]
thread_local! {
    static TEST_LIMIT: std::cell::Cell<Option<(&'static str, usize)>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) fn with_limit<T>(name: &'static str, limit: usize, run: impl FnOnce() -> T) -> T {
    struct Reset(Option<(&'static str, usize)>);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_LIMIT.with(|slot| slot.set(self.0));
        }
    }
    let _reset = Reset(TEST_LIMIT.with(|slot| slot.replace(Some((name, limit)))));
    run()
}
