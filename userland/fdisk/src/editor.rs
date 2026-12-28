//! The editor: a menu of one-letter commands over a table in memory. The
//! prompts, their defaults, and the reports follow the reference, which was
//! driven through a pipe and on a terminal; the manual page lists what is left
//! out.
use bu_part::{types, units, Partition, Table};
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
        unix::{ffi::OsStrExt, fs::FileTypeExt},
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
    path: &'a [u8],
    file: &'a mut File,
    table: Table,
    /// Whether the table has changes that are not on the disk.
    changed: bool,
    bytes: usize,
    view: View<'a>,
    /// The label on the disk, which a new one of the other kind replaces.
    label: Option<bool>,
    /// What else the disk and its new partitions hold.
    found: Found,
    /// The disk was in use when it was opened. The kernel does not read its table again.
    busy: bool,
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
   o   create a new empty MBR (DOS) partition table

";
const EXPERT: &str = "
Help (expert commands):
@
  Generic
   p   print the partition table
   v   verify the partition table
   f   fix partitions order
   m   print this menu

  Save & Exit
   q   quit without saving changes
   r   return to main menu

";
const EXPERT_DOS: &str = "
  DOS (MBR)
   i   change the disk identifier
";
const EXPERT_GPT: &str = "
  GPT
   i   change disk GUID
   n   change partition name
   u   change partition UUID

   A   toggle the legacy BIOS bootable flag
   B   toggle the no block IO protocol flag
   R   toggle the required partition flag
   S   toggle the GUID specific bits
";
const RANGE: &str = "Value out of range.";

/// Numbers as the prompts show them: "1,2", and "1-4" from three in a row on.
fn numbers(list: &[usize]) -> String {
    let mut text = Vec::new();
    for run in list.chunk_by(|a, b| a + 1 == *b) {
        match run {
            [first, _, .., last] => text.push(format!("{first}-{last}")),
            _ => text.extend(run.iter().map(usize::to_string)),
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
    let next = match t.gpt {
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

/// The text of `l`: numbers for GPT, codes in four columns for DOS.
fn list_types(gpt: bool, out: &mut impl Write) -> Result<()> {
    let table = types::table(gpt);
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

/// The code of the type that an answer names: a number of the list, a code, or
/// an alias.
fn type_code(gpt: bool, answer: &str) -> Option<String> {
    if gpt {
        match answer.to_ascii_lowercase().as_str() {
            "home" => return Some("933AC7E1-2EB4-4F13-B844-0E14E2AEF915".into()),
            "xbootldr" => return Some("BC13C2FF-59E6-4262-A352-B275FD6F7172".into()),
            _ => {}
        }
        if let Ok(n) = answer.parse::<usize>() {
            let row = n.checked_sub(1).and_then(|n| types::table(true).get(n));
            return row.map(|(code, _)| code.to_string());
        }
    }
    let answer = answer.to_ascii_lowercase();
    sfdisk::kind(gpt, &answer).ok().filter(|code| code != "0")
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
        let label = table.as_ref().map(|t| t.gpt);
        let tty = Console::enter()?;
        let terminal = tty.0.is_some();
        let found = Found::new(file, table.as_ref(), Manner { terminal, ..manner })?;
        Ok(Self {
            tty,
            table: match table {
                Some(t) => t,
                None => {
                    let sector = sfdisk::sector(file, view.sector)?;
                    Table::new(bytes / sector, false, sector)?
                }
            },
            changed: label.is_none(),
            asked: 0,
            out,
            path,
            file,
            bytes,
            view,
            label,
            found,
            busy: false,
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
        let text = format!("Partition number ({}, default {default}): ", numbers(ids));
        self.number(&text, default, |n| ids.contains(&n))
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
        let gpt = self.table.gpt;
        let Some(&next) = free.first() else {
            match (gpt, extended) {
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
        if !gpt {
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
        let kind = match kind {
            "" => sfdisk::kind(gpt, "")?,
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
        self.place(i, sfdisk::kind(false, "")?)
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
                let main = self.table.parts().filter(|(i, _)| self.table.gpt || *i <= 4);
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
        let text = format!(
            "Last sector, +/-sectors or +/-size{{K,M,G,T,P}} ({start}-{end}, default {default}): "
        );
        let last = loop {
            let answer = self.ask(&text)?;
            if answer.is_empty() {
                break default;
            }
            match last_sector(&self.table, &answer, start, end) {
                Some(n) if (start..=end).contains(&n) => break n,
                // A size that is none is asked for again without a word.
                None if answer.strip_prefix(['+', '-']).is_some_and(|size| {
                    sfdisk::decimal(size).is_none_or(|size| units::parse(&size).is_none())
                }) => {}
                _ => self.warn(RANGE)?,
            }
        };
        let new = Partition {
            start,
            size: last - start + 1,
            kind,
            uuid: bu_part::random()?,
            name: String::new(),
            boot: false,
            attributes: 0,
            entry: None,
        };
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
        let gpt = self.table.gpt;
        let text = if gpt {
            "Partition type or alias (type L to list all): "
        } else {
            "Hex code or alias (type L to list all): "
        };
        let answer = loop {
            let answer = match self.ask(text) {
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => None,
                answer => Some(answer?),
            };
            match answer.as_deref() {
                Some("") => {}
                Some("L" | "l") => list_types(gpt, self.out)?,
                _ => break answer,
            }
        };
        let mut new = self.part(i)?.clone();
        let was = sfdisk::description(gpt, &new.kind);
        let Some(code) = answer.as_ref().and_then(|a| type_code(gpt, a)) else {
            // The reference takes a word it does not know for type 0 of a DOS
            // table, which loses the partition.
            if !gpt && answer.is_some() {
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
        let now = sfdisk::description(gpt, &code);
        new.kind = code;
        self.change(i, new)?;
        self.say(&format!("Changed type of partition '{was}' to '{now}'."))?;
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
        let columns: &[&str] = if self.table.gpt {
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
            let cell = sfdisk::cell(&self.table, self.path, i + 1, p, column, View::default());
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
    fn label(
&mut self, gpt: bool) -> Step<()> {
        let [sectors, sector] = self.size();
        self.table = Table::new(sectors, gpt, sector)?;
        self.changed = true;
        let text = change::created(&self.table);
        self.say(text.trim_end())?;
        self.asked = self.found.label(self.out, &mut self.table)?;
        Ok(())
    }

    fn save_script(&mut self) -> Step<()> {
        let name = self.ask("\nEnter script file name: ")?;
        let mut text = Vec::new();
        sfdisk::dump(&mut text, &self.table, self.path, false)?;
        if let Err(e) = std::fs::write(&name, text) {
            return self.refuse(&format!("Cannot open {name}: {}", bu_diag::file_error(&e)));
        }
        self.say("Script successfully saved.")?;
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
            self.path,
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
        self.changed = true;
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

    fn expert(&mut self, letter: &str) -> Step<()> {
        let gpt = self.table.gpt;
        if matches!(letter, "f" | "i") {
            self.table.changeable()?
        }
        match letter {
            "m" => {
                let own = if gpt { EXPERT_GPT } else { EXPERT_DOS };
                write!(
                    self.out,
                    "{}",
                    EXPERT.replace("@\n", own_text(own).as_str())
                )?;
                self.asked = 0;
            }
            "p" => self.print(true)?,
            "f" => {
                if !self.table.reorder() {
                    self.say("Nothing to do. Ordering is correct already.")?;
                } else {
                    self.changed = true;
                    self.say("Partitions order fixed.")?
                }
            }
            "i" => {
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

    fn print(&mut self, details: bool) -> Step<()> {
        self.lead()?;
        let view = View {
            details: details || self.view.details,
            ..self.view
        };
        sfdisk::list(self.out, self.path, [self.bytes, self.table.sector], Some(&self.table), view)?;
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
        let gpt = self.table.gpt;
        if matches!(letter, "n" | "d" | "t" | "e" | "a") {
            self.table.changeable()?
        }
        match letter {
            "m" => {
                let own = "\n  DOS (MBR)\n   a   toggle a bootable flag\n";
                let own = if gpt { "" } else { own };
                write!(self.out, "{}", MAIN.replace("@\n", own_text(own).as_str()))?;
                self.asked = 0;
            }
            "o" | "g" => self.label(letter == "g")?,
            "n" => self.create()?,
            "d" => {
                let i = self.select()?;
                self.table.remove(i);
                self.changed = true;
                self.say(&format!("Partition {} has been deleted.", i + 1))?
            }
            "t" => self.retype()?,
            "e" => self.resize()?,
            "a" if !gpt => {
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
                sfdisk::free(self.out, &self.table, self.path, self.view)?
            }
            "l" => list_types(gpt, self.out)?,
            "I" => self.load_script()?,
            "O" => self.save_script()?,
            _ => return self.both(letter),
        }
        Ok(())
    }

    fn write(&mut self) -> Result<u8> {
        // A table that cannot be written must not cost a file system its
        // signature.
        self.table.check(self.file)?;
        self.found.remove(&self.table)?;
        self.table.save(self.file)?;
        self.say("The partition table has been altered.")?;
        let result = match self.busy {
            true => None,
            false => bu_probe::reread(self.file)?,
        };
        let refused = |e: &Error| e.kind() == io::ErrorKind::ResourceBusy;
        // The kernel has no partitions of an image file, but of a loop device over it.
        let device = self.file.metadata()?.file_type().is_block_device();
        if self.busy && device || matches!(&result, Some(Err(e)) if refused(e)) {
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
        if self.label.is_none() {
            if self.asked > 0 {
                writeln!(self.out)?
            }
            writeln!(
                self.out,
                "Device does not contain a recognized partition table."
            )?;
            write!(self.out, "{}", change::created(&self.table))?;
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
                "w" if !expert => match self.write() {
                    // At a terminal, the changes can be made good.
                    Err(e) if e.kind() == io::ErrorKind::Other && self.tty.0.is_some() => {
                        Err(Stop::Failed(e))
                    }
                    done => return done,
                },
                "x" if !expert => {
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
    assert_eq!(numbers(&[1, 2]), "1,2");
    assert_eq!(numbers(&[1, 2, 3, 5]), "1-3,5");
}

// The reference's answers for a disk of 64 MiB with 51200 sectors in use.
#[test]
fn last_sectors_follow_the_reference() {
    let t = Table::new(131072, false, 512).unwrap();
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
