//! Linux's keyboard maps: the text of keymaps(5), read by loadkeys(1) and
//! written by dumpkeys(1), and the requests of ioctl_console(2) that a console
//! takes for them. Breenix has maps of its own, in bu-keyboard.
#![forbid(unsafe_code)]
pub mod convert;
pub mod files;
pub mod parse;
pub mod symbols;
pub mod text;

use std::collections::{BTreeMap, BTreeSet};
use symbols::{expanded, meta, ALT, HOLE};

/// The weight of each modifier, which add up to the number of a map.
pub const MODIFIERS: [(&str, u16); 9] = [
    ("shift", 1),
    ("altgr", 2),
    ("control", 4),
    ("alt", 8),
    ("shiftl", 16),
    ("shiftr", 32),
    ("ctrll", 64),
    ("ctrlr", 128),
    ("capsshift", 256),
];

/// What the first entry of a map holds when the console has no such map, and
/// what takes a map away when it is written there: K_NOSUCHMAP, as the system
/// calls of kbd's loadkeys show it.
pub const NO_MAP: u16 = 0x027f;

/// The entries of a map.
pub const KEYS: usize = 256;

/// A keymap as its text gives it.
#[derive(Default)]
pub struct Keymap {
    /// The maps that the text defines.
    pub maps: BTreeSet<u8>,
    /// Whether a `keymaps` line lists them, so that no others stay.
    pub listed: bool,
    /// The action of each (map, key) that the text sets.
    pub keys: BTreeMap<(u8, u8), u16>,
    /// The keys that a line gives one symbol, and what they do alone. The maps
    /// without an action of their own follow from it, and a letter alone stays
    /// one that Caps Lock acts on, even if a later line has more symbols. That
    /// is what kbd 2.7.1 makes of the two lines.
    single: BTreeMap<u8, u16>,
    pub strings: BTreeMap<u8, Vec<u8>>,
    /// The compose table: accent, base, and result. None if the text has no
    /// compose lines, so that the console keeps its own.
    pub compose: Option<Vec<[u32; 3]>>,
}

impl Keymap {
    /// Set one entry. After `alt_is_meta`, the same key under Alt is its Meta
    /// form if nothing else is set there. A Meta form that an earlier line gave
    /// stays, as it does with kbd 2.7.1.
    fn set(&mut self, map: u8, key: u8, code: u16, alt_is_meta: bool) {
        self.keys.insert((map, key), code);
        let alt = map | ALT;
        if alt_is_meta && alt != map && self.maps.contains(&alt) {
            if let Some(code) = meta(code) {
                self.keys.entry((alt, key)).or_insert(code);
            }
        }
    }

    /// `keycode N = SYMBOL`: what the key does alone, in place of every line
    /// before this one.
    fn set_single(&mut self, key: u8, code: u16, alt_is_meta: bool) {
        for map in 0..=255 {
            self.keys.remove(&(map, key));
        }
        self.single.insert(key, code);
        if self.maps.contains(&0) {
            self.set(0, key, code, alt_is_meta);
        }
    }

    /// `keycode N = SYMBOL SYMBOL ...`: a column for each map in turn. Where a
    /// `keymaps` line lists the maps, the ones without a column get no action,
    /// but after `alt_is_meta` they keep the one that they have.
    fn set_columns(&mut self, key: u8, codes: &[(u8, u16)], alt_is_meta: bool) {
        for &(map, code) in codes {
            self.set(map, key, code, alt_is_meta);
        }
        if !self.listed {
            return;
        }
        for &map in &self.maps {
            if codes.iter().any(|c| c.0 == map) {
                continue;
            }
            let entry = self.keys.entry((map, key));
            let code = entry.or_insert(HOLE);
            if !alt_is_meta {
                *code = HOLE;
            }
        }
    }

    /// Fill in what follows from the lines with one symbol, once the maps are
    /// known.
    fn complete(&mut self, alt_is_meta: bool) {
        for (key, alone) in std::mem::take(&mut self.single) {
            // A later line may have changed it.
            let alone = self.keys.get(&(0, key)).copied().unwrap_or(alone);
            for map in self.maps.clone() {
                if map == 0 {
                    self.keys.insert((map, key), expanded(alone, map));
                } else if !self.keys.contains_key(&(map, key)) {
                    self.set(map, key, expanded(alone, map), alt_is_meta);
                }
            }
        }
    }
}
