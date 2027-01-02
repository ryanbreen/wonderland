//! A JavaScript engine by ECMA-262, for programs that want to run scripts.
//!
//! It depends on nothing but the standard library of Rust. What it needs from the system comes
//! through the trait [`Host`]. The README in this folder says what it covers.
#![forbid(unsafe_code)]
// The conversions have the names of the standard, and may run code.
#![allow(clippy::wrong_self_convention)]
mod ast;
mod bigint;
mod builtins;
mod code;
mod compile;
mod convert;
mod dynamic;
mod func;
mod generator;
mod heap;
mod host;
mod interp;
mod iterate;
mod kinds;
mod lexer;
mod module;
mod names;
mod natural;
mod number;
mod object;
mod outside;
mod parser;
mod promise;
mod proxy;
mod regexp;
mod scope;
mod show;
mod stack;
mod string;
mod tables;
mod unicode;
mod value;
mod vm;

pub use code::ErrorKind;
pub use dynamic::{Fault, Ran};
pub use host::{Host, Module};
pub use kinds::{Call, Def, NativeFn};
pub use outside::{Answer, Answers, Name, Reach};
pub use show::quoted;
pub use string::JsStr;
pub use value::{Key, ObjId, Res, StrId, Value};
pub use vm::{Handle, Limits, Vm};
