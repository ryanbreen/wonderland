//! What --info can turn on and off, and what -v stands for.

pub const BACKUP: usize = 0;
pub const DEL: usize = 2;
pub const FLIST: usize = 3;
pub const NAME: usize = 6;
pub const NONREG: usize = 7;
pub const PROGRESS: usize = 8;
pub const REMOVE: usize = 9;
pub const SKIP: usize = 10;
pub const STATS: usize = 11;
pub const SYMSAFE: usize = 12;

struct Item {
    name: &'static str,
    /// The level at -v and at -vv.
    levels: [u8; 2],
    /// Whether a server is told: one that receives, and one that sends.
    told: [bool; 2],
}
const fn item(name: &'static str, levels: [u8; 2], told: [bool; 2]) -> Item {
    Item { name, levels, told }
}
const ITEMS: [Item; 13] = [
    item("BACKUP", [0, 1], [true, false]),
    item("COPY", [1, 1], [true, false]),
    item("DEL", [1, 1], [true, false]),
    item("FLIST", [1, 1], [false, false]),
    item("MISC", [1, 2], [true, true]),
    item("MOUNT", [0, 1], [true, true]),
    item("NAME", [1, 2], [true, true]),
    item("NONREG", [1, 1], [true, false]),
    item("PROGRESS", [0, 0], [false, false]),
    item("REMOVE", [0, 1], [false, true]),
    item("SKIP", [0, 1], [true, false]),
    item("STATS", [1, 1], [true, true]),
    item("SYMSAFE", [1, 1], [true, true]),
];

#[derive(Clone, Copy, Debug, Default)]
pub struct Info {
    given: [Option<u8>; 13],
    now: [u8; 13],
}
impl std::ops::Index<usize> for Info {
    type Output = u8;
    fn index(&self, item: usize) -> &u8 {
        &self.now[item]
    }
}
impl Info {
    /// Take a list of names with levels. An error is the name that is none.
    pub fn read(&mut self, list: &str) -> Result<(), String> {
        for word in list.split(',').filter(|word| !word.is_empty()) {
            let at = word.find(|c: char| c.is_ascii_digit()).unwrap_or(word.len());
            let (name, level) = word.split_at(at);
            let level = if level.is_empty() { 1 } else { level.parse().map_err(|_| word.to_owned())? };
            match name.to_ascii_uppercase().as_str() {
                "ALL" => self.given = [Some(level); 13],
                "NONE" => self.given = [Some(0); 13],
                name => match ITEMS.iter().position(|item| item.name == name) {
                    Some(i) => self.given[i] = Some(level),
                    None => return Err(word.to_owned()),
                },
            }
        }
        Ok(())
    }
    /// The same with the level that NAMES has for names.
    pub fn with_names(mut self, names: Self) -> Self {
        self.now[NAME] = names.now[NAME];
        self
    }
    pub fn settle(&mut self, verbose: u8, quiet: bool) {
        for (i, item) in ITEMS.iter().enumerate() {
            let by_itself = match verbose {
                0 => u8::from(i == NONREG),
                1 => item.levels[0],
                _ => item.levels[1],
            };
            self.now[i] = if quiet { 0 } else { self.given[i].unwrap_or(by_itself) };
        }
    }
    pub fn at_least(&mut self, item: usize, level: u8) {
        if self.given[item].is_none() {
            self.now[item] = self.now[item].max(level);
        }
    }
    /// Have no more than -v brings when it is given so many times.
    pub fn cap(&mut self, verbose: u8) {
        for (i, item) in ITEMS.iter().enumerate() {
            let most = match verbose {
                0 => u8::from(i == NONREG),
                1 => item.levels[0],
                _ => item.levels[1],
            };
            // What --stats asks for is not for the log.
            self.now[i] = self.now[i].min(if i == STATS { 3 } else { most });
        }
    }
    /// What a server gets to hear of the levels that were given.
    pub fn told(&self, sends: bool) -> Option<String> {
        if let [Some(level), rest @ ..] = &self.given {
            if rest.iter().all(|other| other == &Some(*level)) {
                return Some(if *level == 0 { "NONE".into() } else { format!("ALL{}", digit(*level)) });
            }
        }
        let known = std::iter::zip(&ITEMS, &self.given).filter(|(item, _)| item.told[usize::from(sends)]);
        let words: Vec<String> =
            known.filter_map(|(item, level)| level.map(|n| format!("{}{}", item.name, digit(n)))).collect();
        (!words.is_empty()).then(|| words.join(","))
    }
}
fn digit(level: u8) -> String {
    if level == 1 { String::new() } else { level.to_string() }
}

pub const HELP: &str = "\
An item may have a level behind it. NAME is the same as NAME1, and NAME0 turns it off.

BACKUP     Old files that were kept as a backup
COPY       Files that the receiver copied from another folder of its own
DEL        What was deleted
FLIST      The lists of files (levels 1 and 2)
MISC       Other things (levels 1 and 2)
MOUNT      Mounted file systems that were found or left out
NAME       Names of what changed (1), and also of what did not (2)
NONREG     Files that are no regular ones and were left out (on by default)
PROGRESS   The progress of each file (1), or of all of them (2)
REMOVE     Files that were removed at the sender
SKIP       Files that an option left out (levels 1 and 2)
STATS      Numbers at the end (levels 1 to 3)
SYMSAFE    Symbolic links that are not safe

ALL        Each of them, such as ALL2
NONE       None of them
HELP       This text

Without -v: NONREG
With -v:    COPY,DEL,FLIST,MISC,NAME,STATS,SYMSAFE
With -vv:   BACKUP,MISC2,MOUNT,NAME2,REMOVE,SKIP
";
pub const DEBUG_HELP: &str = "\
This rsync has no messages for debugging. It takes --debug=NONE, and refuses other items.
";
