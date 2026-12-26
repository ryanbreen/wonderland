//! What LIST, NLST, and STAT show of files: the lines of ls(1), with its
//! options, made here, because an anonymous session has no programs.
use super::names::{expand, path, Budget, Place};
use bu_sys::accounts::database::Table;
use bu_time::{Timestamp, Zone};
use std::{
    cmp::Reverse,
    collections::HashMap,
    fs::{self, Metadata},
    io::{self, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt},
    },
    path::Path,
};

/// A file older than half a year shows its year in place of its time.
const HALF_YEAR: i64 = 365 / 2 * 86400;
const WIDTH: usize = 80;
const USAGE: &str = "usage: ls [-1ACFLRSTWacdfiklmnopqrstux] [file ...]";

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Long,
    Lines,
    Down,
    Across,
    Commas,
}
#[derive(Clone, Copy, PartialEq)]
enum Order {
    Name,
    Time,
    Size,
    None,
}

pub(crate) struct Ls<'a> {
    shape: Shape,
    order: Order,
    /// Which of the three times counts: written, changed, or used.
    time: fn(&Metadata) -> (i64, i64),
    dots: bool,
    itself: bool,
    follow: bool,
    recurse: bool,
    reverse: bool,
    numbers: bool,
    classify: bool,
    slash: bool,
    inode: bool,
    blocks: bool,
    flags: bool,
    seconds: bool,
    question: bool,
    zone: &'a Zone,
    place: &'a Place,
    now: i64,
    names: [HashMap<u32, Vec<u8>>; 2],
    /// With -L, the device and inode of each directory above the current one.
    trail: Vec<(u64, u64)>,
}

struct Item {
    name: Vec<u8>,
    meta: Metadata,
    target: Vec<u8>,
}

impl<'a> Ls<'a> {
    /// `long` is what LIST and STAT start from.
    pub fn new(long: bool, zone: &'a Zone, place: &'a Place) -> Self {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        Self {
            shape: if long { Shape::Long } else { Shape::Lines },
            order: Order::Name,
            time: |meta| (meta.mtime(), meta.mtime_nsec()),
            dots: false,
            itself: false,
            follow: false,
            recurse: false,
            reverse: false,
            numbers: false,
            classify: false,
            slash: false,
            inode: false,
            blocks: false,
            flags: false,
            seconds: false,
            question: false,
            zone,
            place,
            now: now.map_or(0, |now| now.as_secs() as i64),
            names: Default::default(),
            trail: Vec::new(),
        }
    }

    /// Take the options of one word. The error is a letter that ls does not know.
    fn options(&mut self, letters: &[u8]) -> Result<(), u8> {
        for letter in letters {
            match letter {
                b'l' => self.shape = Shape::Long,
                b'1' => self.shape = Shape::Lines,
                b'C' => self.shape = Shape::Down,
                b'x' => self.shape = Shape::Across,
                b'm' => self.shape = Shape::Commas,
                b't' => self.order = Order::Time,
                b'S' => self.order = Order::Size,
                b'f' => self.order = Order::None,
                b'c' => self.time = |meta| (meta.ctime(), meta.ctime_nsec()),
                b'u' => self.time = |meta| (meta.atime(), meta.atime_nsec()),
                b'a' => self.dots = true,
                b'd' => self.itself = true,
                b'L' => self.follow = true,
                b'R' => self.recurse = true,
                b'r' => self.reverse = true,
                b'n' => self.numbers = true,
                b'F' => self.classify = true,
                b'p' => self.slash = true,
                b'i' => self.inode = true,
                b's' => self.blocks = true,
                b'o' => self.flags = true,
                b'T' => self.seconds = true,
                b'q' => self.question = true,
                // Files that start with a dot, the group, and blocks of 1024 bytes are
                // always shown, and no file system here has a whiteout.
                b'A' | b'g' | b'k' | b'W' => (),
                other => return Err(*other),
            }
        }
        Ok(())
    }

    fn look(&self, file: &Path, operand: bool) -> io::Result<Metadata> {
        let itself = self.shape == Shape::Long || self.itself || self.classify;
        if self.follow || operand && !itself {
            if let Ok(meta) = fs::metadata(file) {
                return Ok(meta);
            }
        }
        fs::symlink_metadata(file)
    }

    fn item(&self, file: &Path, name: &[u8], operand: bool) -> io::Result<Item> {
        let meta = self.look(file, operand)?;
        let link = self.shape == Shape::Long && meta.is_symlink();
        let target = if link { fs::read_link(file).ok() } else { None };
        Ok(Item {
            name: name.to_vec(),
            meta,
            target: target.map_or_else(Vec::new, |to| to.into_os_string().into_encoded_bytes()),
        })
    }

    fn sort(&self, items: &mut [Item]) {
        let key = |item: &Item| match self.order {
            Order::Time => Reverse((self.time)(&item.meta)),
            Order::Size => Reverse((item.meta.len().min(i64::MAX as u64) as i64, 0)),
            _ => Reverse((0, 0)),
        };
        if self.order != Order::None {
            items.sort_by(|a, b| key(a).cmp(&key(b)).then_with(|| a.name.cmp(&b.name)));
            if self.reverse {
                items.reverse();
            }
        }
    }

    /// List what the words of a command name. `text` is a file of its own when
    /// there is one, whatever is in its name.
    pub fn run(&mut self, text: &[u8], out: &mut dyn Write) -> io::Result<()> {
        let mut text = text;
        while text.starts_with(b"-") && text.len() > 1 && fs::symlink_metadata(path(text)).is_err()
        {
            let end = text.iter().position(|&b| b == b' ').unwrap_or(text.len());
            let word = &text[1..end];
            if word.is_empty() {
                break;
            }
            text = text[end..].trim_ascii_start();
            if word == b"-" {
                break;
            }
            if let Err(letter) = self.options(word) {
                let letter = [letter];
                let letter = letter.escape_ascii();
                return writeln!(out, "/bin/ls: invalid option -- '{letter}'\n{USAGE}");
            }
        }
        let words = if text.is_empty() {
            vec![b".".to_vec()]
        } else if fs::symlink_metadata(path(text)).is_ok() {
            vec![text.to_vec()]
        } else {
            let mut words = Vec::new();
            let mut budget = Budget::default();
            for word in text.split(|&b| b == b' ').filter(|word| !word.is_empty()) {
                words.append(&mut expand(word, self.place, &mut budget)?);
            }
            words
        };
        let (mut files, mut directories) = (Vec::new(), Vec::new());
        for word in &words {
            match self.item(path(word), word, true) {
                Err(e) => complain(word, &e, out)?,
                Ok(item) if item.meta.is_dir() && !self.itself => directories.push(item),
                Ok(item) => files.push(item),
            }
        }
        self.sort(&mut files);
        self.sort(&mut directories);
        self.show(&files, false, out)?;
        let mut above = !files.is_empty();
        for item in directories {
            let own = (item.meta.dev(), item.meta.ino());
            self.directory(&item.name, own, words.len() > 1, &mut above, out)?;
        }
        Ok(())
    }

    fn directory(
        &mut self,
        name: &[u8],
        own: (u64, u64),
        title: bool,
        above: &mut bool,
        out: &mut dyn Write,
    ) -> io::Result<()> {
        if std::mem::replace(above, true) {
            out.write_all(b"\n")?;
        }
        if title {
            out.write_all(&[&self.plain(name), b":\n".as_slice()].concat())?;
        }
        let place = path(name);
        let entries = match fs::read_dir(place) {
            Ok(entries) => entries,
            Err(e) => {
                let base = place.file_name().map_or(name, OsStrExt::as_bytes);
                return complain(base, &e, out);
            }
        };
        let mut items = Vec::new();
        if self.dots {
            for own in [b".".as_slice(), b".."] {
                items.extend(self.item(&place.join(path(own)), own, false));
            }
        }
        for entry in entries {
            // A file can go between the two calls.
            let entry = entry?;
            items.extend(self.item(&entry.path(), entry.file_name().as_bytes(), false));
        }
        self.sort(&mut items);
        self.show(&items, true, out)?;
        if self.recurse {
            let below = items
                .iter()
                .filter(|item| item.meta.is_dir() && item.name != b"." && item.name != b"..")
                .map(|item| {
                    let slash: &[u8] = if name.ends_with(b"/") { b"" } else { b"/" };
                    let own = (item.meta.dev(), item.meta.ino());
                    ([name, slash, &item.name].concat(), own)
                })
                .collect::<Vec<_>>();
            drop(items);
            self.trail.push(own);
            for (name, own) in below {
                // Only through a link can a directory be below itself.
                if self.follow && self.trail.contains(&own) {
                    let base = path(&name)
                        .file_name()
                        .map_or(&name[..], OsStrExt::as_bytes);
                    let base = self.plain(base);
                    out.write_all(&[&base, b": directory causes a cycle\n".as_slice()].concat())?;
                } else {
                    self.directory(&name, own, true, above, out)?;
                }
            }
            self.trail.pop();
        }
        Ok(())
    }

    /// A name as it is shown.
    fn plain(&self, name: &[u8]) -> Vec<u8> {
        let hide = |b: &u8| {
            if self.question && !matches!(b, b' '..=b'~') {
                b'?'
            } else {
                *b
            }
        };
        name.iter().map(hide).collect()
    }

    /// A name with the marks that the options ask for.
    fn marked(&self, item: &Item) -> Vec<u8> {
        let kind = item.meta.file_type();
        let mark: &[u8] = if kind.is_dir() && (self.classify || self.slash) {
            b"/"
        } else if !self.classify {
            b""
        } else if kind.is_symlink() {
            b"@"
        } else if kind.is_fifo() {
            b"|"
        } else if kind.is_socket() {
            b"="
        } else if kind.is_file() && item.meta.mode() & 0o111 != 0 {
            b"*"
        } else {
            b""
        };
        [&self.plain(&item.name), mark].concat()
    }

    fn owner(&mut self, table: Table, id: u32) -> Vec<u8> {
        if self.numbers {
            return id.to_string().into_bytes();
        }
        let place = self.place;
        let known = &mut self.names[usize::from(table == Table::Groups)];
        let named = || {
            place
                .name_of(table, id)
                .unwrap_or_else(|| id.to_string().into())
        };
        known.entry(id).or_insert_with(named).clone()
    }

    /// `inside` stands for the files of a directory, whose blocks are added up.
    fn show(&mut self, items: &[Item], inside: bool, out: &mut dyn Write) -> io::Result<()> {
        if items.is_empty() {
            return Ok(());
        }
        let blocks = items.iter().map(|item| item.meta.blocks()).sum::<u64>();
        let total = format!("total {}\n", blocks.div_ceil(2));
        let widest = |of: &dyn Fn(&Item) -> u64| {
            items
                .iter()
                .map(|item| of(item).to_string().len())
                .max()
                .unwrap_or(0)
        };
        let inode = widest(&|item| item.meta.ino());
        let blocks = widest(&|item| item.meta.blocks().div_ceil(2));
        let before = |item: &Item| {
            let mut text = String::new();
            if self.inode {
                text += &format!("{:>inode$} ", item.meta.ino());
            }
            if self.blocks {
                text += &format!("{:>blocks$} ", item.meta.blocks().div_ceil(2));
            }
            text.into_bytes()
        };
        if self.shape != Shape::Long {
            let cells = items
                .iter()
                .map(|item| [before(item), self.marked(item)].concat())
                .collect::<Vec<_>>();
            // A mark has its place, whether a name has one or not.
            let mark = usize::from(self.classify || self.slash);
            let room = items
                .iter()
                .map(|item| before(item).len() + item.name.len() + mark + 1)
                .max()
                .unwrap_or(1);
            // As many columns as fit. They share the whole line, and the space after
            // the last one may stand outside it.
            let across = ((WIDTH + 1) / room).max(1);
            let down = self.shape == Shape::Down;
            if inside && self.blocks && across > 1 && (down || self.shape == Shape::Across) {
                out.write_all(total.as_bytes())?;
            }
            return out.write_all(&match self.shape {
                Shape::Commas => commas(&cells),
                Shape::Lines => cells
                    .iter()
                    .flat_map(|cell| [cell, b"\n".as_slice()].concat())
                    .collect(),
                _ => columns(&cells, across, down),
            });
        }
        if inside {
            out.write_all(total.as_bytes())?;
        }
        let before = items.iter().map(before).collect::<Vec<_>>();
        let links = widest(&|item| item.meta.nlink());
        let owners = items
            .iter()
            .map(|item| {
                let user = self.owner(Table::Users, item.meta.uid());
                (user, self.owner(Table::Groups, item.meta.gid()))
            })
            .collect::<Vec<_>>();
        let user = owners.iter().map(|(user, _)| user.len()).max().unwrap_or(0);
        let group = owners
            .iter()
            .map(|(_, group)| group.len())
            .max()
            .unwrap_or(0);
        let device = |item: &Item| {
            let kind = item.meta.file_type();
            kind.is_block_device() || kind.is_char_device()
        };
        let mut size = widest(&|item| item.meta.len());
        if items.iter().any(device) {
            size = size.max(8);
        }
        for ((item, before), (owner, member)) in items.iter().zip(before).zip(owners) {
            let meta = &item.meta;
            let mut line = before;
            write!(
                line,
                "{}  {:>links$} ",
                bu_sys::mode_string(meta.mode()),
                meta.nlink()
            )?;
            for (name, width) in [(owner, user), (member, group)] {
                line.extend(&name);
                line.resize(line.len() + width - name.len() + 2, b' ');
            }
            if self.flags {
                line.extend(b"- ");
            }
            let shown = if device(item) {
                let (major, minor) = halves(meta.rdev());
                format!("{major:>3}, {minor:>3}")
            } else {
                meta.len().to_string()
            };
            write!(line, "{shown:>size$} {} ", self.when(meta))?;
            line.extend(self.marked(item));
            if meta.is_symlink() {
                line.extend([b" -> ", &self.plain(&item.target)[..]].concat());
            }
            line.push(b'\n');
            out.write_all(&line)?;
        }
        Ok(())
    }

    fn when(&self, meta: &Metadata) -> String {
        let (time, _) = (self.time)(meta);
        let form = if self.seconds {
            "%b %e %H:%M:%S %Y"
        } else if time + HALF_YEAR > self.now {
            "%b %e %H:%M"
        } else {
            "%b %e  %Y"
        };
        Timestamp::new(time, 0)
            .and_then(|time| self.zone.format(time, form))
            .unwrap_or_else(|_| "?".into())
    }
}

/// The major and minor numbers of a device.
fn halves(device: u64) -> (u64, u64) {
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    return (bu_sys::device::major(device), bu_sys::device::minor(device));
    #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
    (
        (device >> 8) & 0xfff,
        (device & 255) | ((device >> 12) & 0xffffff00),
    )
}

fn complain(name: &[u8], error: &io::Error, out: &mut dyn Write) -> io::Result<()> {
    out.write_all(&[name, b": ", bu_diag::file_error(error).as_bytes(), b"\n"].concat())
}

fn columns(cells: &[Vec<u8>], across: usize, down: bool) -> Vec<u8> {
    let width = (WIDTH + 1) / across;
    let rows = cells.len().div_ceil(across);
    let mut out = Vec::new();
    for row in 0..rows {
        let picked: Vec<_> = if down {
            cells.iter().skip(row).step_by(rows).collect()
        } else {
            cells.iter().skip(row * across).take(across).collect()
        };
        for (at, cell) in picked.iter().enumerate() {
            out.extend(*cell);
            // With -x, only a cell that ends a full line has no space after it.
            if at + 1 < if down { picked.len() } else { across } {
                out.resize(out.len() + width - cell.len(), b' ');
            }
        }
        out.push(b'\n');
    }
    out
}

fn commas(cells: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0;
    for (index, cell) in cells.iter().enumerate() {
        if index > 0 {
            out.push(b',');
            let full = at + cell.len() + 3 > WIDTH;
            out.push(if full { b'\n' } else { b' ' });
            at = if full { 0 } else { at + 2 };
        }
        out.extend(cell);
        at += cell.len();
    }
    if !cells.is_empty() {
        out.push(b'\n');
    }
    out
}

/// The names that NLST gives, without a look at the options of ls. Nothing at
/// all is an error of the client's.
pub(crate) fn names(pattern: &[u8], place: &Place) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let alone = pattern.is_empty();
    let mut budget = Budget::default();
    let given = if alone {
        vec![b".".to_vec()]
    } else {
        expand(pattern, place, &mut budget)?
    };
    // Of a pattern's files, a client can fetch only the plain ones.
    let several = pattern.iter().any(|b| b"~{[*?".contains(b));
    for name in given {
        let file = path(&name);
        let meta = match fs::metadata(file) {
            Err(_) if several => continue,
            result => result?,
        };
        if !meta.is_dir() {
            if meta.is_file() || !several {
                out.extend([&name, b"\n".as_slice()].concat());
            }
            continue;
        }
        let Ok(entries) = fs::read_dir(file) else {
            continue;
        };
        let free = budget.first();
        for entry in entries {
            let entry = entry?;
            if !free {
                budget.look()?;
            }
            if several && !fs::metadata(entry.path()).is_ok_and(|meta| meta.is_file()) {
                continue;
            }
            // Only what is listed counts as a file.
            if !free {
                budget.file()?;
            }
            let entry = entry.file_name();
            if !alone {
                out.extend(&name);
                if !name.ends_with(b"/") {
                    out.push(b'/');
                }
            }
            out.extend([entry.as_bytes(), b"\n"].concat());
        }
    }
    if out.is_empty() {
        return Err(io::Error::other("No files found"));
    }
    Ok(out)
}
