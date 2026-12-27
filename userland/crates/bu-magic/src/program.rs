//! Compiled code that is not for a processor, and what goes with it.
use crate::{be16, be32, date, field, hex, le16, le32, le64, say, signed, string, Match, Sign};

const JAVA: &str = "application/x-java-applet";
const SIGNS: &[Sign] = &[
    // LLVM, "LLVM Bitcode File Format", "Magic Numbers".
    (0, b"BC\xc0\xde", "LLVM IR bitcode", "", ""),
    // Clang, "Precompiled Header and Modules Internals", "AST File Contents".
    (0, b"CPCH", "LLVM Pre-compiled header file", "", ""),
    // "Java Object Serialization Specification", section 6.4.2.
    (
        0,
        b"\xac\xed\0\x05",
        "Java serialization data, version 5",
        "",
        "",
    ),
    // The Erlang documentation of beam_lib, which gives the chunks of a file.
    (8, b"BEAM", "Erlang BEAM file", "", ""),
];

pub fn identify(head: &[u8]) -> Option<Match> {
    signed(head, SIGNS)
        .or_else(|| wrapper(head))
        .or_else(|| phar(head))
        .or_else(|| java(head))
        .or_else(|| android(head))
        .or_else(|| python(head))
        .or_else(|| portable(head))
        .or_else(|| boot(head))
}

/// LLVM, "LLVM Bitcode File Format", "Bitcode Wrapper Format". The processor has the
/// number that Mach-O gives it.
fn wrapper(head: &[u8]) -> Option<Match> {
    if !head.starts_with(b"\xde\xc0\x17\x0b") {
        return None;
    }
    let processor = match le32(head, 16)? {
        7 => " i386",
        0x0100_0007 => " x86_64",
        12 => " arm",
        18 => " ppc",
        _ => "",
    };
    let words = format!("LLVM bitcode, wrapper{processor}");
    Some(Match::new(words, ""))
}

/// The PHP manual, "Phar Signature format": the last eight bytes. A program that PHP runs
/// comes first.
fn phar(head: &[u8]) -> Option<Match> {
    if !head.starts_with(b"#!") && !head.starts_with(b"<?php") {
        return None;
    }
    let kind = head.strip_suffix(b"GBMB")?.last_chunk::<4>()?;
    let sum = match u32::from_le_bytes(*kind) {
        1 => "MD5",
        2 => "SHA1",
        3 => "SHA256",
        4 => "SHA512",
        16 => "OpenSSL",
        _ => return None,
    };
    let words = format!("PHP phar archive with {sum} signature");
    Some(Match::new(words, "").extensions("phar"))
}

/// The Java Virtual Machine Specification, sections 4.1 and 4.10 (table 4.1-A),
/// and what the JDK's keytool and jmod write.
fn java(head: &[u8]) -> Option<Match> {
    let answer = |text: String, mime| Some(Match::new(text, mime));
    match head.first_chunk()? {
        b"\xca\xfe\xba\xbe" => {}
        b"\xfe\xed\xfe\xed" => {
            return answer("Java KeyStore".into(), "application/x-java-keystore")
        }
        b"\xce\xce\xce\xce" => {
            return answer(
                "Java JCE KeyStore".into(),
                "application/x-java-jce-keystore",
            )
        }
        b"\xca\xfe\xd0\x0d" => {
            // JSR 200, "Network Transfer Format", section 5.2.
            let text = format!(
                "JAR compressed with pack200, version {}.{}",
                head.get(5)?,
                head.get(4)?
            );
            return answer(text, "application/x-java-pack200");
        }
        &[b'J', b'M', major, minor] if major == 1 => {
            let text = format!("Java jmod module version {major}.{minor}");
            return answer(text, "application/x-java-jmod");
        }
        _ => return None,
    }
    let (minor, major) = (be16(head, 4)?, be16(head, 6)?);
    // A Mach-O file for several processors has the same number, then a count.
    if major < 44 {
        return None;
    }
    let mut text = format!("compiled Java class data, version {major}.{minor}");
    match (major, minor) {
        (46..=52, 0) => text += &format!(" (Java 1.{})", major - 44),
        (53.., 0) => text += &format!(" (Java SE {})", major - 44),
        _ => {}
    }
    answer(text, JAVA).map(|m| m.extensions("class"))
}

/// The Android Open Source Project, "Dalvik Executable format", "DEX_FILE_MAGIC".
fn android(head: &[u8]) -> Option<Match> {
    let version = |rest: &[u8]| rest.starts_with(b"0") && rest.get(3) == Some(&0);
    let (words, rest) = if let Some(rest) = head.strip_prefix(b"dex\n") {
        ("", rest)
    } else {
        (" (optimized for host)", head.strip_prefix(b"dey\n")?)
    };
    version(rest).then(|| {
        let mut out = format!("Dalvik dex file{words} version ").into_bytes();
        out.extend(&rest[..3]);
        Match::new(out, "")
    })
}

/// PEP 552 and the documentation of Python's importlib: a number that each
/// release changes, a carriage return, and a line feed. From 3.7, flags tell
/// whether a time and a size follow or a hash. The numbers are those that the
/// releases themselves write.
fn python(head: &[u8]) -> Option<Match> {
    const MIME: &str = "application/x-bytecode.python";
    if head.get(2..4)? != b"\r\n" {
        return None;
    }
    let magic = le16(head, 0)?;
    let old = match magic {
        20121 => "1.5",
        50428 => "1.6",
        50823 => "2.0",
        60202 => "2.1",
        60717 => "2.2",
        62011 | 62021 => "2.3",
        62041 | 62051 | 62061 => "2.4",
        62071..=62131 => "2.5",
        62151 | 62161 => "2.6",
        62171..=62211 => "2.7",
        3000..=3131 => "3.0",
        3141 | 3151 => "3.1",
        3160..=3180 => "3.2",
        3190..=3230 => "3.3",
        3250..=3310 => "3.4",
        3320..=3350 => "3.5.1-",
        3351 => "3.5.2+",
        3360..=3379 => "3.6",
        _ => "",
    };
    if !old.is_empty() {
        return Some(Match::new(format!("python {old} byte-compiled"), MIME));
    }
    let release = match magic {
        3390..=3394 => 7,
        3400..=3413 => 8,
        3420..=3425 => 9,
        3430..=3439 => 10,
        3450..=3495 => 11,
        3500..=3531 => 12,
        3550..=3571 => 13,
        3600..=3627 => 14,
        _ => return None,
    };
    let mut out = format!("Byte-compiled Python module for CPython 3.{release} (magic: {magic})")
        .into_bytes();
    match le32(head, 4)? {
        0 => {
            let (time, size) = (date(le32(head, 8)?), le32(head, 12)?);
            say!(out, ", timestamp-based, .py timestamp: {time} UTC");
            say!(out, ", .py size: {size} bytes");
        }
        flags => {
            let state = if flags & 2 != 0 { "set" } else { "unset" };
            say!(out, ", hash-based, check-source flag {state}");
            say!(out, ", hash: {}", hex(le64(head, 8)?));
        }
    }
    Some(Match::new(out, MIME))
}

/// WebAssembly Core Specification, section 5.5.16. Lua's reference manual says
/// that compiled chunks start with an escape, and luac writes the version next.
/// The SPIR-V Specification, section 2.3, "Physical Layout of a SPIR-V Module".
/// The GNU Emacs Lisp Reference Manual, "Byte Compilation".
fn portable(head: &[u8]) -> Option<Match> {
    if let Some(rest) = head.strip_prefix(b"\0asm") {
        let version = le32(rest, 0)?;
        let mut text = format!("WebAssembly (wasm) binary module version {}", hex(version));
        if version == 1 {
            text += " (MVP)";
        }
        return Some(Match::new(text, "application/wasm").extensions("wasm"));
    }
    if let Some(&[version, ..]) = head.strip_prefix(b"\x1bLua") {
        let (major, minor) = (version >> 4, version & 15);
        return Some(Match::new(
            format!("Lua bytecode, version {major}.{minor}"),
            "",
        ));
    }
    if let Some(&[version, 0, 0, 0, ..]) = head.strip_prefix(b";ELC") {
        let text = format!("Emacs/XEmacs v{version} byte-compiled Lisp data");
        return Some(Match::new(text, "application/x-elc").extensions("elc"));
    }
    let (order, word): (_, fn(&[u8], usize) -> Option<u32>) = match (le32(head, 0)?, be32(head, 0)?)
    {
        (0x0723_0203, _) => ("little", le32),
        (_, 0x0723_0203) => ("big", be32),
        _ => return None,
    };
    let text = format!(
        "Khronos SPIR-V binary, {order}-endian, version 0x{:06x}, generator 0x{:06x}",
        word(head, 4)?,
        word(head, 8)?,
    );
    Some(Match::new(text, ""))
}

/// Devicetree Specification 0.4, section 5.2, "Header", and U-Boot's
/// documentation of mkimage(1) with the "legacy" image header.
fn boot(head: &[u8]) -> Option<Match> {
    let word = |at| be32(head, at);
    if word(0)? == 0xd00d_feed {
        let text = format!(
            "Device Tree Blob version {}, size={}, boot CPU={}, string block size={}, \
             DT structure block size={}",
            word(20)?,
            word(4)?,
            word(28)?,
            word(32)?,
            word(36)?,
        );
        return Some(Match::new(text, ""));
    }
    if word(0)? != 0x2705_1956 {
        return None;
    }
    let mut out = b"u-boot legacy uImage, ".to_vec();
    out.extend(string(head.get(32..)?, 32));
    let [system, machine, kind, compression]: [u8; 4] = field(head, 28)?;
    let system = match system {
        5 => "Linux",
        1 => "OpenBSD",
        2 => "NetBSD",
        3 => "FreeBSD",
        14 => "VxWorks",
        15 => "LynxOS",
        17 => "U-Boot",
        18 => "RTEMS",
        _ => "",
    };
    let machine = match machine {
        1 => "Alpha",
        2 => "ARM",
        3 => "Intel x86",
        4 => "IA64",
        5 => "MIPS",
        6 => "MIPS 64-bit",
        7 => "PowerPC",
        8 => "IBM S390",
        9 => "SuperH",
        10 => "Sparc",
        11 => "Sparc 64-bit",
        12 => "M68K",
        14 => "MicroBlaze",
        15 => "Nios-II",
        16 => "Blackfin",
        17 => "AVR32",
        20 => "SANDBOX",
        22 => "ARM 64-bit",
        24 => "Intel x86_64",
        26 => "RISC-V",
        _ => "",
    };
    let kind = match kind {
        1 => "Standalone Program",
        2 => "OS Kernel Image",
        3 => "RAMDisk Image",
        4 => "Multi-File Image",
        5 => "Firmware Image",
        6 => "Script File",
        7 => "Filesystem Image (any type)",
        8 => "Binary Flat Device Tree BLOB",
        _ => "",
    };
    let compression = match compression {
        0 => "Not compressed",
        1 => "gzip",
        2 => "bzip2",
        3 => "lzma",
        4 => "lzo",
        5 => "lz4",
        6 => "zstd",
        _ => "",
    };
    let time = date(word(8)?);
    say!(out, ", {system}/{machine}, {kind} ({compression})");
    say!(out, ", {} bytes, {time}", word(12)?);
    say!(out, ", Load Address: 0X{:06X}", word(16)?);
    say!(out, ", Entry Point: 0X{:06X}", word(20)?);
    say!(out, ", Header CRC: 0X{:08X}", word(4)?);
    say!(out, ", Data CRC: 0X{:08X}", word(24)?);
    Some(Match::new(out, ""))
}
