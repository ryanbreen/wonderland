//! What `describe` says of an expression or a type.
use crate::ast::*;
use crate::make::{exthdr_type, plain_type};
use crate::names::Names;
use crate::types::{self, Look, Ref};
use std::fmt::Write as _;

fn head(ty: Ref, size: &str) -> String {
    let mut out = format!("datatype {} ({})", ty.name, ty.about);
    if !ty.base.is_empty() {
        let _ = write!(out, " (basetype {})", ty.base);
    }
    if !size.is_empty() {
        let _ = write!(out, ", {size}");
    }
    out.push('\n');
    out
}

/// The words of a type with the numbers that they stand for.
fn words(ty: Ref, names: &Names) -> String {
    let mut out = String::new();
    if ty.look == Look::Protocol {
        let mut all = names.all_protocols();
        all.dedup_by_key(|p| p.1);
        for (name, number) in all {
            let _ = writeln!(out, "\t{name:<30}\t{number}");
        }
        return out;
    }
    let (list, from): (Vec<(String, u64)>, String) = if ty.words.is_empty() {
        let (path, list) = names.whole_list(ty.look);
        (list, format!(" from {path}"))
    } else {
        (ty.words.iter().map(|w| (w.0.into(), w.1)).collect(), String::new())
    };
    if list.is_empty() {
        return out;
    }
    let base = if ty.hex { "hexadecimal" } else { "decimal" };
    let _ = writeln!(out, "\npre-defined symbolic constants{from} (in {base}):");
    let width = ty.bits.div_ceil(8) as usize * 2;
    for (word, number) in list {
        let _ = match ty.hex {
            true => writeln!(out, "\t{word:<30}\t0x{number:0width$x}"),
            false => writeln!(out, "\t{word:<30}\t{number:>20}"),
        };
    }
    out
}

pub fn of_type(word: &str, names: &Names) -> String {
    match types::named(word) {
        Some(ty) => head(ty, &format!("{} bits", ty.bits)) + &words(ty, names),
        None => format!("symbol expression, {}", head(&types::INVALID, "")),
    }
}

pub fn of_expression(e: &Expr, names: &Names) -> String {
    let kind = match &e.node {
        Node::Payload(_) => "payload",
        Node::Exthdr(_) => "exthdr",
        Node::Meta(_) => "meta",
        Node::Ct(..) => "ct",
        Node::Fib { .. } => "fib",
        Node::Rt(_) => "rt",
        Node::Socket(..) => "socket",
        Node::Osf { .. } => "osf",
        Node::Ipsec { .. } => "xfrm",
        Node::Numgen { .. } => "numgen",
        Node::Jhash { .. } | Node::Symhash { .. } => "hash",
        _ => "symbol",
    };
    let part = match &e.node {
        // What only asks whether something is there is told as the first field of it.
        Node::Exthdr(x) if x.present => exthdr_type(&Exthdr { field: x.extra.map(|_| 0), present: false, ..*x }).first(),
        node => plain_type(node).first(),
    };
    // An address without its family has no type.
    let ty = match &e.node {
        _ if part.bits == 0 => &types::INVALID,
        Node::Payload(p) if p.header.is_none() => &types::HEXADECIMAL,
        _ => part.ty,
    };
    let size = match part.bits {
        0 => String::new(),
        bits if ty.look == Look::Text => format!("{} characters", bits / 8),
        bits => format!("{bits} bits"),
    };
    format!("{kind} expression, {}{}", head(ty, &size), words(ty, names))
}
