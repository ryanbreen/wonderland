//! A keymap for something other than a console: BusyBox's binary form, and
//! the C source of a kernel's built-in map.
use crate::{
    symbols::{HOLE, UNICODE},
    Keymap, KEYS,
};
use std::fmt::Write;

/// The keys of a map in the binary form.
const BINARY_KEYS: u8 = 128;

/// BusyBox's binary keymap: a word, a byte for each of 256 maps that says
/// whether it is there, and 128 little-endian actions for each one that is.
pub fn binary(keymap: &Keymap) -> Vec<u8> {
    let mut out = b"bkeymap".to_vec();
    out.extend((0..=255).map(|map| u8::from(keymap.maps.contains(&map))));
    for &map in &keymap.maps {
        for key in 0..BINARY_KEYS {
            let code = keymap.keys.get(&(map, key)).copied().unwrap_or(HOLE);
            out.extend(code.to_le_bytes());
        }
    }
    out
}

/// The name that the kernel's source gives a map.
fn map_name(map: u8) -> String {
    const NAMES: [&str; 8] = ["shift", "altgr", "ctrl", "alt", "shl", "shr", "ctl", "ctr"];
    let names: Vec<_> = (0..8)
        .filter(|bit| map >> bit & 1 != 0)
        .map(|bit| NAMES[bit])
        .collect();
    match names[..] {
        [] => "plain_map".to_owned(),
        _ => format!("{}_map", names.join("_")),
    }
}

fn escaped(byte: u8) -> String {
    match byte {
        b'\'' | b'\\' => format!("'\\{}'", byte as char),
        b'!'..=b'~' => format!("'{}'", byte as char),
        _ => format!("'\\{byte:03o}'"),
    }
}

/// `items` with `per_line` on a line, each before a comma and a tab.
fn rows(out: &mut String, items: &[String], per_line: usize) {
    for line in items.chunks(per_line) {
        let _ = writeln!(out, "\t{},", line.join(",\t"));
    }
}

/// C source for a kernel built with this keymap, in the declarations that
/// linux/keyboard.h and linux/kd.h have.
pub fn c_source(keymap: &Keymap, unicode: bool) -> String {
    let mut out =
        String::from("/* Written by loadkeys --mktable from the text of a keymap. */\n\n");
    out.push_str("#include <linux/keyboard.h>\n#include <linux/kd.h>\n\n");
    for &map in &keymap.maps {
        let storage = if map == 0 { "" } else { "static " };
        let _ = writeln!(
            out,
            "{storage}unsigned short {}[NR_KEYS] = {{",
            map_name(map)
        );
        let codes: Vec<_> = (0..KEYS)
            .map(|key| {
                let code = keymap.keys.get(&(map, key as u8)).copied();
                format!("0x{:04x}", code.unwrap_or(HOLE) ^ UNICODE)
            })
            .collect();
        rows(&mut out, &codes, 8);
        out.push_str("};\n\n");
    }
    out.push_str("unsigned short *key_maps[MAX_NR_KEYMAPS] = {\n");
    let last = keymap.maps.last().map_or(1, |last| usize::from(*last) + 1);
    let maps: Vec<_> = (0..last)
        .map(|map| match keymap.maps.contains(&(map as u8)) {
            true => map_name(map as u8),
            false => "0".to_owned(),
        })
        .collect();
    rows(&mut out, &maps, 4);
    out.push_str("\t0\n");
    let _ = writeln!(
        out,
        "}};\n\nunsigned int keymap_count = {};\n",
        keymap.maps.len()
    );
    strings(&mut out, keymap);
    let record = if unicode { "kbdiacruc" } else { "kbdiacr" };
    let _ = writeln!(out, "struct {record} accent_table[MAX_DIACR] = {{");
    let compose = keymap.compose.as_deref().unwrap_or(&[]);
    let one = |character: u32| match u8::try_from(character) {
        Ok(byte) => escaped(byte),
        Err(_) => format!("0x{character:04x}"),
    };
    let items: Vec<_> = compose
        .iter()
        .map(|[accent, base, result]| {
            let result = match unicode {
                true => format!("0x{result:04x}"),
                false => one(*result),
            };
            format!("{{{}, {}, {result}}}", one(*accent), one(*base))
        })
        .collect();
    rows(&mut out, &items, 2);
    let _ = writeln!(
        out,
        "}};\n\nunsigned int accent_table_size = {};",
        compose.len()
    );
    out
}

/// The function strings: one buffer with each of them, and where each starts.
fn strings(out: &mut String, keymap: &Keymap) {
    out.push_str("char func_buf[] = {\n");
    // A table ends with a 0 of its own.
    let last = keymap.strings.keys().last();
    let size = last.map_or(0, |last| usize::from(*last) + 1);
    let mut starts = vec!["0".to_owned(); size + 1];
    let mut at = 0;
    for (&function, text) in &keymap.strings {
        starts[usize::from(function)] = format!("func_buf + {at}");
        let bytes = text.iter().map(|b| escaped(*b) + ", ");
        let _ = writeln!(out, "\t{}0,", bytes.collect::<String>());
        at += text.len() + 1;
    }
    if at == 0 {
        out.push_str("\t0\n");
    }
    out.push_str("};\n\nchar *funcbufptr = func_buf;\n");
    out.push_str("int funcbufsize = sizeof(func_buf);\nint funcbufleft = 0;\n\n");
    out.push_str("char *func_table[MAX_NR_FUNC] = {\n");
    rows(out, &starts, 1);
    out.push_str("};\n\n");
}
