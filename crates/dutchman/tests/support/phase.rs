//! Keep wall-clock integration checks separate from ordinary parallel test work.
use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

static TESTS: RwLock<()> = RwLock::new(());

// The lock protects scheduling, not application data. Recover after a failed test
// so the harness can still run and report all remaining tests.
pub(crate) fn parallel_test() -> RwLockReadGuard<'static, ()> {
    TESTS.read().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn exclusive_test() -> RwLockWriteGuard<'static, ()> {
    TESTS.write().unwrap_or_else(PoisonError::into_inner)
}
