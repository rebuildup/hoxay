//! Integration-test target root for `tests/client/` modules (issue
//! #1651): without this file cargo never compiled the codec/session
//! tests below, leaving dead coverage.

mod link;
mod session;
