//! What --debug can turn on and off, and what -vv and more stand for.

/// Say a line if ITEM is on at LEVEL.
macro_rules! tell {
    ($o:expr, $say:expr, $item:ident $level:literal, $($text:tt)+) => {
        if $o.debug.has($crate::debug::$item, $level) {
            $say.line(format_args!($($text)+));
        }
    };
}
pub(crate) use tell;

macro_rules! items {
    ($($name:ident [$($level:literal),+] $text:literal,)+) => {
        /// Those that say nothing are only a name in the table.
        #[allow(dead_code)]
        #[derive(Clone, Copy, Debug)]
        pub enum On { $($name),+ }
        pub use On::*;
        const ITEMS: &[Item] = &[$(Item { name: stringify!($name), levels: [$($level),+], text: $text }),+];
    };
}
struct Item {
    name: &'static str,
    /// The level at -vv, -vvv, -vvvv, and -vvvvv.
    levels: [u8; 4],
    text: &'static str,
}
items! {
    ACL [0, 1, 1, 1] "Taken, and says nothing",
    BACKUP [0, 1, 1, 1] "How a backup is made",
    BIND [1, 1, 1, 1] "Taken, and says nothing",
    CHDIR [0, 0, 0, 1] "The folders that a copy begins in",
    CONNECT [1, 2, 2, 2] "How a daemon is reached (levels 1 and 2)",
    CMD [1, 1, 2, 2] "The command for the other side (levels 1 and 2)",
    DEL [1, 2, 3, 3] "What is looked at to be deleted (levels 1 to 3)",
    DELTASUM [1, 2, 3, 4] "Blocks and their sums (levels 1 to 3)",
    DUP [1, 1, 1, 1] "Names that a list has twice",
    EXIT [0, 1, 2, 2] "How this side ends (levels 1 and 2)",
    FILTER [1, 2, 2, 2] "Rules that decide (1), and folders that can have rules (2)",
    FLIST [1, 2, 3, 4] "The names of the lists (levels 1 to 3)",
    FUZZY [0, 1, 1, 2] "Files that are like a new one (levels 1 and 2)",
    GENR [0, 1, 1, 1] "The part that asks for the files",
    HASH [0, 0, 0, 1] "Taken, and says nothing",
    HLINK [0, 0, 0, 1] "Names of one file",
    ICONV [1, 1, 2, 2] "Character sets (levels 1 and 2)",
    IO [0, 0, 0, 0] "Taken, and says nothing",
    NSTR [0, 0, 0, 0] "What the two sides agreed on",
    OWN [0, 1, 2, 2] "Owners that are set (1), and what stands for what (2)",
    PROTO [0, 0, 1, 1] "The version of the protocol",
    RECV [0, 1, 1, 1] "The part that writes the files",
    SEND [0, 1, 1, 1] "The part that reads the files",
    TIME [0, 1, 2, 2] "Folders that get their times at the end (level 2)",
}
const COUNT: usize = ITEMS.len();

#[derive(Clone, Copy, Debug)]
pub struct Debug {
    given: [Option<u8>; COUNT],
    now: [u8; COUNT],
}
impl Default for Debug {
    fn default() -> Self {
        Self { given: [None; COUNT], now: [0; COUNT] }
    }
}
fn by_itself(item: &Item, verbose: u8) -> u8 {
    let at = usize::from(verbose).checked_sub(2);
    at.map_or(0, |at| item.levels[at.min(3)])
}
impl Debug {
    /// Whether ITEM is at this LEVEL or a higher one.
    pub fn has(&self, item: On, level: u8) -> bool {
        self.now[item as usize] >= level
    }
    /// Take a list of names with levels. An error is the name that is none.
    pub fn read(&mut self, list: &str) -> Result<(), String> {
        for word in list.split(',').filter(|word| !word.is_empty()) {
            let at = word.trim_end_matches(|c: char| c.is_ascii_digit()).len();
            let (name, level) = word.split_at(if at == 0 { word.len() } else { at });
            let level = if level.is_empty() { 1 } else { level.parse().unwrap_or(u8::MAX) };
            match name.to_ascii_uppercase().as_str() {
                "ALL" => self.given = [Some(level); COUNT],
                "NONE" => self.given = [Some(0); COUNT],
                upper => match ITEMS.iter().position(|item| item.name == upper) {
                    Some(i) => self.given[i] = Some(level),
                    None => return Err(name.to_owned()),
                },
            }
        }
        Ok(())
    }
    pub fn settle(&mut self, verbose: u8) {
        for (i, item) in ITEMS.iter().enumerate() {
            self.now[i] = self.given[i].unwrap_or_else(|| by_itself(item, verbose));
        }
    }
    /// Have no more than -v brings when it is given so many times.
    pub fn cap(&mut self, verbose: u8) {
        for (i, item) in ITEMS.iter().enumerate() {
            self.now[i] = self.now[i].min(by_itself(item, verbose));
        }
    }
}

pub fn help() -> String {
    let mut out = String::from("An item may have a level behind it. DEL is the same as DEL1, and DEL0 turns it off.\n\n");
    for item in ITEMS {
        out.push_str(&format!("{:10} {}\n", item.name, item.text));
    }
    out.push_str("\nALL        Each of them, such as ALL2\nNONE       None of them\nHELP       This text\n\n");
    for (at, verbose) in ["-vv", "-vvv", "-vvvv", "-vvvvv"].iter().enumerate() {
        let new = ITEMS.iter().filter(|item| item.levels[at] > at.checked_sub(1).map_or(0, |last| item.levels[last]));
        let level = |n: u8| if n > 1 { n.to_string() } else { String::new() };
        let new: Vec<String> = new.map(|item| format!("{}{}", item.name, level(item.levels[at]))).collect();
        out.push_str(&format!("With {:8} {}\n", format!("{verbose}:"), new.join(",")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_come_from_the_list_or_from_v() {
        let mut debug = Debug::default();
        assert_eq!(debug.read("del2,,flist,OWN0"), Ok(()));
        assert_eq!(debug.read("del9,foo3"), Err("foo".into()));
        assert_eq!(debug.read("5"), Err("5".into()));
        debug.settle(3);
        assert!(debug.has(DEL, 9) && debug.has(FLIST, 1) && !debug.has(FLIST, 2) && !debug.has(OWN, 1) && debug.has(SEND, 1));
        debug.cap(2);
        assert!(debug.has(DEL, 1) && !debug.has(DEL, 2) && !debug.has(SEND, 1));
    }
}
