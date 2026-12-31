//! The commands around the formatter of bu-roff: troff(1) and groff(1), the
//! preprocessors that turn other languages into roff, and the drivers that turn
//! the formatter's output into documents.
#![forbid(unsafe_code)]
pub mod eqn;
pub mod filters;
pub mod groff;
pub mod grohtml;
pub mod gropdf;
pub mod grops;
pub mod grotty;
pub mod macros;
mod markup;
pub mod names;
pub mod output;
pub mod pic;
pub mod preconv;
pub mod soelim;
pub mod source;
pub mod tbl;
pub mod troff;
