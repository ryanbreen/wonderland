//! Breenix's built-in keymaps in Linux's actions, which -b and -m write. The
//! console contract of Breenix, section 9.3, numbers the actions of the maps.
use bu_keyboard::{map, HOLE, LETTER, META, META_F1, SPECIAL};
use bu_keymap::symbols::{self, Encoding};
use std::collections::BTreeSet;

const SHIFT: u8 = 1;
const CONTROL: u8 = 4;
const ALT: u8 = 8;

/// The text of keymaps(5) for the built-in keymap `name`.
pub fn text(name: &[u8], unicode: bool) -> Option<Vec<u8>> {
    let mut map = map::Map::default();
    map.parse(map::builtin(name)?).ok()?;
    let actions = std::mem::take(&mut map.keys);
    let maps: BTreeSet<u8> = actions.keys().map(|entry| entry.0).collect();
    let keys: BTreeSet<u8> = actions.keys().map(|entry| entry.1).collect();
    let list: Vec<_> = maps.iter().map(u8::to_string).collect();
    let mut out = format!("keymaps {}\n", list.join(","));
    for key in keys {
        out.push_str(&format!("keycode {key} ="));
        for &map in &maps {
            let action = actions.get(&(map, key)).copied().unwrap_or(HOLE);
            out.push_str(&format!(" {}", symbol(action, map, unicode)));
        }
        out.push('\n');
    }
    let mut out = out.into_bytes();
    // The strings and the compose lines are the same in both.
    map.write(&mut out, false, false).ok()?;
    Some(out)
}

/// What Linux calls an action of Breenix's. Linux has none for a function key
/// after Escape, and an 8-bit console has only some of the characters.
fn symbol(action: u16, map: u8, unicode: bool) -> String {
    let low = action as u8;
    match action & 0xff00 {
        LETTER => format!("+U+{low:04x}"),
        META => meta(low),
        SPECIAL => named_key(low, map),
        META_F1 => "VoidSymbol".to_owned(),
        0xd800..=0xdf00 => map::symbol(action),
        _ if Encoding::new(unicode).typing(action.into()).is_none() => "VoidSymbol".to_owned(),
        _ => format!("U+{action:04x}"),
    }
}

fn meta(byte: u8) -> String {
    format!("0x{:04x}", symbols::META | u16::from(byte))
}

/// What Breenix's own action for a key does under the modifiers of a map.
fn named_key(key: u8, map: u8) -> String {
    let held = map & (SHIFT | CONTROL | ALT);
    let byte = match key {
        1 => 0x1b,
        14 => 0x7f,
        15 => b'\t',
        28 => b'\r',
        57 if held & CONTROL != 0 => 0,
        57 => b' ',
        _ => {
            let name = match key {
                55 => "KP_Multiply",
                71 => "KP_7",
                72 => "KP_8",
                73 => "KP_9",
                74 => "KP_Subtract",
                75 => "KP_4",
                76 => "KP_5",
                77 => "KP_6",
                78 => "KP_Add",
                79 => "KP_1",
                80 => "KP_2",
                81 => "KP_3",
                82 => "KP_0",
                83 => "KP_Period",
                96 => "KP_Enter",
                98 => "KP_Divide",
                102 => "Find",
                103 => "Up",
                104 if held == SHIFT => "Scroll_Backward",
                104 => "Prior",
                105 if held & !SHIFT == ALT => "Decr_Console",
                105 => "Left",
                106 if held & !SHIFT == ALT => "Incr_Console",
                106 => "Right",
                107 => "Select",
                108 => "Down",
                109 if held == SHIFT => "Scroll_Forward",
                109 => "Next",
                110 => "Insert",
                111 => "Remove",
                _ => "VoidSymbol",
            };
            return name.to_owned();
        }
    };
    match held & ALT {
        0 if key == 28 => "Return".to_owned(),
        0 => format!("U+{byte:04x}"),
        _ => meta(byte),
    }
}

#[cfg(test)]
mod tests {
    use crate::{converted, Request};
    use std::ffi::OsStr;

    fn binary(flags: &[&'static str], maps: &[&str]) -> Vec<u8> {
        let request = Request {
            device: None,
            maps: maps.iter().map(OsStr::new).collect(),
            flags: [&["bkeymap"], flags].concat(),
            builtin: super::text,
        };
        converted(&request).map_err(String::from_utf8).unwrap()
    }

    /// The action of a key in one of the 16 maps, which follow a word and 256
    /// bytes.
    fn action(binary: &[u8], map: usize, key: usize) -> u16 {
        let at = 7 + 256 + 2 * (128 * map + key);
        u16::from_le_bytes([binary[at], binary[at + 1]])
    }

    #[test]
    fn built_in_names_have_linux_actions() {
        for name in ["us", "uk", "de", "fr", "dvorak"] {
            for flags in [&["unicode"][..], &[]] {
                let map = binary(flags, &[name]);
                assert_eq!(map.len(), 7 + 256 + 16 * 256, "{name}");
                assert_eq!(action(&map, 0, 42), 0x0700, "{name}: Shift");
                assert_eq!(action(&map, 0, 1), 0x001b, "{name}: Escape");
                assert_eq!(action(&map, 8, 14), 0x087f, "{name}: Alt+Backspace");
                assert_eq!(action(&map, 0, 28), 0x0201, "{name}: Return");
                assert_eq!(action(&map, 4, 57), 0, "{name}: Control+Space");
                assert_eq!(action(&map, 0, 71), 0x0307, "{name}: keypad 7");
                assert_eq!(action(&map, 0, 103), 0x0603, "{name}: Up");
                assert_eq!(action(&map, 1, 104), 0x020b, "{name}: Shift+Page Up");
                assert_eq!(action(&map, 8, 105), 0x0210, "{name}: Alt+Left");
                assert_eq!(action(&map, 0, 59), 0x0100, "{name}: F1");
                assert_eq!(action(&map, 8, 60), 0x0501, "{name}: Alt+F2");
                assert_eq!(action(&map, 12, 59), 0x0200, "{name}: Control+Alt+F1");
            }
        }
        let us = binary(&["unicode"], &["us"]);
        assert_eq!(action(&us, 0, 30), 0x0b61);
        assert_eq!(action(&us, 4, 30), 0x0001);
        assert_eq!(action(&us, 8, 2), 0x0831);
        let uk = binary(&["unicode"], &["uk"]);
        assert_eq!(action(&uk, 1, 4), 0xf0a3);
        assert_eq!(action(&uk, 2, 5), 0xd0ac);
        assert_eq!(action(&binary(&[], &["uk"]), 1, 4), 0x00a3);
        assert_eq!(action(&binary(&[], &["de"]), 0, 40), 0x0be4);
        assert_eq!(action(&binary(&[], &["de"]), 0, 13), 0x0401);
    }

    #[test]
    fn built_in_maps_are_found_everywhere() {
        let uk = binary(&[], &["uk"]);
        assert_eq!(binary(&["default"], &["uk"]), uk);
        assert_eq!(binary(&["default"], &[]), binary(&[], &["us"]));
        let file = std::env::temp_dir().join(format!("loadkeys-{}.map", std::process::id()));
        std::fs::write(&file, "include \"uk.map\"\nplain keycode 58 = Control\n").unwrap();
        let mine = binary(&[], &[file.to_str().unwrap()]);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(action(&mine, 0, 58), 0x0702);
        assert_eq!(action(&mine, 1, 4), action(&uk, 1, 4));
    }
}
