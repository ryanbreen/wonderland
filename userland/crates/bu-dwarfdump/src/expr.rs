use super::*;
// AADWARF64 §4, the AMD64 ABI §3.6, and the Intel386 ABI §2.4.
pub(super) fn reg(m: u16, n: u64) -> String {
    let at = |names: &[&str], first: u64| names.get((n - first) as usize).map(|s| s.to_string());
    const SEGMENTS: [&str; 6] = ["es", "cs", "ss", "ds", "fs", "gs"];
    let name = match (m, n) {
        (183, 0..=30) => Some(format!("x{n}")),
        (183, 31) => Some("sp".into()),
        (183, 33) => Some("elr".into()),
        (183, 46) => Some("vg".into()),
        (183, 47) => Some("ffr".into()),
        (183, 48..=63) => Some(format!("p{}", n - 48)),
        (183, 64..=95) => Some(format!("v{}", n - 64)),
        (183, 96..=127) => Some(format!("z{}", n - 96)),
        (62, 0..=16) => at(
            &[
                "rax", "rdx", "rcx", "rbx", "rsi", "rdi", "rbp", "rsp", "r8", "r9", "r10", "r11",
                "r12", "r13", "r14", "r15", "rip",
            ],
            0,
        ),
        (62, 17..=32) => Some(format!("xmm{}", n - 17)),
        (62, 33..=40) => Some(format!("st{}", n - 33)),
        (62, 41..=48) => Some(format!("mm{}", n - 41)),
        (62, 49) => Some("rflags".into()),
        (62, 50..=55) => at(&SEGMENTS, 50),
        (62, 58..=59) => at(&["fs.base", "gs.base"], 58),
        (62, 62..=66) => at(&["tr", "ldtr", "mxcsr", "fcw", "fsw"], 62),
        (62, 67..=82) => Some(format!("xmm{}", n - 51)),
        (62, 118..=125) => Some(format!("k{}", n - 118)),
        (62, 126..=129) => Some(format!("bnd{}", n - 126)),
        (3, 0..=9) => at(
            &[
                "eax", "ecx", "edx", "ebx", "esp", "ebp", "esi", "edi", "eip", "eflags",
            ],
            0,
        ),
        (3, 11..=18) => Some(format!("st{}", n - 11)),
        (3, 21..=28) => Some(format!("xmm{}", n - 21)),
        (3, 29..=36) => Some(format!("mm{}", n - 29)),
        (3, 37..=39) => at(&["fcw", "fsw", "mxcsr"], 37),
        (3, 40..=45) => at(&SEGMENTS, 40),
        (3, 48..=49) => at(&["tr", "ldtr"], 48),
        (3, 93..=100) => Some(format!("k{}", n - 93)),
        _ => None,
    };
    name.unwrap_or_else(|| format!("r{n}"))
}
// A type named by its place in the unit; 0 is the generic type.
fn kind(cu: &info::Unit, at: u64) -> String {
    if at == 0 {
        "0".into()
    } else {
        hex(cu.offset.wrapping_add(at))
    }
}
fn bytes(block: &[u8], out: Out) -> Res {
    write!(out, "{} byte block: ", block.len())?;
    for v in block {
        write!(out, "{v:x} ")?
    }
    Ok(())
}
// DWARF 5 §2.5 and §7.7. GNU entry values use the same nested encoding.
pub(super) fn dump(b: &[u8], cu: &info::Unit, m: u16, out: Out, depth: u8) -> Res {
    if depth > 16 {
        return Err(Bad);
    }
    let mut r = Reader::new(b, cu.big);
    while !r.data.is_empty() {
        if r.pos > 0 {
            write!(out, "; ")?
        }
        let op = r.byte()?;
        // DWARF 5 defines the operations 3 to 0xa9 less a few; the rest belong to vendors.
        if matches!(op, 0..=2 | 4 | 5 | 7 | 0xa2 | 0xa7 | 0xaa..=0xdf) {
            write!(out, "(Unknown location op {})", hex(op.into()))?;
            break;
        }
        if matches!(op, 0xe7..=0xef | 0xfe | 0xff) {
            write!(out, "(User defined location op {})", hex(op.into()))?;
            break;
        }
        write!(out, "DW_OP_")?;
        if op >= 0xf0 && op != 0xf8 {
            write!(out, "GNU_")?
        }
        let offset = if cu.version == 2 { cu.addr } else { cu.w };
        match op {
            3 => write!(out, "addr: {:x}", r.num(cu.addr)?)?,
            6 => write!(out, "deref")?,
            8..=15 => {
                let n = 1 << ((op - 8) / 2);
                let v = r.num(n)?;
                if op % 2 == 0 {
                    write!(out, "const{n}u: {v}")?
                } else {
                    let s = 64 - n * 8;
                    write!(out, "const{n}s: {}", ((v << s) as i64) >> s)?
                }
            }
            16 => write!(out, "constu: {}", r.u()?)?,
            17 => write!(out, "consts: {}", r.s()?)?,
            21 => write!(out, "pick: {}", r.byte()?)?,
            35 => write!(out, "plus_uconst: {}", r.u()?)?,
            40 | 47 => write!(
                out,
                "{}: {}",
                if op == 40 { "bra" } else { "skip" },
                r.num(2)? as i16
            )?,
            18..=47 => write!(
                out,
                "{}",
                [
                    "dup",
                    "drop",
                    "over",
                    "pick",
                    "swap",
                    "rot",
                    "xderef",
                    "abs",
                    "and",
                    "div",
                    "minus",
                    "mod",
                    "mul",
                    "neg",
                    "not",
                    "or",
                    "plus",
                    "plus_uconst",
                    "shl",
                    "shr",
                    "shra",
                    "xor",
                    "bra",
                    "eq",
                    "ge",
                    "gt",
                    "le",
                    "lt",
                    "ne",
                    "skip"
                ][(op - 18) as usize]
            )?,
            0x30..=0x4f => write!(out, "lit{}", op - 0x30)?,
            0x50..=0x8f => {
                let n = (op - 0x50) % 32;
                let base = op >= 0x70;
                write!(out, "{}reg{n} ({})", if base { "b" } else { "" }, reg(m, n))?;
                if base {
                    write!(out, ": {}", r.s()?)?
                }
            }
            0x90 | 0x92 => {
                let n = r.u()?;
                write!(
                    out,
                    "{}regx: {n} ({})",
                    if op == 0x92 { "b" } else { "" },
                    reg(m, n)
                )?;
                if op == 0x92 {
                    write!(out, " {}", r.s()?)?
                }
            }
            0x91 => write!(out, "fbreg: {}", r.s()?)?,
            0x93 => write!(out, "piece: {}", r.u()?)?,
            0x94 | 0x95 => write!(
                out,
                "{}deref_size: {}",
                if op == 0x95 { "x" } else { "" },
                r.byte()?
            )?,
            0x96 => write!(out, "nop")?,
            0x97 => write!(out, "push_object_address")?,
            0x9b => write!(out, "form_tls_address")?,
            0x9c => write!(out, "call_frame_cfa")?,
            0x9d => write!(out, "bit_piece: size: {} offset: {} ", r.u()?, r.u()?)?,
            0x98 => write!(out, "call2: <{}>", hex(r.num(2)? as i16 as u64))?,
            0x99 => write!(out, "call4: <{}>", hex(r.num(4)? as i32 as u64))?,
            0x9a => write!(out, "call_ref: <{}>", hex(r.num(offset)?))?,
            0x9e => {
                write!(out, "implicit_value ")?;
                bytes(r.block()?, out)?
            }
            0x9f => write!(out, "stack_value")?,
            0xa0 | 0xf2 => write!(
                out,
                "implicit_pointer: <{}> {}",
                hex(r.num(offset)?),
                r.s()?
            )?,
            0xa1 => write!(out, "addrx <{}>", hex(r.u()?))?,
            0xfb => write!(out, "addr_index <{}>", hex(r.u()?))?,
            0xfc => write!(out, "const_index <{}>", hex(r.u()?))?,
            0xa3 | 0xf3 => {
                write!(out, "entry_value: (")?;
                dump(r.block()?, cu, m, out, depth + 1)?;
                write!(out, ")")?
            }
            0xa4 | 0xf4 => {
                write!(out, "const_type: <{}>  ", kind(cu, r.u()?))?;
                let len = r.byte()?;
                bytes(r.take(len as usize)?, out)?
            }
            0xa5 | 0xf5 => {
                let n = r.u()?;
                write!(
                    out,
                    "regval_type: {n} ({}) <{}>",
                    reg(m, n),
                    kind(cu, r.u()?)
                )?
            }
            0xa6 | 0xf6 => write!(out, "deref_type: {} <{}>", r.byte()?, kind(cu, r.u()?))?,
            0xa8 | 0xf7 => write!(out, "convert <{}>", kind(cu, r.u()?))?,
            0xa9 | 0xf9 => write!(out, "reinterpret <{}>", kind(cu, r.u()?))?,
            0xe0 => write!(out, "GNU_push_tls_address or DW_OP_HP_unknown")?,
            0xe1..=0xe6 => write!(
                out,
                "HP_{}",
                [
                    "is_value",
                    "fltconst4",
                    "fltconst8",
                    "mod_range",
                    "unmod_range",
                    "tls"
                ][(op - 0xe1) as usize]
            )?,
            0xf0 => write!(out, "uninit")?,
            // The Linux Standard Base's DWARF extensions: a pointer's encoding, and the pointer.
            0xf1 => {
                let form = r.byte()?;
                let size = match form & 7 {
                    2 => 2,
                    3 => 4,
                    4 => 8,
                    _ => cu.addr,
                };
                let mut v = r.num(size)?;
                if form & 8 != 0 && size < 8 {
                    let s = 64 - 8 * size as u32;
                    v = ((v << s) as i64 >> s) as u64
                }
                write!(out, "encoded_addr: fmt:{form:02x} addr:{v:08x}")?
            }
            0xf8 => write!(out, "PGI_omp_thread_num")?,
            0xfa => write!(out, "parameter_ref: <{}>", hex(r.num(4)?))?,
            0xfd => write!(out, "variable_value: <{}>", hex(r.num(offset)?))?,
            _ => return Err(Bad),
        }
    }
    Ok(())
}
