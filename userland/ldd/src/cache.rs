//! /etc/ld.so.cache, which ldconfig(8) makes from the folders of /etc/ld.so.conf and of the
//! files that it includes. The loader never reads those files itself. No manual page has the
//! form, so it was taken from caches that ldconfig made of known folders:
//!
//! - 48 bytes: the magic, the number of entries at 20, and 2 at 28 for little endian.
//! - 24 bytes for each entry: the kind of library, the places of its name and of its path
//!   from the start of the file, 4 bytes of no use here, and 8 bytes that are not 0 for a
//!   library that needs more of the processor than others.
use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::PathBuf};

pub struct Cache(Vec<u8>);
impl Cache {
    pub fn read() -> Self {
        Self::new(std::fs::read("/etc/ld.so.cache").unwrap_or_default())
    }
    fn new(bytes: Vec<u8>) -> Self {
        let known =
            bytes.starts_with(b"glibc-ld.so.cache1.1") && matches!(bytes.get(28), Some(0 | 2));
        Self(if known { bytes } else { Vec::new() })
    }
    fn number(&self, at: usize) -> Option<usize> {
        let bytes = self.0.get(at..at + 4)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?) as usize)
    }
    fn text(&self, at: usize) -> Option<&[u8]> {
        self.0.get(at..)?.split(|&byte| byte == 0).next()
    }
    /// The first path of a library, for each kind that has the name.
    pub fn find(&self, name: &[u8]) -> Vec<PathBuf> {
        let mut kinds = Vec::new();
        let mut found = Vec::new();
        let count = self.number(20).unwrap_or(0);
        for entry in self
            .0
            .get(48..)
            .unwrap_or_default()
            .chunks_exact(24)
            .take(count)
        {
            let part = |at: usize| {
                u32::from_le_bytes([entry[at], entry[at + 1], entry[at + 2], entry[at + 3]])
            };
            let (kind, key, path) = (part(0), part(4) as usize, part(8) as usize);
            if entry[16..] != [0; 8] || kinds.contains(&kind) || self.text(key) != Some(name) {
                continue;
            }
            if let Some(path) = self.text(path) {
                kinds.push(kind);
                found.push(OsStr::from_bytes(path).into());
            }
        }
        found
    }
}

#[test]
fn the_first_library_of_each_kind_counts() {
    let mut strings = Vec::new();
    let mut entries = Vec::new();
    for (kind, name, path, needs) in [
        (0xa03_u32, "libb.so", "/one/libb.so", 1_u64),
        (0xa03, "libb.so", "/two/libb.so", 0),
        (0xa03, "libb.so", "/three/libb.so", 0),
        (0x303, "libb.so", "/four/libb.so", 0),
        (0xa03, "liba.so", "/one/liba.so", 0),
    ] {
        entries.extend(kind.to_le_bytes());
        for text in [name, path] {
            entries.extend((48 + 5 * 24 + strings.len() as u32).to_le_bytes());
            strings.extend(text.bytes().chain([0]));
        }
        entries.extend([0; 4]);
        entries.extend(needs.to_le_bytes());
    }
    let mut bytes = b"glibc-ld.so.cache1.1\x05\0\0\0\0\0\0\0\x02".to_vec();
    bytes.resize(48, 0);
    bytes.extend(entries);
    bytes.extend(strings);
    let cache = Cache::new(bytes.clone());
    assert_eq!(
        cache.find(b"libb.so"),
        [PathBuf::from("/two/libb.so"), "/four/libb.so".into()]
    );
    assert_eq!(cache.find(b"liba.so"), [PathBuf::from("/one/liba.so")]);
    assert!(cache.find(b"libc.so").is_empty());
    for end in 0..bytes.len() {
        Cache::new(bytes[..end].to_vec()).find(b"libb.so");
    }
}
