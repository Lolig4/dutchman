//! Exit statuses defined by the CLI, excluding statuses forwarded from external tools.

pub(crate) const SUCCESS: u8 = 0;
pub(crate) const FAILURE: u8 = 1;
pub(crate) const USAGE: u8 = 2;
pub(crate) const PARTIAL: u8 = 3;
pub(crate) const PANIC: u8 = 101;
pub(crate) const CANCELLED: u8 = 130;
pub(crate) const READER_CLOSED: u8 = 141;
