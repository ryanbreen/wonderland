//! Names of vendors, products, and classes. The first source is udev's
//! hardware database in its text form, hwdb(7), which is where Debian keeps
//! the names. The second is the usb.ids list of other systems.
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::Path,
};

const DATABASES: [&str; 3] = ["usr/lib/udev/hwdb.d", "lib/udev/hwdb.d", "etc/udev/hwdb.d"];
const LISTS: [&str; 3] = [
    "usr/share/misc/usb.ids",
    "usr/share/hwdata/usb.ids",
    "var/lib/usbutils/usb.ids",
];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Key {
    Vendor(u16),
    Product(u16, u16),
    Class(u8),
    Subclass(u8, u8),
    Protocol(u8, u8, u8),
}

#[derive(Default)]
pub struct Names(HashMap<Key, String>);

/// `text` when it holds exactly `digits` hexadecimal digits.
fn code(text: &str, digits: usize) -> Option<u16> {
    (text.len() == digits && text.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u16::from_str_radix(text, 16).ok())
        .flatten()
}

/// The key of a match line such as `usb:v046DpC31C*` or `usb:v*p*d*dc03dsc01*`.
fn pattern(line: &str) -> Option<Key> {
    let line = line.strip_prefix("usb:v")?.strip_suffix('*')?;
    let Some(class) = line.strip_prefix("*p*d*dc") else {
        return match line.split_once('p') {
            None => Some(Key::Vendor(code(line, 4)?)),
            Some((v, p)) => Some(Key::Product(code(v, 4)?, code(p, 4)?)),
        };
    };
    let byte = |s| code(s, 2).map(|n| n as u8);
    let Some((class, sub)) = class.split_once("dsc") else {
        return Some(Key::Class(byte(class)?));
    };
    match sub.split_once("dp") {
        None => Some(Key::Subclass(byte(class)?, byte(sub)?)),
        Some((sub, protocol)) => Some(Key::Protocol(byte(class)?, byte(sub)?, byte(protocol)?)),
    }
}

impl Names {
    /// Read the names below `root`. A system without a list has no names.
    pub fn read(root: &Path) -> Names {
        let mut files = BTreeMap::new();
        for dir in DATABASES {
            for entry in fs::read_dir(root.join(dir)).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|e| e == "hwdb") {
                    files.insert(entry.file_name(), path);
                }
            }
        }
        // hwdb(7) reads the files of all directories in the order of their
        // names, and one below /etc replaces its namesake.
        let mut names = Names::default();
        for path in files.into_values() {
            if let Ok(text) = fs::read(path) {
                names.database(&String::from_utf8_lossy(&text));
            }
        }
        if names.0.is_empty() {
            for list in LISTS {
                if let Ok(text) = fs::read(root.join(list)) {
                    names.list(&String::from_utf8_lossy(&text));
                    break;
                }
            }
        }
        names
    }

    /// Records of hwdb(7): match lines, then properties after one space.
    fn database(&mut self, text: &str) {
        let mut keys = Vec::new();
        let mut open = false;
        for line in text.lines() {
            if line.starts_with('#') {
                continue;
            }
            if let Some((name, value)) = line.strip_prefix(' ').and_then(|l| l.split_once('=')) {
                open = false;
                for key in &keys {
                    let wanted = match key {
                        Key::Vendor(_) => "ID_VENDOR_FROM_DATABASE",
                        Key::Product(..) => "ID_MODEL_FROM_DATABASE",
                        Key::Class(_) => "ID_USB_CLASS_FROM_DATABASE",
                        Key::Subclass(..) => "ID_USB_SUBCLASS_FROM_DATABASE",
                        Key::Protocol(..) => "ID_USB_PROTOCOL_FROM_DATABASE",
                    };
                    if name == wanted {
                        self.0.insert(*key, value.to_owned());
                    }
                }
                continue;
            }
            if !open {
                keys.clear();
                open = true;
            }
            keys.extend(pattern(line));
        }
    }

    /// The usb.ids list. A line below a vendor or a class has a tab for each
    /// level, and later sections use other letters.
    fn list(&mut self, text: &str) {
        // The hardware database leaves these words of the list out.
        let known = |name: &str| !matches!(name.trim(), "Unused" | "?");
        let mut above = None;
        for line in text.lines() {
            let depth = line.bytes().take_while(|b| *b == b'\t').count();
            let Some((number, name)) = line[depth..].split_once("  ") else {
                if depth == 0 && !line.is_empty() && !line.starts_with('#') {
                    above = None;
                }
                continue;
            };
            let byte = |s| code(s, 2).map(|n| n as u8);
            let key = match (depth, above) {
                (0, _) => match number.strip_prefix("C ") {
                    Some(class) => byte(class).map(Key::Class),
                    None => code(number, 4).map(Key::Vendor),
                },
                (1, Some(Key::Vendor(v) | Key::Product(v, _))) => {
                    code(number, 4).map(|p| Key::Product(v, p))
                }
                (1, Some(Key::Class(c) | Key::Subclass(c, _))) => {
                    byte(number).map(|s| Key::Subclass(c, s))
                }
                (2, Some(Key::Subclass(c, s))) => {
                    if let Some(p) = byte(number).filter(|_| known(name)) {
                        self.0
                            .insert(Key::Protocol(c, s, p), name.trim().to_owned());
                    }
                    continue;
                }
                _ => None,
            };
            if depth == 0 || key.is_some() {
                above = key;
            }
            if let Some(key) = key.filter(|_| known(name)) {
                self.0.insert(key, name.trim().to_owned());
            }
        }
    }

    fn get(&self, key: Key) -> Option<&str> {
        self.0.get(&key).map(String::as_str)
    }

    pub fn vendor(&self, id: u16) -> Option<&str> {
        self.get(Key::Vendor(id))
    }

    pub fn product(&self, vendor: u16, id: u16) -> Option<&str> {
        self.get(Key::Product(vendor, id))
    }

    pub fn class(&self, class: u8) -> &str {
        self.get(Key::Class(class)).unwrap_or("[unknown]")
    }

    pub fn subclass(&self, class: u8, sub: u8) -> &str {
        self.get(Key::Subclass(class, sub)).unwrap_or("[unknown]")
    }

    pub fn protocol(&self, class: u8, sub: u8, protocol: u8) -> &str {
        self.get(Key::Protocol(class, sub, protocol)).unwrap_or("")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hardware_database_names_ids_and_classes() {
        let mut names = Names::default();
        names.database(
            "# a comment\n\nusb:v046D*\n ID_VENDOR_FROM_DATABASE=Logitech, Inc.\n\n\
             usb:v046DpC31C*\nusb:v046DpC31D*\n ID_MODEL_FROM_DATABASE=Keyboard=K120\n ID_VENDOR_FROM_DATABASE=no\n\n\
             usb:v*p*d*dc03*\n ID_USB_CLASS_FROM_DATABASE=Human Interface Device\n\n\
             usb:v*p*d*dc03dsc01*\n ID_USB_SUBCLASS_FROM_DATABASE=Boot\n\n\
             usb:v*p*d*dc03dsc01dp02*\n ID_USB_PROTOCOL_FROM_DATABASE=Mouse\n\n\
             pci:v0000*\n ID_VENDOR_FROM_DATABASE=other\n",
        );
        assert_eq!(names.vendor(0x46d), Some("Logitech, Inc."));
        assert_eq!(names.product(0x46d, 0xc31c), Some("Keyboard=K120"));
        assert_eq!(names.product(0x46d, 0xc31d), Some("Keyboard=K120"));
        assert_eq!(names.product(0x46d, 1), None);
        assert_eq!(names.class(3), "Human Interface Device");
        assert_eq!(names.subclass(3, 1), "Boot");
        assert_eq!(names.protocol(3, 1, 2), "Mouse");
        assert_eq!((names.class(4), names.protocol(3, 1, 1)), ("[unknown]", ""));
        assert_eq!(names.0.len(), 6);
    }

    #[test]
    fn the_usb_ids_list_names_ids_and_classes() {
        let mut names = Names::default();
        names.list(
            "# usb.ids\n046d  Logitech, Inc.\n\tc31c  Keyboard K120\n\t\t01  an interface\n\tc31d  Mouse\n\
             1d6b  Linux Foundation\n\t0002  2.0 root hub\n\nC 03  Human Interface Device\n\t01  Boot\n\
             \t\t01  Keyboard\n\t\t02  Mouse\n\t02  Other\n\t03  Unused\n\t\t01  Last\nAT 0101  USB Streaming\nHID 21  HID\nL 0009  English\n\t01  US\n",
        );
        assert_eq!(names.vendor(0x1d6b), Some("Linux Foundation"));
        assert_eq!(names.product(0x46d, 0xc31d), Some("Mouse"));
        assert_eq!(names.product(0x1d6b, 2), Some("2.0 root hub"));
        assert_eq!(names.protocol(3, 1, 2), "Mouse");
        assert_eq!(names.subclass(3, 2), "Other");
        assert_eq!(
            (names.subclass(3, 3), names.protocol(3, 3, 1)),
            ("[unknown]", "Last")
        );
        assert_eq!(names.0.len(), 11);
    }
}
