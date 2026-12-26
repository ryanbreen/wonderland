//! Names that the engine itself knows. Each is a string of the heap with a fixed number.
#![allow(non_upper_case_globals)]
use crate::value::StrId;

macro_rules! text {
    ($name:ident) => {
        stringify!($name)
    };
    ($name:ident $text:literal) => {
        $text
    };
}
macro_rules! names {
    ($($name:ident $($text:literal)?),* $(,)?) => {
        #[allow(non_camel_case_types, dead_code, clippy::enum_variant_names)]
        enum N { $($name),* }
        $(#[allow(dead_code)] pub const $name: StrId = StrId(256 + N::$name as u32);)*
        pub const ALL: &[&str] = &[$(text!($name $($text)?)),*];
    };
}
names! {
    empty "",
    // Keywords, and names that are keywords in some places.
    r#break "break", case, r#catch "catch", class, r#const "const", r#continue "continue",
    debugger, default, delete, r#do "do", r#else "else", r#enum "enum", export, extends,
    r#false "false", finally, r#for "for", function, r#if "if", import, r#in "in", instanceof,
    new, null, r#return "return", super_ "super", switch, this, throw, r#true "true",
    r#try "try", r#typeof "typeof", var, void, r#while "while", with,
    implements, interface, r#let "let", package, private, protected, public, r#static "static",
    r#yield "yield", r#await "await", r#async "async", r#as "as", from, get, of, set,
    meta, target, eval, arguments,
    // Names that no program can write.
    star_default "*default*", hash_constructor "#constructor", special_this "%this",
    special_target "%target", special_function "%function",
    // Names of properties.
    __proto__, callee, cause, configurable, constructor, done, enumerable, errors, exec, flags,
    global, globalThis, groups, ignoreCase, index, indices, input, join, lastIndex, length,
    message, multiline, name, next, prototype, proxy, raw, reason, resolve, revoke, source,
    stack, status, sticky, then, toISOString, toJSON, toString, undefined, unicode,
    unicodeSets, value, valueOf, writable, has, keys, size, add, dotAll, hasIndices,
    promise, reject, call, apply, construct, defineProperty, deleteProperty,
    getOwnPropertyDescriptor, getPrototypeOf, isExtensible, ownKeys, preventExtensions,
    setPrototypeOf, rawJSON, fulfilled, rejected, maxByteLength, alphabet, lastChunkHandling,
    omitPadding, read, written, number, string, boolean, symbol, bigint, object, Infinity, NaN,
    anonymous, url, mode,
}

/// Whether a keyword can never be a name.
pub fn is_reserved(id: StrId) -> bool {
    (r#break.0..=with.0).contains(&id.0)
}
/// Whether strict code cannot use this as a name. `yield` is a matter of its own.
pub fn is_strict_reserved(id: StrId) -> bool {
    (implements.0..=r#static.0).contains(&id.0)
}
