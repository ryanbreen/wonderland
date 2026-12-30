//! Which files of a tree a search looks at: globs, the files that say what to ignore, and a walk
//! by many threads that keeps to them.
#![forbid(unsafe_code)]
pub mod glob;
pub mod rules;
pub mod walk;
