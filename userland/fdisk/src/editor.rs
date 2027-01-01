//! The editor: a menu of one-letter commands over a table in memory. The
//! prompts, their defaults, and the reports follow the reference, which was
//! driven through a pipe and on a terminal; the manual page lists what is left
//! out.
use bu_part::{types, units, Partition, Scheme, Table};
use bu_sys::{
    handlers::caught,
    signal::{sigaction, Sigaction, SIGINT},
    storage::Partition as Change,
    terminal::{cc, iflag, lflag, TCSANOW},
};
use sfdisk::{
    change, paint,
    wipe::{Found, Manner},
    View,
};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Error, IsTerminal, Read, Result, Write},
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, fs::{FileExt, FileTypeExt}},
    },
};

struct Console(Option<bu_sys::Termios>);
impl Console {
    fn enter() -> Result<Self> {
        let input = io::stdin();
        if !input.is_terminal() {
            return Ok(Self(None));
        }
        let orig = bu_sys::terminal_attributes(input.as_fd())?;
        let mut t = orig;
        t.c_lflag &= !(lflag::ICANON | lflag::ECHO);
        t.c_iflag &= !iflag::ICRNL;
        t.c_cc[cc::VMIN] = 1;
        t.c_cc[cc::VTIME] = 0;
        // The Breenix termios record uses the same discard slot as stty.
        #[cfg(target_os = "breenix")]
        const VDISCARD: usize = 13;
        #[cfg(not(target_os = "breenix"))]
        use cc::VDISCARD;
        for i in [VDISCARD, cc::VLNEXT] {
            t.c_cc[i] = 0
        }
        // Ctrl-C ends a question, as Ctrl-D does, and not the program: the
        // terminal must get its modes back. So a reader of the output that has
        // gone is an error, and not the end by a signal.
        sigaction(SIGINT, Some(&Sigaction::counted()), None)?;
        bu_sys::ignore_sigpipe()?;
        bu_sys::set_terminal_attributes(input.as_fd(), TCSANOW, &t)?;
        Ok(Self(Some(orig)))
    }
    fn line(&self, out: &mut impl Write) -> Result<String> {
        out.flush()?;
        let mut line = Vec::new();
        let mut input = io::stdin().lock();
        let (mut b, before) = ([0], caught(SIGINT));
        // The iterator over bytes would go on after a signal.
        while match input.read(&mut b) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => caught(SIGINT) == before,
            read => read? != 0,
        } {
            let [b] = b;
            if matches!(b, b'\n' | b'\r') {
                if self.0.is_some() {
                    writeln!(out)?
                }
                return Ok(String::from_utf8_lossy(&line).trim().to_owned());
            }
            if matches!(b, 8 | 127) {
                if line.pop().is_some() && self.0.is_some() {
                    write!(out, "\x08 \x08")?
                }
            } else if b == 4 {
                break;
            } else {
                if line.len() >= 4096 {
                    return Err(Error::other("input line exceeds 4096 bytes"));
                }
                line.push(b);
                if self.0.is_some() {
                    out.write_all(&[b])?
                }
            }
            out.flush()?;
        }
        Err(Error::from(io::ErrorKind::UnexpectedEof))
    }
}
impl Drop for Console {
    fn drop(&mut self) {
        if let Some(t) = &self.0 {
            let _ = bu_sys::set_terminal_attributes(io::stdin().as_fd(), TCSANOW, t);
        }
    }
}

/// Why a command stopped.
enum Stop {
    /// The user was told why, or the input ended.
    Told,
    Failed(Error),
}
impl From<Error> for Stop {
    fn from(e: Error) -> Self {
        match e.kind() {
            io::ErrorKind::UnexpectedEof => Stop::Told,
            _ => Stop::Failed(e),
        }
    }
}
type Step<T> = std::result::Result<T, Stop>;

pub struct Editor<'a, W: Write> {
    tty: Console,
    out: &'a mut W,
    /// The prompts and warnings since the last report. After more than one of
    /// them, a report starts with an empty line.
    asked: usize,
    path: Vec<u8>,
    file: &'a mut File,
    table: Table,
    /// Whether the table has changes that are not on the disk.
    changed: bool,
    bytes: usize,
    view: View<'a>,
    /// The disk had no table.
    blank: bool,
    /// There is no table yet, not even a new one in memory.
    bare: bool,
    /// What else the disk and its new partitions hold.
    found: Found,
    /// The disk was in use when it was opened. The kernel does not read its table again.
    busy: bool,
    /// The DOS table around the BSD label that is edited.
    outer: Option<Outer>,
}
struct Outer {
    table: Table,
    changed: bool,
    path: Vec<u8>,
    found: Found,
}

const MAIN: &str = "
Help:
@
  Generic
   d   delete a partition
   F   list free unpartitioned space
   l   list known partition types
   n   add a new partition
   p   print the partition table
   t   change a partition type
   v   verify the partition table
   i   print information about a partition
   e   resize a partition

  Misc
   m   print this menu
   x   extra functionality (experts only)

  Script
   I   load disk layout from sfdisk script file
   O   dump disk layout to sfdisk script file

  Save & Exit
   w   write table to disk and exit
   q   quit without saving changes

  Create a new label
   g   create a new empty GPT partition table
   G   create a new empty SGI (IRIX) partition table
   o   create a new empty MBR (DOS) partition table
   s   create a new empty Sun partition table

";
const NESTED: &str = "
Help:

  BSD
   e   edit drive data
   s   show complete disklabel
   x   link BSD partition to non-BSD partition

  Generic
   d   delete a partition
   F   list free unpartitioned space
   l   list known partition types
   n   add a new partition
   p   print the partition table
   t   change a partition type
   i   print information about a partition

  Misc
   m   print this menu

  Script
   O   dump disk layout to sfdisk script file

  Save & Exit
   w   write table to disk
   q   quit without saving changes
   r   return from BSD to DOS (MBR)


You're editing nested 'bsd' partition table, primary partition table is 'dos'.
";
const EXPERT: &str = "
Help (expert commands):
@
  Generic
   p   print the partition table
   v   verify the partition table
   d   print the raw data of the first sector from the device
   D   print the raw data of the disklabel from the device
   f   fix partitions order
   m   print this menu

  Save & Exit
   q   quit without saving changes
   r   return to main menu

";
const EXPERT_DOS: &str = "
  DOS (MBR)
   b   move beginning of data in a partition
   i   change the disk identifier
   F   fix partitions C/H/S values
";
const EXPERT_GPT: &str = "
  GPT
   i   change disk GUID
   l   change table length
   n   change partition name
   u   change partition UUID

   A   toggle the legacy BIOS bootable flag
   B   toggle the no block IO protocol flag
   R   toggle the required partition flag
   S   toggle the GUID specific bits
";
const GEOMETRY: &str = "
  Geometry (for the current label)
   c   change number of cylinders
   h   change number of heads
   s   change number of sectors/track
";
const EXPERT_SUN: &str = "
  Sun
   a   change number of alternate cylinders
   e   change number of extra sectors per cylinder
   i   change interleave factor
   o   change rotation speed (rpm)
   y   change number of physical cylinders
";
/// What an expert can change in a Sun label: the letter, the question, and the least and the
/// most.
const SUN: [(char, &str, [usize; 2]); 5] = [
    ('a', "Number of alternate cylinders", [0, 65535]),
    ('e', "Extra sectors per cylinder", [0, 63]),
    ('i', "Interleave factor", [1, 32]),
    ('o', "Rotation speed (rpm)", [1, 65535]),
    ('y', "Number of physical cylinders", [0, 65535]),
];
const RANGE: &str = "Value out of range.";

/// The name of a partition, which is a letter in a BSD label.
fn call(scheme: Scheme, n: usize) -> String {
    match scheme {
        Scheme::Bsd => char::from(b'a' + n as u8 - 1).into(),
        _ => n.to_string(),
    }
}
/// Numbers as the prompts show them: "1,2", and "1-4" from three in a row on.
fn numbers(scheme: Scheme, list: &[usize]) -> String {
    let mut text = Vec::new();
    for run in list.chunk_by(|a, b| a + 1 == *b) {
        match run {
            [first, _, .., last] => text.push(format!("{}-{}", call(scheme, *first), call(scheme, *last))),
            _ => text.extend(run.iter().map(|n| call(scheme, *n))),
        }
    }
    text.join(",")
}

/// The last sector that an answer asks for, or `None` for one that makes no
/// sense. A size with a unit ends at the closest multiple of the alignment.
fn last_sector(t: &Table, answer: &str, start: usize, end: usize) -> Option<usize> {
    let (sign, rest) = match answer.strip_prefix('+') {
        Some(rest) => ('+', rest),
        None => match answer.strip_prefix('-') {
            Some(rest) => ('-', rest),
            None => return sfdisk::decimal(answer)?.parse().ok(),
        },
    };
    let rest = &sfdisk::decimal(rest)?;
    if let Ok(n) = rest.parse::<usize>() {
        return match sign {
            '+' => start.checked_add(n),
            _ => end.checked_sub(n),
        };
    }
    let n = usize::try_from(units::parse(rest)?.div_ceil(t.sector as u64)).ok()?;
    if is_foreign(t) {
        return match sign {
            '+' => start.checked_add(n)?.checked_sub(1),
            _ => end.checked_sub(n),
        };
    }
    // The first sector after the partition.
    let grain = t.grain();
    if sign == '-' {
        let exact = end.checked_sub(n)?;
        let most = start + sfdisk::whole(t, start, end) - 1;
        let near = match (exact + grain / 2) / grain * grain {
            near if near > most => most / grain * grain,
            near => near,
        };
        return if near > start { near } else { exact + 1 }.checked_sub(1);
    }
    let exact = start.checked_add(n)?;
    let near = (exact + grain / 2) / grain * grain;
    let next = match t.is_gpt() {
        false => start + sfdisk::rounded(t, start, n),
        true if near > start => near,
        true => exact,
    };
    // Rounding must not turn the size of the free area into one too large.
    let next = if exact <= end + 1 {
        next.min(end + 1)
    } else {
        next
    };
    next.checked_sub(1)
}

/// Whether a table is neither DOS nor GPT.
fn is_foreign(t: &Table) -> bool {
    !t.is_dos() && !t.is_gpt()
}

/// The text of `l`: numbers for GPT, codes in four columns for others.
fn list_types(scheme: Scheme, out: &mut impl Write) -> Result<()> {
    let gpt = scheme == Scheme::Gpt;
    let table = types::table(scheme);
    let aliases: &[(&str, &str)] = if gpt {
        for (i, (code, name)) in table.iter().enumerate() {
            writeln!(out, "{:>3} {name:<30} {code}", i + 1)?
        }
        &[
            ("linux", "0FC63DAF-8483-4772-8E79-3D69D8477DE4"),
            ("swap", "0657FD6D-A4AB-43C4-84E5-0933C84B4F4F"),
            ("home", "933AC7E1-2EB4-4F13-B844-0E14E2AEF915"),
            ("uefi", "C12A7328-F81F-11D2-BA4B-00A0C93EC93B"),
            ("raid", "A19D880F-05FC-4D3B-A006-743F0F84911E"),
            ("lvm", "E6D6D379-F507-44C2-A23C-238F2A3DF928"),
            ("xbootldr", "BC13C2FF-59E6-4262-A352-B275FD6F7172"),
        ]
    } else {
        writeln!(out)?;
        let (rows, longer) = (table.len().div_ceil(4), table.len() % 4);
        for row in 0..rows {
            // The first columns are one longer if the rows do not come out even.
            let columns = if row + 1 == rows && longer > 0 {
                longer
            } else {
                4
            };
            let short = table.len() / 4;
            let cells: Vec<_> = (0..columns)
                .map(|c| &table[c * short + c.min(longer) + row])
                .map(|(code, name)| {
                    let name: String = name.chars().take(15).collect();
                    format!("{code:0>2} {name:<15}")
                })
                .collect();
            writeln!(out, "{}", cells.join("  "))?
        }
        if scheme != Scheme::Dos {
            return Ok(());
        }
        &[
            ("linux", "83"),
            ("swap", "82"),
            ("extended", "05"),
            ("uefi", "EF"),
            ("raid", "FD"),
            ("lvm", "8E"),
            ("linuxex", "85"),
        ]
    };
    writeln!(out, "\nAliases:")?;
    for (alias, code) in aliases {
        writeln!(out, "   {alias:<14} - {code}")?
    }
    Ok(())
}

/// The same through a pager, if a person reads it: the list for GPT is longer than a screen.
fn show_types(scheme: Scheme, out: &mut impl Write) -> Result<()> {
    if !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
        return list_types(scheme, out);
    }
    out.flush()?;
    bu_page::show(true, |mut out| list_types(scheme, &mut out))
}

/// The code of the type that an answer names: a number of the list, a code, or
/// an alias.
fn type_code(scheme: Scheme, answer: &str) -> Option<String> {
    if scheme == Scheme::Gpt {
        match answer.to_ascii_lowercase().as_str() {
            "home" => return Some("933AC7E1-2EB4-4F13-B844-0E14E2AEF915".into()),
            "xbootldr" => return Some("BC13C2FF-59E6-4262-A352-B275FD6F7172".into()),
            _ => {}
        }
        if let Ok(n) = answer.parse::<usize>() {
            let row = n.checked_sub(1).and_then(|n| types::table(scheme).get(n));
            return row.map(|(code, _)| code.to_string());
        }
    }
    let answer = answer.to_ascii_lowercase();
    sfdisk::kind(scheme, &answer).ok().filter(|code| code != "0" || scheme != Scheme::Dos)
}

impl<'a, W: Write> Editor<'a, W> {
    pub fn new(
        out: &'a mut W,
        path: &'a [u8],
        file: &'a mut File,
        table: Option<Table>,
        view: View<'a>,
        manner: Manner,
    ) -> Result<Self> {
        let bytes = bu_probe::size(file)? as usize;
        let blank = table.is_none();
        let tty = Console::enter()?;
        let terminal = tty.0.is_some();
        let bare = blank && manner.no_new_table;
        let found = Found::new(file, table.as_ref(), Manner { terminal, ..manner })?;
        Ok(Self {
            tty,
            table: match table {
                Some(t) => t,
                None => {
                    let sector = sfdisk::sector(file, view.sector)?;
                    Table::new(bytes / sector, Scheme::Dos, sector)?
                }
            },
            changed: blank && !bare,
            asked: 0,
            out,
            path: path.to_owned(),
            file,
            bytes,
            view,
            blank,
            bare,
            found,
            busy: false,
            outer: None,
        })
    }

    fn ask(&mut self, text: &str) -> Result<String> {
        write!(self.out, "{text}")?;
        self.asked += 1 + usize::from(text.starts_with('\n'));
        self.tty.line(self.out)
    }
    /// Start a report: an empty line sets it apart from the questions.
    fn lead(&mut self) -> Result<()> {
        if self.asked > 1 {
            writeln!(self.out)?
        }
        self.asked = 0;
        Ok(())
    }
    fn say(&mut self, text: &str) -> Result<()> {
        self.lead()?;
        writeln!(self.out, "{text}")
    }
    fn warn(&mut self, text: &str) -> Result<()> {
        self.out.flush()?;
        self.asked += 1;
        paint::warn(text)
    }
    fn refuse<T>(&mut self, text: &str) -> Step<T> {
        self.warn(text)?;
        Err(Stop::Told)
    }

    /// Ask for a number until the answer is one of those allowed.
    fn number(
        &mut self,
        text: &str,
        default: usize,
        allowed: impl Fn(usize) -> bool,
    ) -> Result<usize> {
        loop {
            let answer = self.ask(text)?;
            if answer.is_empty() {
                return Ok(default);
            }
            match answer.parse() {
                Ok(n) if allowed(n) => return Ok(n),
                _ => self.warn(RANGE)?,
            }
        }
    }
    fn choose(&mut self, ids: &[usize], default: usize) -> Result<usize> {
        let scheme = self.table.scheme;
        let text = format!("Partition number ({}, default {}): ", numbers(scheme, ids), call(scheme, default));
        if scheme != Scheme::Bsd {
            return self.number(&text, default, |n| ids.contains(&n));
        }
        loop {
            let answer = self.ask(&text)?;
            match ids.iter().find(|&&n| answer.eq_ignore_ascii_case(&call(scheme, n))) {
                _ if answer.is_empty() => return Ok(default),
                Some(&n) => return Ok(n),
                None => self.warn(RANGE)?,
            }
        }
    }
    /// Ask for a number between two others, with the present one as the default.
    fn ranged(&mut self, what: &str, [least, most]: [usize; 2], now: usize) -> Result<usize> {
        self.number(&format!("{what} ({least}-{most}, default {now}): "), now, |n| (least..=most).contains(&n))
    }
    /// One of the partitions that are there, as an index into the slots.
    fn select(&mut self) -> Step<usize> {
        let ids: Vec<_> = self.table.parts().map(|(i, _)| i).collect();
        match ids[..] {
            [] => self.refuse("No partition is defined yet!"),
            [only] => {
                self.say(&format!("Selected partition {only}"))?;
                Ok(only - 1)
            }
            [.., last] => Ok(self.choose(&ids, last)? - 1),
        }
    }
    fn part(&mut self, i: usize) -> Step<&mut Partition> {
        let slot = self.table.slots.get_mut(i).and_then(Option::as_mut);
        slot.ok_or(Stop::Told)
    }
    /// Try a change, and take it back if the table would not hold together.
    fn change(&mut self, i: usize, new: Partition) -> Step<()> {
        let old = self.table.slots[i].replace(new);
        if let Err(e) = self.table.validate() {
            self.table.slots[i] = old;
            return self.refuse(&format!(
                "Partition {} cannot be so: {}.",
                i + 1,
                bu_diag::file_error(&e)
            ));
        }
        self.changed = true;
        Ok(())
    }

    fn create(&mut self) -> Step<()> {
        let free: Vec<_> = (1..=self.table.slots.len())
            .filter(|i| self.table.slots[i - 1].is_none())
            .collect();
        let extended = usize::from(self.table.extended().is_some());
        let gpt = self.table.is_gpt();
        let foreign = is_foreign(&self.table);
        let Some(&next) = free.first() else {
            match (gpt || foreign, extended) {
                (true, _) => self.say("All partition entries are in use.")?,
                (_, 0) => self.say(
                    "To create more partitions, first replace a primary with an extended partition.",
                )?,
                _ => {
                    self.say("All primary partitions are in use.")?;
                    return self.create_logical();
                }
            }
            return Ok(());
        };
        let mut kind = "";
        if self.table.is_dos() {
            if sfdisk::gaps(&self.table).is_empty() {
                self.say("All space for primary partitions is in use.")?;
                if extended > 0 {
                    return self.create_logical();
                }
                return Ok(());
            }
            let primary = 4 - free.len() - extended;
            let mut menu = format!(
                "   p   primary ({primary} primary, {extended} extended, {} free)\n",
                free.len()
            );
            menu += match extended {
                0 => "   e   extended (container for logical partitions)\n",
                _ => "   l   logical (numbered from 5)\n",
            };
            let default = if free.len() == 1 && extended == 0 {
                "e"
            } else {
                "p"
            };
            menu += &format!("Select (default {default}): ");
            writeln!(self.out, "Partition type")?;
            self.asked = 1;
            loop {
                let answer = self.ask(&menu)?;
                let answer = match answer.as_str() {
                    "" => {
                        self.say(&format!("Using default response {default}."))?;
                        default
                    }
                    other => other,
                };
                match answer {
                    "p" => {}
                    "e" if extended == 0 => kind = "5",
                    "l" if extended > 0 => {
                        self.lead()?;
                        return self.create_logical();
                    }
                    _ => {
                        self.warn(RANGE)?;
                        continue;
                    }
                }
                break;
            }
        }
        let number = if let [only] = free[..] {
            self.say(&format!("Selected partition {only}"))?;
            only
        } else {
            self.choose(&free, next)?
        };
        if foreign {
            return self.place_foreign(number - 1);
        }
        let kind = match kind {
            "" => sfdisk::kind(self.table.scheme, "")?,
            kind => kind.into(),
        };
        self.place(number - 1, kind)
    }

    /// Add a logical partition, which gets the next number.
    fn create_logical(&mut self) -> Step<()> {
        if let Err(e) = self.table.room_for_another() {
            return self.refuse(&e.to_string());
        }
        let i = self.table.slots.len();
        writeln!(self.out, "Adding logical partition {}", i + 1)?;
        self.asked = 0;
        self.place(i, sfdisk::kind(Scheme::Dos, "")?)
    }

    /// The same as `place` in a table that is neither DOS nor GPT.
    fn place_foreign(&mut self, i: usize) -> Step<()> {
        let scheme = self.table.scheme;
        if scheme == Scheme::Sgi && !matches!(i, 8 | 10) {
            self.add_sgi_info()?;
        }
        let whole = |t: &Table, kind: &str| {
            let new = partition(0, 1, kind.into())?;
            Ok::<_, Error>(t.usual_place(i, &new).filter(|(at, _)| t.stands_for_all(i, &new) || sfdisk::is_free(t, *at, false)))
        };
        let kind = self.table.usual_kind(i);
        if let Some((start, size)) = whole(&self.table, kind)? {
            return self.make(i, partition(start, size, kind.into())?);
        }
        let areas = self.table.areas();
        let end = self.table.stop();
        // The third partition of a Sun disk is the whole disk by custom.
        let all = whole(&self.table, "5")?.filter(|_| scheme == Scheme::Sun && i == 2);
        let usual = match (all, areas.first()) {
            (None, None) => return self.refuse(sfdisk::full(&self.table)),
            (Some((at, _)), _) | (None, Some(&(at, _))) => at,
        };
        let text = format!("First sector ({usual}-{}, default {usual}): ", end - 1);
        if all.is_some() {
            self.say("The third partition is the whole disk by custom, of the type 'Whole disk'.")?;
        }
        let start = loop {
            let answer = self.ask(&text)?;
            let n = match answer.is_empty() {
                true => Ok(usual),
                false => answer.parse::<usize>(),
            };
            match (n, all) {
                (Ok(n), Some((at, size))) if n == at => {
                    self.make(i, partition(at, size, "5".into())?)?;
                    return self.warn_of_label(i, !answer.is_empty());
                }
                (Ok(n), _) if (self.table.first..end).contains(&n) && !sfdisk::is_taken(&self.table, n) => {
                    match sfdisk::misplaced(&self.table, i, &partition(n, 1, kind.into())?) {
                        Some(why) => self.warn(&why)?,
                        None => break n,
                    }
                }
                _ => self.warn(RANGE)?,
            }
        };
        let end = self.table.limit(start, false) - 1;
        let last = self.last(start, end, end)?;
        self.make(i, partition(start, last - start + 1, kind.into())?)?;
        self.warn_of_label(i, true)
    }

    /// Tell that the partition in slot I starts where the label is, if the user has put it there.
    fn warn_of_label(&mut self, i: usize, is_typed: bool) -> Step<()> {
        if let Some(text) = self.table.warning(i + 1).filter(|_| is_typed) {
            self.warn(&text)?;
        }
        Ok(())
    }

    /// Ask where the new partition in slot I goes, and make it.
    fn place(&mut self, i: usize, kind: String) -> Step<()> {
        let logical = self.table.is_logical(i);
        let Some(usual) = sfdisk::place(&self.table, 1, logical) else {
            return self.refuse(sfdisk::full(&self.table));
        };
        let (low, high) = match self.table.extended() {
            Some((_, outer)) if logical => (usual, outer.last().min(self.table.last)),
            _ => {
                // The first free sector, aligned or not.
                let mut first = self.table.first.max(self.table.grain());
                let main = self.table.parts().filter(|(i, _)| self.table.is_gpt() || *i <= 4);
                let mut used: Vec<_> = main.map(|(_, p)| (p.start, p.last())).collect();
                used.sort_unstable();
                for (start, last) in used {
                    if (start..=last).contains(&first) {
                        first = last + 1
                    }
                }
                (first.min(usual), self.table.last)
            }
        };
        let text = format!("First sector ({low}-{high}, default {usual}): ");
        let start = loop {
            let answer = self.ask(&text)?;
            match answer.parse() {
                _ if answer.is_empty() => break usual,
                Ok(n) if n >= low && sfdisk::is_free(&self.table, n, logical) => break n,
                _ => self.warn(RANGE)?,
            }
        };
        let end = self.table.limit(start, logical) - 1;
        let default = start + sfdisk::whole(&self.table, start, end) - 1;
        let last = self.last(start, end, default)?;
        self.make(i, partition(start, last - start + 1, kind)?)
    }

    /// Ask where a partition from START ends, at END at the latest.
    fn last(&mut self, start: usize, end: usize, default: usize) -> Step<usize> {
        let text = format!(
            "Last sector, +/-sectors or +/-size{{K,M,G,T,P}} ({start}-{end}, default {default}): "
        );
        loop {
            let answer = self.ask(&text)?;
            if answer.is_empty() {
                return Ok(default);
            }
            match last_sector(&self.table, &answer, start, end) {
                Some(n) if (start..=end).contains(&n) => return Ok(n),
                // A size that is none is asked for again without a word.
                None if answer.strip_prefix(['+', '-']).is_some_and(|size| {
                    sfdisk::decimal(size).is_none_or(|size| units::parse(&size).is_none())
                }) => {}
                _ => self.warn(RANGE)?,
            }
        }
    }

    /// Put a new partition into slot I, and ask what to do about what it holds.
    fn make(&mut self, i: usize, new: Partition) -> Step<()> {
        let logical = self.table.is_logical(i);
        let text = change::added(&self.table, i + 1, &new);
        let changed = self.changed;
        if logical {
            self.table.add_logical(new)?;
            self.changed = true;
        } else {
            self.change(i, new)?;
        }
        self.say(&text)?;
        let (tty, asked) = (&self.tty, &mut self.asked);
        let answer = self.found.partition(self.out, &self.table, i + 1, |out, text| loop {
            write!(out, "{text}")?;
            *asked += 1;
            match tty.line(out)?.to_ascii_lowercase().as_str() {
                "y" | "yes" => return Ok(true),
                "n" | "no" => return Ok(false),
                _ => {}
            }
        });
        match answer {
            Ok(stays) => self.asked += usize::from(stays),
            // Ctrl-C or Ctrl-D: the command changes nothing.
            Err(e) => {
                self.table.remove(i);
                self.changed = changed;
                if e.kind() == io::ErrorKind::UnexpectedEof {
                    writeln!(self.out)?;
                    self.say(&format!("Partition {} was not created.", i + 1))?;
                }
                return Err(e.into());
            }
        }
        Ok(())
    }

    fn retype(&mut self) -> Step<()> {
        let i = self.select()?;
        let scheme = self.table.scheme;
        let text = match scheme {
            Scheme::Gpt => "Partition type or alias (type L to list all): ",
            Scheme::Dos => "Hex code or alias (type L to list all): ",
            _ => "Hex code (type L to list all codes): ",
        };
        let answer = loop {
            let answer = match self.ask(text) {
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => None,
                answer => Some(answer?),
            };
            match answer.as_deref() {
                Some("") => {}
                Some("L" | "l") => show_types(scheme, self.out)?,
                _ => break answer,
            }
        };
        let mut new = self.part(i)?.clone();
        let was = sfdisk::description(scheme, &new.kind);
        let Some(code) = answer.as_ref().and_then(|a| type_code(scheme, a)) else {
            // The reference takes a word it does not know for type 0 of a DOS
            // table, which loses the partition.
            if scheme == Scheme::Dos && answer.is_some() {
                self.warn("Type 0 means free space to many systems. Use d to delete a partition.")?;
            }
            self.say(&format!("Type of partition {} is unchanged: {was}.", i + 1))?;
            return Ok(());
        };
        if let Err(e) = self.table.retype(i, &code) {
            self.warn(&e.to_string())?;
            self.say(&format!("Type of partition {} is unchanged: {was}.", i + 1))?;
            return Ok(());
        }
        let now = sfdisk::description(scheme, &code);
        new.kind = code;
        let at_start = new.start == 0;
        let warning = match (scheme, new.kind.as_str()) {
            (Scheme::Sun, "82") => "Linux swap from the first sector on can overwrite this label. Let it start on a later cylinder.",
            (Scheme::Sgi, kind) if !matches!(kind, "0" | "6") => "IRIX looks for its volume header, type 0, in the partition that starts at sector 0.",
            _ => "",
        };
        self.change(i, new)?;
        self.say(&format!("Changed type of partition '{was}' to '{now}'."))?;
        if at_start && !warning.is_empty() {
            self.warn(warning)?;
        }
        Ok(())
    }

    fn resize(&mut self) -> Step<()> {
        let i = self.select()?;
        let mut new = self.part(i)?.clone();
        let limit = self.table.limit(new.start, self.table.is_logical(i));
        let most = limit - new.start;
        let answer = match self.ask(&format!(
            "\nNew <size>{{K,M,G,T,P}} in bytes or <size>S in sectors (default {}): ",
            sfdisk::human(most * self.table.sector, false)
        )) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                let text = format!("Could not resize partition {}: Operation canceled", i + 1);
                return self.refuse(&text);
            }
            answer => answer?,
        };
        let text = answer.strip_prefix('+').unwrap_or(&answer);
        let sector = self.table.sector as u64;
        let size = |text: &String| match text.strip_suffix(['S', 's']) {
            Some(sectors) => sectors.parse().ok(),
            None => units::parse(text).map(|n| n.div_ceil(sector) as usize),
        };
        let size = match text {
            "" => Some(most),
            text => sfdisk::decimal(text).as_ref().and_then(size),
        };
        let Some(size) = size.filter(|n| (1..=most).contains(n)) else {
            self.warn("Invalid size")?;
            return self.refuse(&format!("Could not resize partition {}.", i + 1));
        };
        new.size = size;
        self.change(i, new)?;
        self.say(&format!("Partition {} has been resized.", i + 1))?;
        Ok(())
    }

    fn details(&mut self) -> Step<()> {
        let i = self.select()?;
        self.lead()?;
        let Some(p) = &self.table.slots[i] else {
            return Ok(());
        };
        let columns: &[&str] = if is_foreign(&self.table) {
            sfdisk::all_columns(&self.table)
        } else if self.table.is_gpt() {
            &[
                "Device",
                "Start",
                "End",
                "Sectors",
                "Size",
                "Type",
                "Type-UUID",
                "UUID",
                "Name",
                "Attrs",
            ]
        } else {
            &[
                "Device",
                "Boot",
                "Start",
                "End",
                "Sectors",
                "Cylinders",
                "Size",
                "Id",
                "Type",
                "Start-C/H/S",
                "End-C/H/S",
                "Attrs",
            ]
        };
        for column in columns {
            let cell = sfdisk::cell(&self.table, &self.path, i + 1, p, column, View::default());
            if !cell.is_empty() {
                write!(self.out, "{column:>15}: ")?;
                self.out.write_all(&cell)?;
                writeln!(self.out)?
            }
        }
        Ok(())
    }

    /// The sectors of the disk, and the bytes of each.
    fn size(&self) -> [usize; 2] {
        [self.bytes / self.table.sector, self.table.sector]
    }

    /// A new, empty table.
    fn label(&mut self, scheme: Scheme) -> Step<()> {
        let [sectors, sector] = self.size();
        self.table = Table::new(sectors, scheme, sector)?;
        (self.changed, self.bare) = (true, false);
        // Two kinds have partitions from the start.
        let new = match scheme {
            Scheme::Sun => usual_sun(&mut self.table)?,
            Scheme::Sgi => self.table.add_sgi_info(),
            _ => Vec::new(),
        };
        let text = self.report(&new) + &change::created(&self.table);
        self.say(text.trim_end())?;
        self.asked = self.found.label(self.out, &mut self.table)?;
        Ok(())
    }

    fn save_script(&mut self) -> Step<()> {
        let name = self.ask("\nEnter script file name: ")?;
        let mut text = Vec::new();
        sfdisk::dump(&mut text, &self.table, &self.path, false)?;
        if let Err(e) = std::fs::write(&name, text) {
            return self.refuse(&format!("Cannot open {name}: {}", bu_diag::file_error(&e)));
        }
        self.say("Script successfully saved.")?;
        if self.outer.is_some() {
            self.say("It makes this label on a disk of its own, and not in a partition.")?;
        }
        Ok(())
    }
    fn load_script(&mut self) -> Step<()> {
        let name = self.ask("\nEnter script file name: ")?;
        let file = match File::open(&name) {
            Ok(file) => file,
            Err(e) => {
                return self.refuse(&format!("Cannot open {name}: {}", bu_diag::file_error(&e)))
            }
        };
        let done = change::script(
            self.size(),
            None,
            change::Plan::Replace(None),
            &self.path,
            &mut io::BufReader::new(file),
            change::Talk {
                out: &mut io::sink(),
                quiet: true,
                terminal: false,
                found: &mut Found::default(),
            },
        );
        match done.map(|done| done.and_then(|d| d.table)) {
            Ok(Some(table)) => self.table = table,
            Ok(None) => {
                let text = format!("Failed to apply script {name}: it makes no partition table");
                return self.refuse(&text);
            }
            Err(e) => {
                return self.refuse(&format!(
                    "Failed to apply script {name}: {}",
                    bu_diag::file_error(&e)
                ))
            }
        }
        (self.changed, self.bare) = (true, false);
        let mut text = change::created(&self.table);
        for (i, p) in self.table.parts() {
            text += &change::added(&self.table, i, p);
            text.push('\n')
        }
        self.say(&(text + "Script successfully applied."))?;
        self.found.replace(&mut self.table)?;
        Ok(())
    }

    fn toggle(&mut self, letter: &str) -> Step<()> {
        let i = self.select()?;
        if self.table.scheme == Scheme::Sun {
            let (bit, name) = match letter {
                "a" => (bu_part::foreign::READ_ONLY, "read-only flag"),
                _ => (bu_part::foreign::UNMOUNTABLE, "mountable flag"),
            };
            let p = self.part(i)?;
            p.attributes ^= bit;
            // The label says which one is not to be mounted.
            let on = (p.attributes & bit != 0) == (letter == "a");
            self.changed = true;
            self.say(&switched(name, i, on))?;
            return Ok(());
        }
        let (bit, name) = match letter {
            "R" => (0, sfdisk::FLAGS[0].to_string()),
            "B" => (1, sfdisk::FLAGS[1].to_string()),
            "A" => (2, sfdisk::FLAGS[2].to_string()),
            _ => {
                let text = "Enter GUID specific bit (48-63, default 48): ";
                let bit = self.number(text, 48, |n| (48..64).contains(&n))?;
                (bit, format!("GUID specific bit {bit}"))
            }
        };
        let p = self.part(i)?;
        p.attributes ^= 1 << bit;
        let on = p.attributes >> bit & 1 == 1;
        self.changed = true;
        let flag = if bit < 48 { " flag" } else { "" };
        self.say(&switched(&format!("{name}{flag}"), i, on))?;
        Ok(())
    }

    /// The new partitions with these numbers, in words.
    fn report(&self, new: &[usize]) -> String {
        let part = |i: &usize| Some(change::added(&self.table, *i, self.table.slots[i - 1].as_ref()?) + "\n");
        new.iter().filter_map(part).collect()
    }

    /// Give an SGI disk the partitions that IRIX looks for, if it has none for the whole disk.
    fn add_sgi_info(&mut self) -> Step<()> {
        let before = self.table.slots.clone();
        if before.iter().flatten().any(|p| p.kind == bu_part::foreign::VOLUME) {
            return Ok(());
        }
        let new = self.table.add_sgi_info();
        if let Err(e) = self.table.validate() {
            self.table.slots = before;
            return self.refuse(&bu_diag::file_error(&e));
        }
        self.changed |= !new.is_empty();
        let text = self.report(&new);
        self.say("Attempting to generate entire disk entry automatically.")?;
        write!(self.out, "{text}")?;
        Ok(())
    }
    /// The commands of an SGI table: which partition the system is on, and which one it swaps
    /// on, and the file that the machine starts.
    fn sgi(&mut self, letter: &str) -> Step<()> {
        if letter == "b" {
            writeln!(self.out)?;
            let text = format!("The current boot file is: {}", sfdisk::plain(&self.table.boot_file()));
            writeln!(self.out, "{text}")?;
            let name = self.ask("Enter full path of the new boot file: ")?;
            if !name.starts_with('/') {
                return self.refuse("The boot file needs a full path, such as \"/unix\".");
            }
            self.table.set_boot_file(&name)?;
            self.changed = true;
            self.say(&format!("Bootfile has been changed to \"{}\".", sfdisk::plain(&name)))?;
            return Ok(());
        }
        let i = self.select()?;
        let (flag, text) = match letter {
            "a" => ("boot", "starts from"),
            _ => ("swap", "swaps on"),
        };
        self.table.set_flags(i, flag)?;
        self.changed = true;
        self.say(&format!("IRIX {text} partition {} now.", i + 1))?;
        Ok(())
    }

    /// Edit the BSD label in a partition of the DOS table.
    fn enter_bsd(&mut self) -> Step<()> {
        let is_bsd = |p: &Partition| matches!(p.kind.as_str(), "9f" | "a5" | "a6" | "a9" | "b7");
        let ids: Vec<_> = self.table.parts().filter(|(_, p)| is_bsd(p)).map(|(i, _)| i).collect();
        let i = match ids[..] {
            [] => {
                let text = format!("There is no *BSD partition on {}.", String::from_utf8_lossy(&self.path));
                return self.refuse(&text);
            }
            [only] => only,
            [first, ..] => self.choose(&ids, first)?,
        };
        let p = self.part(i - 1)?;
        let slice = [p.start, p.last()];
        let node = sfdisk::node(&self.path, i);
        let [sectors, sector] = self.size();
        let mut changed = false;
        let table = match Table::load_nested(self.file, sector, slice)? {
            Some(table) => table,
            None => {
                self.say(&format!("The device {} does not contain BSD disklabel.", String::from_utf8_lossy(&node)))?;
                loop {
                    match self.ask("\nDo you want to create a BSD disklabel? [Y]es/[N]o: ")?.to_ascii_lowercase().as_str() {
                        "y" | "yes" => break,
                        "n" | "no" => return Ok(()),
                        _ => {}
                    }
                }
                changed = true;
                Table::new_nested(sectors, sector, slice)?
            }
        };
        self.outer = Some(Outer {
            table: std::mem::replace(&mut self.table, table),
            changed: std::mem::replace(&mut self.changed, changed),
            path: std::mem::replace(&mut self.path, node),
            found: std::mem::take(&mut self.found),
        });
        self.say("Entering nested BSD disklabel.")?;
        for note in self.table.notes.clone() {
            self.warn(&note)?
        }
        Ok(())
    }
    /// Go back to the DOS table.
    fn leave_bsd(&mut self) -> Result<()> {
        let Some(outer) = self.outer.take() else { return Ok(()) };
        if self.changed {
            self.warn("The changes of the BSD label were not written, and are gone.")?
        }
        self.table = outer.table;
        self.changed = outer.changed;
        self.path = outer.path;
        self.found = outer.found;
        self.say("Leaving nested disklabel.")
    }
    /// The commands that only a BSD label has.
    fn bsd(&mut self, letter: &str) -> Step<()> {
        match letter {
            "s" => {
                self.lead()?;
                sfdisk::drive(self.out, &self.table)?;
                let view = View { details: true, ..self.view };
                sfdisk::parts(self.out, &self.path, &self.table, view)?;
            }
            "e" => {
                self.table.changeable()?;
                let mut drive = self.table.drive();
                let most = drive.sizes[4].max(1);
                drive.sizes[4] = self.ranged("sectors/cylinder", [1, most], most)?;
                for (i, what) in ["rpm", "interleave", "trackskew", "cylinderskew"].into_iter().enumerate() {
                    drive.turns[i] = self.ranged(what, [usize::from(i < 2), 65535], drive.turns[i])?;
                }
                for (i, what) in ["headswitch", "track-to-track seek"].into_iter().enumerate() {
                    drive.times[i] = self.ranged(what, [0, u32::MAX as usize], drive.times[i])?;
                }
                self.table.set_drive(&drive);
                self.changed = true;
            }
            _ => {
                self.table.movable()?;
                let Some(outer) = &self.outer else { return Ok(()) };
                let parts: Vec<_> = outer.table.parts().filter(|(_, p)| !outer.table.is_outer(p)).map(|(i, p)| (i, p.clone())).collect();
                let ids: Vec<_> = parts.iter().map(|(i, _)| *i).collect();
                let i = match ids[..] {
                    [] => return self.refuse("No partition is defined yet!"),
                    [only] => {
                        self.say(&format!("Selected partition {only}"))?;
                        only
                    }
                    [.., last] => {
                        let text = format!("Partition number ({}, default {last}): ", numbers(Scheme::Dos, &ids));
                        self.number(&text, last, |n| ids.contains(&n))?
                    }
                };
                let Some((_, p)) = parts.into_iter().find(|(n, _)| *n == i) else { return Ok(()) };
                let free: Vec<_> = (1..=self.table.slots.len()).filter(|n| self.table.slots[n - 1].is_none()).collect();
                let Some(&next) = free.first() else {
                    return self.refuse("All partition entries are in use.");
                };
                let slot = self.choose(&free, next)?;
                // FAT and Linux swap have types of their own, and "unknown" is for the rest.
                let kind = match p.kind.as_str() {
                    "1" | "4" | "6" | "b" | "c" | "e" => "8",
                    "82" => "1",
                    _ => "a",
                };
                let Some(start) = p.start.checked_sub(self.table.own.base) else {
                    return self.refuse("This label counts from the start of its partition, and has no number for one that starts before it.");
                };
                self.change(slot - 1, partition(start, p.size, kind.into())?)?;
                self.say(&format!("BSD partition '{}' linked to DOS partition {i}.", call(Scheme::Bsd, slot)))?;
            }
        }
        Ok(())
    }

    fn expert(&mut self, letter: &str) -> Step<()> {
        let gpt = self.table.is_gpt();
        let scheme = self.table.scheme;
        if matches!(letter, "f" | "i") {
            self.table.changeable()?
        }
        let sun = SUN.iter().find(|(l, ..)| scheme == Scheme::Sun && letter.starts_with(*l));
        if let Some(&(letter, what, range)) = sun {
            self.table.changeable()?;
            let (range, now) = match letter {
                'e' => ([0, self.table.own.shape[2]], self.table.sun(letter)),
                _ => (range, self.table.sun(letter)),
            };
            let n = self.ranged(what, range, now)?;
            self.table.set_sun(letter, n);
            self.changed = true;
            return Ok(());
        }
        if matches!((scheme, letter), (Scheme::Sun | Scheme::Sgi, "c" | "h" | "s")) {
            self.table.changeable()?;
            let [cylinders, heads, track] = self.table.own.shape;
            let most = (self.table.sectors / (heads * track)).clamp(1, 65535);
            let (which, what, range, now) = match letter {
                "c" => (0, "Number of cylinders", [1, most], cylinders),
                "h" => (1, "Number of heads", [1, 1024], heads),
                _ => (2, "Number of sectors", [1, 1024], track),
            };
            let n = self.ranged(what, range, now)?;
            if n != now {
                self.table.set_shape(which, n)?;
                self.changed = true;
            }
            return Ok(());
        }
        match letter {
            "m" => {
                let both = [EXPERT_SUN, GEOMETRY].concat();
                let own = match scheme {
                    _ if self.bare => "",
                    Scheme::Gpt => EXPERT_GPT,
                    Scheme::Dos => EXPERT_DOS,
                    Scheme::Sun => &both,
                    Scheme::Sgi => GEOMETRY,
                    _ => "",
                };
                write!(
                    self.out,
                    "{}",
                    EXPERT.replace("@\n", own_text(own).as_str())
                )?;
                self.asked = 0;
            }
            "p" => self.print(true)?,
            "d" => {
                self.asked = 0;
                self.show_raw("First sector", 0, self.table.sector)?
            }
            "D" => {
                self.asked = 0;
                for (what, at, size) in self.areas() {
                    self.show_raw(&what, at, size)?
                }
            }
            "b" if scheme == Scheme::Dos => self.move_start()?,
            "F" if scheme == Scheme::Dos => {
                self.table.changeable()?;
                if self.table.correct_positions() {
                    self.changed = true;
                    self.say("C/H/S values fixed.")?
                } else {
                    self.say("Nothing to do. C/H/S values are correct already.")?
                }
            }
            "l" if gpt => {
                self.table.changeable()?;
                let old = self.table.slots.len();
                let new = self.ranged("New maximum entries", [1, u32::MAX as usize], old)?;
                if new != old {
                    if let Err(e) = self.table.resize(new) {
                        return self.refuse(&bu_diag::file_error(&e));
                    }
                    self.changed = true;
                    self.say(&format!("Partition table length changed from {old} to {new}."))?
                }
            }
            "f" => {
                if is_foreign(&self.table) {
                    self.say("The numbers of the partitions of such a table have a meaning, and stay.")?;
                } else if !self.table.reorder() {
                    self.say("Nothing to do. Ordering is correct already.")?;
                } else {
                    self.changed = true;
                    self.say("Partitions order fixed.")?
                }
            }
            "i" if !is_foreign(&self.table) => {
                let answer = self.ask(if gpt {
                    "\nEnter new disk UUID (in 8-4-4-4-12 format): "
                } else {
                    "\nEnter the new disk identifier: "
                })?;
                let old = self.table.id.clone();
                if self.table.set_id(&answer).is_err() {
                    return self.refuse(if gpt {
                        "Failed to parse your UUID."
                    } else {
                        "Incorrect value."
                    });
                }
                self.changed = true;
                let text = format!("Disk identifier changed from {old} to {}.", self.table.id);
                self.say(&text)?
            }
            "n" if gpt => {
                let i = self.select()?;
                let name = self.ask("\nNew name: ")?;
                let mut new = self.part(i)?.clone();
                let old = std::mem::replace(&mut new.name, name.clone());
                self.change(i, new)?;
                let (old, name) = (sfdisk::plain(&old), sfdisk::plain(&name));
                self.say(&format!("Partition name changed from '{old}' to '{name}'."))?
            }
            "u" if gpt => {
                let i = self.select()?;
                let answer = self.ask("\nNew UUID (in 8-4-4-4-12 format): ")?;
                let Some(uuid) = bu_uuid::Uuid::parse(answer.as_bytes()) else {
                    return self.refuse("Failed to parse your UUID.");
                };
                let mut new = self.part(i)?.clone();
                let text = |id: bu_uuid::Uuid| id.to_string().to_ascii_uppercase();
                let said = format!(
                    "Partition UUID changed from {} to {}.",
                    text(new.uuid),
                    text(uuid)
                );
                new.uuid = uuid;
                self.change(i, new)?;
                self.say(&said)?
            }
            "A" | "B" | "R" | "S" if gpt => self.toggle(letter)?,
            _ => return self.both(letter),
        }
        Ok(())
    }

    /// Let a partition of a DOS table start elsewhere, and end where it did.
    fn move_start(&mut self) -> Step<()> {
        self.table.movable()?;
        let ids: Vec<_> = self.table.parts().filter(|(_, p)| !self.table.is_outer(p)).map(|(i, _)| i).collect();
        let i = match ids[..] {
            [] => return self.refuse("No partition is defined yet!"),
            [only] => {
                self.say(&format!("Selected partition {only}"))?;
                only - 1
            }
            [.., last] => self.choose(&ids, last)? - 1,
        };
        let mut new = self.part(i)?.clone();
        let low = match self.table.is_logical(i) {
            true => self.table.records[i - 4] + 1,
            false => {
                let main = self.table.parts().filter(|(n, p)| *n <= 4 && p.last() < new.start);
                main.map(|(_, p)| p.last() + 1).max().unwrap_or(self.table.low())
            }
        };
        let (last, now) = (new.last(), new.start);
        new.start = self.ranged("New beginning of data", [low.min(now), last], now)?;
        new.size = last - new.start + 1;
        self.change(i, new)
    }

    /// The parts of the disk with the table: what each is, and its first byte and its size.
    fn areas(&self) -> Vec<(String, usize, usize)> {
        let (t, sector) = (&self.table, self.table.sector);
        let mut all = Vec::new();
        let mut add = |what: &str, at: usize, sectors: usize| all.push((what.to_owned(), at * sector, sectors * sector));
        if is_foreign(t) {
            // The reference has none for these.
        } else if t.is_gpt() {
            let end = t.sectors - 1;
            add("PMBR", 0, 1);
            add("GPT Header", 1, 1);
            add("GPT Entries", 2, t.width());
            add("GPT Backup Entries", end - t.width(), t.width());
            add("GPT Backup Header", end, 1);
        } else {
            add("MBR", 0, 1);
            t.chain.iter().for_each(|&at| add("EBR", at, 1));
        }
        all
    }

    /// Show bytes of the disk, 16 on a line. Lines like the one before them are one `*`.
    fn show_raw(&mut self, what: &str, at: usize, size: usize) -> Result<()> {
        writeln!(self.out, "\n{what}: offset = {at}, size = {size} bytes.")?;
        let mut data = vec![0; size];
        self.file.read_exact_at(&mut data, at as u64)?;
        let mut before: Option<&[u8]> = None;
        let mut starred = false;
        for (i, line) in data.chunks(16).enumerate() {
            if before == Some(line) {
                if !std::mem::replace(&mut starred, true) {
                    writeln!(self.out, "*")?
                }
                continue;
            }
            (before, starred) = (Some(line), false);
            let cells = line.chunks(8).map(|half| {
                let bytes: Vec<_> = half.iter().map(|b| format!("{b:02x}")).collect();
                bytes.join(" ")
            });
            writeln!(self.out, "{:08x}  {}", at + 16 * i, cells.collect::<Vec<_>>().join("  "))?
        }
        Ok(())
    }

    fn print(&mut self, details: bool) -> Step<()> {
        self.lead()?;
        let view = View {
            details: details || self.view.details,
            ..self.view
        };
        let table = Some(&self.table).filter(|_| !self.bare);
        sfdisk::list(self.out, &self.path, [self.bytes, self.table.sector], table, view)?;
        self.found.list(self.out, &self.table)?;
        Ok(())
    }

    /// The commands of both menus, and an unknown one.
    fn both(&mut self, letter: &str) -> Step<()> {
        match letter {
            "v" => {
                self.lead()?;
                sfdisk::verify(self.out, &self.table)?;
                Ok(())
            }
            "" => self.refuse(""),
            _ => self.refuse(&format!("{letter}: unknown command")),
        }
    }

    fn command(&mut self, letter: &str) -> Step<()> {
        let scheme = self.table.scheme;
        match (scheme, letter) {
            (Scheme::Bsd, "s" | "e") => return self.bsd(letter),
            (Scheme::Bsd, "x") if self.outer.is_some() => return self.bsd(letter),
            (_, "g" | "G" | "o" | "I") if self.outer.is_some() => return self.both(letter),
            _ => {}
        }
        match letter {
            "n" | "d" => self.table.movable()?,
            "t" | "e" | "a" | "b" | "c" => self.table.changeable()?,
            _ => {}
        }
        match letter {
            "m" if self.outer.is_some() => {
                write!(self.out, "{NESTED}")?;
                self.asked = 0;
            }
            "m" => {
                let own = match scheme {
                    _ if self.bare => "",
                    Scheme::Dos => "\n  DOS (MBR)\n   a   toggle a bootable flag\n   b   edit nested BSD disklabel\n",
                    Scheme::Sun => "\n  Sun\n   a   toggle the read-only flag\n   c   toggle the mountable flag\n",
                    Scheme::Sgi => "\n  SGI\n   a   select bootable partition\n   b   edit bootfile entry\n   c   select sgi swap partition\n",
                    Scheme::Bsd => "\n  BSD\n   e   edit drive data\n   s   show complete disklabel\n",
                    _ => "",
                };
                let mut text = MAIN.replace("@\n", own_text(own).as_str());
                if scheme == Scheme::Bsd {
                    // Two of its commands have the letters of others.
                    text = text.replace("   e   resize a partition\n", "");
                    text = text.replace("   s   create a new empty Sun partition table\n", "");
                }
                write!(self.out, "{text}")?;
                self.asked = 0;
            }
            "g" => self.label(Scheme::Gpt)?,
            "G" => self.label(Scheme::Sgi)?,
            "o" => self.label(Scheme::Dos)?,
            "s" => self.label(Scheme::Sun)?,
            "b" if scheme == Scheme::Dos => self.enter_bsd()?,
            "a" | "c" if scheme == Scheme::Sun => self.toggle(letter)?,
            "a" | "b" | "c" if scheme == Scheme::Sgi => self.sgi(letter)?,
            "n" => self.create()?,
            "d" => {
                let i = self.select()?;
                self.table.remove(i);
                self.changed = true;
                self.say(&format!("Partition {} has been deleted.", i + 1))?
            }
            "t" => self.retype()?,
            "e" => self.resize()?,
            "a" if scheme == Scheme::Dos => {
                let i = self.select()?;
                let p = self.part(i)?;
                p.boot = !p.boot;
                let on = p.boot;
                self.changed = true;
                self.say(&switched("bootable flag", i, on))?
            }
            "p" => self.print(false)?,
            "i" => self.details()?,
            "F" => {
                self.lead()?;
                sfdisk::free(self.out, &self.table, &self.path, self.view)?
            }
            "l" => show_types(scheme, self.out)?,
            "I" => self.load_script()?,
            "O" => self.save_script()?,
            _ => return self.both(letter),
        }
        Ok(())
    }

    fn write(&mut self) -> Result<u8> {
        self.table.save_with(self.file, &self.found.besides(&self.table))?;
        if self.outer.is_some() {
            self.changed = false;
            let node = String::from_utf8_lossy(&self.path).into_owned();
            self.say(&format!("Disklabel written to {node}."))?;
        }
        self.say("The partition table has been altered.")?;
        let result = match self.busy {
            true => None,
            false => bu_probe::reread(self.file)?,
        };
        let refused = |e: &Error| e.kind() == io::ErrorKind::ResourceBusy;
        // The kernel has no partitions of an image file, but of a loop device over it.
        let device = self.file.metadata()?.file_type().is_block_device();
        if self.outer.is_none() && (self.busy && device || matches!(&result, Some(Err(e)) if refused(e))) {
            // With a partition in use, only the others can change, but for its size.
            let refused = self.table.inform(self.file)?;
            for (how, n, e) in &refused {
                let how = match how {
                    Change::Add => format!("add partition {n} to"),
                    Change::Delete => format!("remove partition {n} from"),
                    Change::Resize => format!("resize partition {n} in"),
                };
                self.out.flush()?;
                paint::warn(&format!("Failed to {how} system: {}", bu_diag::file_error(e)))?;
            }
            if !refused.is_empty() {
                writeln!(self.out, "\nThe kernel still uses the old partitions. The new table will be used at the next reboot. ")?;
            }
            writeln!(self.out, "Syncing disks.")?;
        } else if let Some(result) = result {
            writeln!(self.out, "Calling ioctl() to re-read partition table.")?;
            if let Err(e) = result {
                self.out.flush()?;
                change::reread_failed(&e)?;
                writeln!(self.out, "\n{}\n", change::STALE)?;
                return Ok(1);
            }
            writeln!(self.out, "Syncing disks.")?
        }
        writeln!(self.out)?;
        Ok(0)
    }

    /// Whether the end of the input ends the editor. A user at a terminal can
    /// go back to the changes with n, or with one more Ctrl-C or Ctrl-D.
    fn leave(&mut self) -> Result<bool> {
        if !self.changed || self.tty.0.is_none() {
            return Ok(true);
        }
        let text = "All unwritten changes will be lost, do you really want to quit? (y/n)";
        match self.ask(text) {
            Ok(answer) if answer.starts_with(['n', 'N']) => Ok(false),
            Ok(_) => writeln!(self.out).map(|()| true),
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub fn run(mut self) -> Result<u8> {
        self.asked = self.table.notes.len() + self.found.warn(self.out, None, false)?;
        if self.blank {
            if self.asked > 0 {
                writeln!(self.out)?
            }
            writeln!(
                self.out,
                "Device does not contain a recognized partition table."
            )?;
            if !self.bare {
                write!(self.out, "{}", change::created(&self.table))?;
            }
            self.asked = 0;
        }
        let mut expert = false;
        loop {
            let text = if expert {
                "Expert command (m for help): "
            } else {
                "Command (m for help): "
            };
            writeln!(self.out)?;
            let line = match self.ask(text) {
                Ok(line) => line,
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                    writeln!(self.out)?;
                    if self.leave()? {
                        return Ok(0);
                    }
                    continue;
                }
                Err(e) => return Err(e),
            };
            // Only the first letter counts, as in the reference.
            let letter: String = line.chars().take(1).collect();
            let done = match letter.as_str() {
                "q" => {
                    writeln!(self.out)?;
                    return Ok(0);
                }
                other if self.bare && !"mpgGosIxrd".contains(other) => {
                    self.refuse("There is no partition table. Make one with g, G, o, or s.")
                }
                "r" if self.outer.is_some() => self.leave_bsd().map_err(Stop::from),
                "w" if self.outer.is_some() => self.write().map(|_| ()).map_err(Stop::from),
                "w" if !expert => match self.write() {
                    // At a terminal, the changes can be made good.
                    Err(e) if e.kind() == io::ErrorKind::Other && self.tty.0.is_some() => {
                        Err(Stop::Failed(e))
                    }
                    done => return done,
                },
                "x" if !expert && self.outer.is_none() => {
                    expert = true;
                    self.asked = 0;
                    Ok(())
                }
                "r" if expert => {
                    expert = false;
                    self.asked = 0;
                    Ok(())
                }
                other if expert => self.expert(other),
                other => self.command(other),
            };
            match done {
                Ok(()) | Err(Stop::Told) => {}
                Err(Stop::Failed(e)) if e.kind() == io::ErrorKind::Other => {
                    self.warn(&bu_diag::file_error(&e))?
                }
                Err(Stop::Failed(e)) => return Err(e),
            }
        }
    }
}

fn partition(start: usize, size: usize, kind: String) -> Result<Partition> {
    Ok(Partition {
        start,
        size,
        kind,
        uuid: bu_part::random()?,
        name: String::new(),
        boot: false,
        attributes: 0,
        entry: None,
    })
}

/// The partitions of a new Sun label: one for the system behind the cylinders with the label,
/// swap space of about 50 MiB in the last cylinders, but at most a third of them, and the whole
/// disk. The numbers of those that a disk of this size has come back.
fn usual_sun(t: &mut Table) -> Result<Vec<usize>> {
    let (cylinder, cylinders) = (t.step(), t.own.shape[0]);
    let first = t.free_from().div_ceil(cylinder);
    if cylinders == 0 {
        return Ok(Vec::new());
    }
    let swap = (50 * 1024 * 1024 / (cylinder * t.sector)).clamp(1, cylinders.div_ceil(3));
    let rest = cylinders - swap;
    let parts = match rest.checked_sub(first) {
        Some(system) => [(first, system, "83"), (rest, swap, "82"), (0, cylinders, "5")],
        None => [(0, 0, "83"), (0, 0, "82"), (0, cylinders, "5")],
    };
    let mut new = Vec::new();
    for (i, (start, size, kind)) in parts.into_iter().enumerate().filter(|(_, p)| p.1 > 0) {
        let mut p = partition(start * cylinder, size * cylinder, kind.into())?;
        if kind == "82" {
            p.attributes = bu_part::foreign::UNMOUNTABLE;
        }
        t.slots[i] = Some(p);
        new.push(i + 1);
    }
    Ok(new)
}

/// The part of a menu that only one kind of label has.
fn own_text(own: &str) -> String {
    format!("{own}\n")
}
fn switched(what: &str, i: usize, on: bool) -> String {
    let state = if on { "enabled" } else { "disabled" };
    format!("The {what} on partition {} is {state} now.", i + 1)
}
pub fn edit(
    file: &mut File,
    path: &OsStr,
    table: Option<Table>,
    view: View<'_>,
    manner: Manner,
    busy: bool,
    out: &mut impl Write,
) -> Result<u8> {
    let mut editor = Editor::new(out, path.as_bytes(), file, table, view, manner)?;
    editor.busy = busy;
    editor.run()
}

#[test]
fn numbers_join_three_in_a_row() {
    assert_eq!(numbers(Scheme::Dos, &[1, 2]), "1,2");
    assert_eq!(numbers(Scheme::Dos, &[1, 2, 3, 5]), "1-3,5");
    assert_eq!(numbers(Scheme::Bsd, &[1, 2, 5, 6, 7]), "a,b,e-g");
}

// The reference's answers for a disk of 64 MiB with 51200 sectors in use.
#[test]
fn last_sectors_follow_the_reference() {
    let t = Table::new(131072, Scheme::Dos, 512).unwrap();
    let last = |answer, start| last_sector(&t, answer, start, 131071);
    assert_eq!(last("+100", 51200), Some(51300));
    assert_eq!(last("+4M", 51200), Some(59391));
    assert_eq!(last("+4M", 60000), Some(67583));
    assert_eq!(last("+8MB", 2048), Some(18431));
    assert_eq!(last("-4M", 51200), Some(122879));
    assert_eq!(last("60000", 51200), Some(60000));
    assert_eq!(last("+zz", 51200), None);
    // One sector more than asked for, as in sfdisk.
    assert_eq!(last("+3K", 51200), Some(51206));
    // More is left behind the partition than asked for, and not less.
    assert_eq!(last("-3K", 51200), Some(129023));
}
