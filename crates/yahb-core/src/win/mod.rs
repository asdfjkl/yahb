//! Low-level Win32 driver layer. All unsafe OS / COM calls stay inside `win`.

pub(crate) mod fs;
pub(crate) mod sys;
pub(crate) mod vss;
