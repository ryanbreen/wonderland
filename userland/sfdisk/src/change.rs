//! Writing a table: the script on standard input, the options that change one
//! field, and the reports on either side of the write.
use super::*;
use crate::wipe::{Found, Manner, Wipe};
use std::{
    fs::File,
    io::{BufRead, IsTerminal, Seek},
};

/// The options that decide how a changed table is written.
#[derive(Clone, Copy, Default)]
pub struct Mode<'a> {
    pub quiet: bool,
    pub no_act: bool,
    pub force: bool,
    /// Do not check whether the disk is in use.
    pub unchecked: bool,
    /// Do not tell the kernel about the new table.
    pub silent: bool,
    /// Whether to remove what else the disk holds, and what its new partitions do.
    pub wipe: Wipe,
    pub wipe_partitions: Wipe,
    /// Copy the table before a change, to files whose names may start with this.
    pub backup: Option<Option<&'a OsStr>>,
    /// Lock the disk, as --lock was given.
    pub lock: Option<Option<&'a OsStr>>,
    /// Carry the data of a partition that moves, and where to log that.
    pub carry: Option<Option<&'a OsStr>>,
    /// The partition that --partno names is in use.
    pub held: bool,
}

/// Copy the table that is to change, if there is one and --backup asks for it.
pub fn copied(name: &str, path: &OsStr, mode: Mode<'_>, out: &mut impl Write) -> Result<bool> {
    let Some(prefix) = mode.backup else {
        return Ok(true);
    };
    let Some(mut f) = open(name, path, false)? else {
        return Ok(false);
    };
    // One that cannot be read ends this: the change would lose it. On a disk that has
    // grown, its second copy is still where the disk ended.
    let Some(t) = Table::load(&mut f)? else {
        return Ok(true);
    };
    Ok(backup::save(name, path, &mut f, &t, prefix, mode.quiet, out)? == 0)
}

/// Open the disk for writing, and lock it if that is asked for. Without --force or
/// --no-reread, one that is in use is refused.
pub fn open_disk(
    name: &str,
    path: &OsStr,
    mode: Mode<'_>,
    checked: bool,
    out: &mut impl Write,
) -> Result<Option<File>> {
    let locked = |file: Option<File>| {
        if let Some(file) = &file {
            bu_probe::lock(file, name, path, mode.lock)?;
        }
        Ok(file)
    };
    if mode.no_act {
        return locked(open(name, path, false)?);
    }
    if !checked || mode.unchecked {
        return locked(open_shared(name, path)?);
    }
    let shown = |out: &mut dyn Write, text: &str| {
        if mode.quiet {
            return Ok(());
        }
        writeln!(
            out,
            "Checking that no-one is using this disk right now ... {text}\n"
        )
    };
    let used = bu_probe::in_use(Path::new(path)).ok().flatten().is_some();
    if used {
        shown(out, "FAILED")?;
        out.flush()?;
        paint::warn(
            "This disk is currently in use - repartitioning is probably a bad idea.\n\
             Umount all file systems, and swapoff all swap partitions on this disk.\n\
             Use the --no-reread flag to suppress this check.\n",
        )?;
        if !mode.force {
            report(name, &[b"Use the --force flag to overrule all checks."])?;
            return Ok(None);
        }
        return locked(open_shared(name, path)?);
    }
    let file = locked(open(name, path, true)?)?;
    if file.is_some() {
        shown(out, "OK")?;
    }
    Ok(file)
}

/// Open for writing a disk that is in use, for a user who was warned.
pub fn open_shared(name: &str, path: &OsStr) -> Result<Option<File>> {
    report_open(name, path, bu_probe::image_shared(Path::new(path)))
}

/// Write the table, and have the kernel read it if the disk is a device.
pub fn write(t: &Table, f: &mut File, mode: Mode<'_>, out: &mut impl Write) -> Result<()> {
    let mut say = |text: &str| {
        if mode.quiet {
            return Ok(());
        }
        writeln!(out, "{text}")
    };
    if mode.no_act {
        return say("The partition table is unchanged (--no-act).");
    }
    t.save(f)?;
    say("\nThe partition table has been altered.")?;
    if mode.silent {
        return Ok(());
    }
    let Some(result) = bu_probe::reread(f)? else {
        return Ok(());
    };
    say("Calling ioctl() to re-read partition table.")?;
    if let Err(e) = result {
        reread_failed(&e)?;
        say(STALE)?;
    }
    say("Syncing disks.")
}

/// What follows a table the kernel did not take.
pub const STALE: &str = "The kernel still uses the old table. The new table will be used at the next reboot or after you run partprobe(8) or partx(8).";
pub fn reread_failed(e: &Error) -> Result<()> {
    let why = bu_diag::file_error(e);
    paint::warn(&format!("Re-reading the partition table failed.: {why}"))
}

/// The report of a new partition.
pub fn added(gpt: bool, number: usize, p: &Partition) -> String {
    format!(
        "Created a new partition {number} of type '{}' and of size {}.",
        description(gpt, &p.kind),
        bu_part::units::long(p.size as u64 * 512)
    )
}

pub fn created(t: &Table) -> String {
    if t.gpt {
        format!("Created a new GPT disklabel (GUID: {}).\n", t.id)
    } else {
        format!(
            "Created a new DOS (MBR) disklabel with disk identifier {}.\n",
            t.id
        )
    }
}

/// Whether partition `n` can be changed. What it needs is reported.
pub fn changeable(name: &str, path: &OsStr, table: Option<&Table>, n: usize) -> Result<bool> {
    let why = match table {
        None => "no partition table was found".to_string(),
        // The next logical partition can be made, after the four primary ones.
        Some(t) if n > t.slots.len() + usize::from(!t.gpt) => {
            let most = t.slots.len();
            format!("partition table contains only {most} partitions")
        }
        Some(t) => {
            if t.slots.get(n - 1).is_none_or(Option::is_none) {
                let lines = [b"warning: ".as_slice(), path.as_bytes(), b": partition "].concat();
                bu_sys::messages().write_all(&lines)?;
                writeln!(bu_sys::messages(), "{n} is not defined yet")?;
            }
            return Ok(true);
        }
    };
    let text = format!(": cannot modify partition {n}: {why}");
    report(name, &[path.as_bytes(), text.as_bytes()])?;
    Ok(false)
}

/// Run a script, and show the table before and after it.
pub fn from_script(
    f: &mut File,
    old: Option<Table>,
    path: &[u8],
    plan: Plan,
    mode: Mode<'_>,
    out: &mut impl Write,
) -> Result<u8> {
    let bytes = bu_probe::size(f)? as usize;
    let terminal = io::stdin().is_terminal();
    let before = match plan {
        Plan::One(n) => old.as_ref().and_then(|t| Some((n, t.slots.get(n - 1)?.clone()?))),
        _ => None,
    };
    let manner = Manner {
        disk: mode.wipe,
        partitions: mode.wipe_partitions,
        terminal,
        editor: false,
        quiet: mode.quiet,
    };
    let mut found = Found::new(f, old.as_ref(), manner)?;
    found.warn(out, None, matches!(plan, Plan::Replace(_)))?;
    if !mode.quiet {
        head(out, path, bytes)?;
        if let Some(t) = &old {
            identity(out, t)?;
            writeln!(out, "\nOld situation:")?;
            parts(out, path, t, View::default())?;
        }
        writeln!(out)?;
        out.flush()?;
    }
    let mut input = io::stdin().lock();
    let talk = Talk {
        out,
        quiet: mode.quiet,
        terminal,
        found: &mut found,
    };
    let done = script(bytes / 512, old, plan, path, &mut input, talk);
    if done.is_err() && !mode.quiet {
        writeln!(out)?;
        out.flush()?;
    }
    let Some(done) = done? else { return Ok(1) };
    if !mode.quiet {
        writeln!(out, "\nNew situation:")?;
        if let Some(t) = &done.table {
            identity(out, t)?;
            parts(out, path, t, View::default())?;
            found.list(out, t)?;
        }
    }
    // Nothing made a table, so there is nothing to write.
    let Some(table) = done.table else {
        return Ok(1);
    };
    if terminal && !done.sure && !agreed(&mut input, out, WRITE)? {
        if !mode.quiet {
            writeln!(out, "Leaving.")?;
        }
        return Ok(0);
    }
    let carry = match (mode.carry, before) {
        (Some(log), Some((n, old))) => shift::Move::new(path, n, &old, &table, mode.held, log)?,
        _ => None,
    };
    if !mode.no_act {
        // A table that cannot be written costs nothing.
        table.check(f)?;
        found.remove(&table)?;
        if let Some(carry) = &carry {
            if !mode.quiet {
                carry.show(out, false)?;
                out.flush()?;
            }
            carry.carry(f)?;
        }
        // This also removes the boot code of the old table.
        if mode.wipe == Wipe::Always && table.is_new() {
            f.rewind()?;
            f.write_all(&[0; 440])?;
        }
    }
    write(&table, f, mode, out)?;
    if let Some(carry) = carry.filter(|_| mode.no_act && !mode.quiet) {
        carry.show(out, true)?;
        writeln!(out, "Your data has not been moved (--no-act).")?;
    }
    Ok(0)
}

const WRITE: &str = "\nDo you want to write this to disk? [Y]es/[N]o: ";

/// Ask, until the answer is yes or no. The end of the input is a no.
fn agreed(input: &mut impl BufRead, out: &mut impl Write, text: &str) -> Result<bool> {
    writeln!(out)?;
    loop {
        write!(out, "{}", text.trim_start())?;
        out.flush()?;
        let mut answer = Vec::new();
        if io::Read::take(&mut *input, 4096).read_until(b'\n', &mut answer)? == 0 {
            writeln!(out)?;
            return Ok(false);
        }
        match answer.trim_ascii().to_ascii_lowercase().as_slice() {
            b"y" | b"yes" => return Ok(true),
            b"n" | b"no" => return Ok(false),
            _ => {}
        }
    }
}

/// What a script starts from.
#[derive(Clone, Copy)]
pub enum Plan {
    /// A new table, of this kind when the script does not name one.
    Replace(Option<bool>),
    /// The partitions already there stay.
    Append,
    /// Only this partition changes, and what a line leaves out is kept.
    One(usize),
}

/// What `help` in a script prints.
const GUIDE: &str = "
Commands:
  print   Show the partitions
  write   Write the table and end
  quit    End, and ask before writing on a terminal; so does the end of the input
  abort   End, and leave the disk alone
  help    Show this guide
Partitions:
  START, SIZE, TYPE, *
  START and SIZE count sectors, or end in K, M, G, or T. TYPE is a code, a GPT
  type UUID, or a letter such as L for Linux and S for swap. * marks a bootable
  partition of a DOS table. What is left out takes its default: \", 4G\" makes
  4 GiB at the first free place.
";

/// Where the prompts and the reports of a script go. On a terminal each line
/// is asked for; otherwise a prompt only labels the report of its line.
pub struct Talk<'a, W: Write> {
    pub out: &'a mut W,
    pub quiet: bool,
    pub terminal: bool,
    /// What the disk holds.
    pub found: &'a mut Found,
}

/// The table a finished script leaves, or `None` when there is none: the disk
/// had no table, and the script did not make one.
pub struct Done {
    pub table: Option<Table>,
    /// The script ended with `write`, which asks for no confirmation.
    pub sure: bool,
}

/// What the headers of a script say of the table it makes.
#[derive(Default)]
struct Header {
    label: Option<bool>,
    id: Option<String>,
    first: Option<usize>,
    last: Option<usize>,
}
impl Header {
    /// Take a header line, or tell that it is unknown.
    fn take(&mut self, key: &str, v: &str) -> Result<bool> {
        match key {
            "label" => {
                self.label = Some(match v {
                    "gpt" => true,
                    "dos" | "mbr" => false,
                    _ => return Err(invalid()),
                })
            }
            "label-id" => self.id = Some(v.to_owned()),
            "unit" if v == "sectors" => {}
            "sector-size" if v == "512" => {}
            "grain" if matches!(v, "512" | "1048576" | "1M" | "1MiB") => {}
            "first-lba" => self.first = Some(sectors(v)?),
            "last-lba" => self.last = Some(sectors(v)?),
            "table-length" if v == "128" => {}
            "device" => {}
            "unit" | "sector-size" | "grain" | "table-length" => return Err(invalid()),
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// What keeps the headers from making a table of N sectors.
    fn refused(&self, n: usize, other: bool) -> Option<&'static str> {
        if !self.label.unwrap_or(other) || n < 68 {
            return None;
        }
        let good = |at: Option<usize>| at.is_none_or(|at| (34..=n - 34).contains(&at));
        match (good(self.first), good(self.last)) {
            (false, _) => Some("First LBA specified by script is out of range."),
            (_, false) => Some("Last LBA specified by script is out of range."),
            _ => None,
        }
    }

    fn table(&self, n: usize, other: bool) -> Result<Table> {
        let mut t = Table::new(n, self.label.unwrap_or(other))?;
        if let Some(id) = &self.id {
            t.set_id(id)?
        }
        t.first = self.first.unwrap_or(t.first);
        t.last = self.last.unwrap_or(t.last);
        Ok(t)
    }
}

/// Whether no partition can be added, not even a logical one.
fn is_full(t: &Table) -> bool {
    let mut slots = t.slots.iter();
    slots.all(|slot| slot.as_ref().is_some_and(|p| !p.extended()))
}

/// Run a script. `None` means that it gave up, and that nothing may be
/// written.
pub fn script<W: Write>(
    n: usize,
    old: Option<Table>,
    plan: Plan,
    path: &[u8],
    input: &mut impl BufRead,
    talk: Talk<'_, W>,
) -> Result<Option<Done>> {
    let Talk {
        out,
        quiet,
        terminal,
        found,
    } = talk;
    let replace = matches!(plan, Plan::Replace(_));
    let other = match plan {
        Plan::Replace(Some(gpt)) => gpt,
        _ => old.as_ref().is_some_and(|t| t.gpt),
    };
    let mut next = match plan {
        Plan::One(i) => i,
        Plan::Append => {
            let last = old.as_ref().and_then(|t| t.parts().last().map(|(i, _)| i));
            last.unwrap_or(1) + 1
        }
        Plan::Replace(_) => 1,
    };
    // The table that lines change. A new one takes the place of the old only
    // once the script asks for it, by a partition or by a label of its own.
    let (mut table, old) = if replace { (None, old) } else { (old, None) };
    let mut header = Header::default();
    let prompt = |next: usize, begun: bool| {
        if begun || !replace {
            [node(path, next).as_slice(), b": "].concat()
        } else {
            b">>> ".to_vec()
        }
    };
    let mut input = io::Read::take(input, 65537);
    let mut line = Vec::new();
    let mut count = 0;
    loop {
        // Nothing fits into a full table, so what follows is not read. With an
        // extended partition, the lines for logical ones can follow.
        if !matches!(plan, Plan::One(_)) && table.as_ref().is_some_and(is_full) {
            if !quiet {
                writeln!(out, "All partitions used.")?;
            }
            return Ok(Some(Done { table, sure: false }));
        }
        if terminal {
            out.write_all(&prompt(next, table.is_some()))?;
            out.flush()?;
        }
        line.clear();
        let read = input.read_until(b'\n', &mut line)?;
        if input.limit() == 0 {
            return Err(Error::other("script exceeds 64 KiB"));
        }
        count += 1;
        let mut bytes = line.trim_ascii();
        if read > 0 && (bytes.is_empty() || bytes.starts_with(b"#")) {
            continue;
        }
        if !terminal && !quiet {
            out.write_all(&prompt(next, table.is_some()))?;
        }
        if read == 0 || bytes == b"write" {
            if read == 0 && !quiet {
                writeln!(out, "Done.")?;
            }
            // A label by itself makes an empty table.
            if replace && table.is_none() && header.label.is_some() {
                if let Some(why) = header.refused(n, other) {
                    return give_up(out, &[why, NO_HEADERS], quiet);
                }
                let mut t = header.table(n, other)?;
                if !quiet {
                    out.write_all(created(&t).as_bytes())?;
                }
                found.label(out, &mut t)?;
                table = Some(t);
            }
            let table = table.or(old);
            if let Some(t) = &table {
                t.validate()?;
            }
            return Ok(Some(Done {
                table,
                sure: read > 0,
            }));
        }
        if bytes == b"quit" {
            return Ok(Some(Done {
                table: table.or(old),
                sure: false,
            }));
        }
        if bytes == b"abort" {
            return give_up(out, &[], quiet);
        }
        let unknown = format!("line {count}: unsupported command");
        if bytes == b"print" || bytes == b"help" {
            if quiet {
                continue;
            }
            if bytes == b"help" {
                writeln!(out, "{GUIDE}")?;
            } else if let Some(t) = table.as_ref().or(old.as_ref()) {
                parts(out, path, t, View::default())?;
            }
            continue;
        }
        let mut slot = None;
        // A dump may be restored to a differently named image. The device
        // prefix has no authority to redirect writes away from the operand.
        let device = bytes.starts_with(b"device:");
        if let Some(rest) = bytes
            .strip_prefix(path)
            .filter(|rest| {
                // A header can start like the name of the disk.
                let name = rest.split(|&b| b == b':').next().unwrap_or_default();
                let number = name.strip_prefix(b"p").unwrap_or(name).trim_ascii_end();
                rest.contains(&b':') && number.first().is_some_and(u8::is_ascii_digit)
            })
            .or_else(|| {
                let colon = bytes.iter().position(|b| *b == b':')?;
                let prefix = bytes[..colon].trim_ascii_end();
                let digits = prefix
                    .iter()
                    .rev()
                    .take_while(|b| b.is_ascii_digit())
                    .count();
                (digits > 0 && !prefix.contains(&b'=')).then_some(&bytes[prefix.len() - digits..])
            })
            .filter(|_| !device)
        {
            let k = rest.iter().position(|b| *b == b':').ok_or_else(invalid)?;
            let suffix = std::str::from_utf8(&rest[..k])
                .map_err(|_| invalid())?
                .trim()
                .trim_start_matches('p');
            slot = Some(
                suffix
                    .parse::<usize>()
                    .map_err(|_| invalid())?
                    .checked_sub(1)
                    .ok_or_else(invalid)?,
            );
            bytes = rest[k + 1..].trim_ascii()
        }
        let named = String::from_utf8_lossy(bytes);
        if let Some((key, v)) = named.split_once(':').filter(|(key, _)| !key.contains('=')) {
            if replace && table.is_some() {
                return give_up(out, &[&unknown], quiet);
            }
            // A table that stays keeps its own label, whatever the headers of
            // a dump say.
            let Ok(known) = header.take(key.trim(), v.trim()) else {
                return give_up(out, &[&unknown], quiet);
            };
            if known {
                if !quiet {
                    writeln!(out, "Script header accepted.")?;
                }
            } else {
                let key = key.trim();
                out.flush()?;
                writeln!(bu_sys::messages(), "Unknown script header '{key}' -- ignore.")?;
            }
            continue;
        }
        let line = std::str::from_utf8(bytes).map_err(|_| invalid())?;
        if replace && table.is_none() {
            if let Some(why) = header.refused(n, other) {
                return give_up(out, &[why, NO_HEADERS], quiet);
            }
            let mut t = header.table(n, other)?;
            if !quiet {
                out.write_all(created(&t).as_bytes())?;
            }
            found.label(out, &mut t)?;
            if !quiet && !terminal {
                out.write_all(&prompt(next, true))?;
            }
            table = Some(t);
        }
        // There is nothing to add to, and no label was asked for.
        let Some(t) = &mut table else {
            let text = format!("Failed to add #{next} partition: Invalid argument");
            return give_up(out, &[&text], quiet);
        };
        let was = match plan {
            Plan::One(i) => {
                slot = Some(i - 1);
                t.slots.get_mut(i - 1).and_then(Option::take)
            }
            _ => None,
        };
        let changed = was.is_some();
        let i = match add(t, slot, was, line) {
            Ok(Made::Number(i)) => i,
            Ok(Made::No(text, why)) => {
                let end = match plan {
                    Plan::One(_) if text.is_some() => None,
                    Plan::One(_) => Some(format!("Failed to resize partition #{next}.")),
                    _ => Some(format!("Failed to add #{next} partition: {why}")),
                };
                let said: Vec<_> = text.iter().chain(&end).map(String::as_str).collect();
                return give_up(out, &said, quiet);
            }
            Err(e) if e.to_string() == invalid().to_string() => {
                return give_up(out, &[&unknown], quiet);
            }
            Err(e) => return Err(e),
        };
        if !changed && !quiet {
            let p = t.slots[i - 1].as_ref().ok_or_else(invalid)?;
            writeln!(out, "{}", added(t.gpt, i, p))?;
        }
        // One that only changes keeps what it holds.
        if !matches!(plan, Plan::One(_)) {
            found.partition(out, t, i, |out, text| agreed(&mut input, out, text))?;
        }
        if matches!(plan, Plan::One(_)) {
            return Ok(Some(Done { table, sure: false }));
        }
        next = i + 1;
    }
}

/// What follows the reason why the headers of a script make no table.
const NO_HEADERS: &str = "Failed to apply script headers, disk label not created: Numerical result out of range";

/// Tell why a script ends here, and that nothing is written.
fn give_up(out: &mut impl Write, why: &[&str], quiet: bool) -> Result<Option<Done>> {
    out.flush()?;
    for text in why {
        paint::warn(text)?
    }
    if !quiet {
        writeln!(out, "Leaving.\n")?
    }
    Ok(None)
}

/// The numbers of the partitions an option names.
fn chosen(name: &str, operands: &[&OsStr]) -> Result<Option<Vec<usize>>> {
    let mut list = Vec::new();
    for arg in operands {
        match arg.to_str().and_then(|s| s.parse().ok()) {
            Some(0) => {
                report(name, &[b"partition number must be a positive number"])?;
                return Ok(None);
            }
            Some(n) => list.push(n),
            None => {
                report(
                    name,
                    &[b"failed to parse partition number: '", arg.as_bytes(), b"'"],
                )?;
                return Ok(None);
            }
        }
    }
    Ok(Some(list))
}

/// --delete, --activate, --disk-id, and --part-*: change the table that is
/// there, or print one field of it when no new value is given.
pub fn action(
    name: &str,
    what: &str,
    operands: &[&OsStr],
    mode: Mode<'_>,
    out: &mut impl Write,
) -> Result<u8> {
    let [path, rest @ ..] = operands else {
        report(name, &[b"no disk device specified"])?;
        return Ok(1);
    };
    let modify = match what {
        "delete" | "reorder" | "relocate" => true,
        "activate" | "disk-id" => !rest.is_empty(),
        _ => rest.len() > 1,
    };
    if modify && !copied(name, path, mode, out)? {
        return Ok(1);
    }
    let Some(mut f) = (if modify {
        open_disk(
            name,
            path,
            Mode {
                quiet: true,
                ..mode
            },
            true,
            out,
        )?
    } else {
        open(name, path, false)?
    }) else {
        return Ok(1);
    };
    let refuse = |parts: &[&[u8]]| -> Result<u8> {
        report(name, &[&[path.as_bytes(), b": "], parts].concat())?;
        Ok(1)
    };
    let table = match modify {
        true => load_grown(&mut f)?,
        false => Table::load(&mut f)?,
    };
    let Some(mut t) = table else {
        return refuse(&[b"does not contain a recognized partition table"]);
    };
    notes(Some(&t))?;
    // Deleting everything needs no knowledge of what goes.
    if modify && !(what == "delete" && rest.is_empty()) {
        t.changeable()?;
    }
    let say = |out: &mut dyn Write, text: String| {
        if mode.quiet {
            return Ok(());
        }
        writeln!(out, "{text}")
    };
    match what {
        "delete" => {
            let Some(mut list) = chosen(name, rest)? else {
                return Ok(1);
            };
            if list.is_empty() {
                t.clear();
            }
            let there = |n: usize| t.slots.get(n - 1).is_some_and(Option::is_some);
            let twice = |i: usize| list[..i].contains(&list[i]);
            if let Some(i) = (0..list.len()).find(|&i| !there(list[i]) || twice(i)) {
                let which = format!("partition {}: failed to delete", list[i]);
                return refuse(&[which.as_bytes()]);
            }
            // Those after a logical one get other numbers, so the last goes first.
            list.sort_unstable();
            for n in list.into_iter().rev() {
                t.remove(n - 1);
            }
        }
        "reorder" | "relocate" if !rest.is_empty() => {
            report(name, &[b"unexpected arguments"])?;
            return Ok(1);
        }
        // The table was given the whole disk above.
        "relocate" => {}
        "reorder" => {
            let text = match t.reorder() {
                true => "Partitions order fixed.",
                false => "Nothing to do. Ordering is correct already.",
            };
            say(out, text.into())?;
            if text.starts_with('N') {
                return Ok(0);
            }
        }
        "activate" => {
            if t.gpt {
                return refuse(&[b"toggle boot flags is supported for MBR only"]);
            }
            if !modify {
                for (i, _) in t.parts().filter(|(_, p)| p.boot) {
                    out.write_all(&node(path.as_bytes(), i))?;
                    writeln!(out)?;
                }
                return Ok(0);
            }
            let list = if rest == ["-"] {
                Vec::new()
            } else {
                match chosen(name, rest)? {
                    Some(list) => list,
                    None => return Ok(1),
                }
            };
            if let Some(n) = list
                .iter()
                .find(|&&n| t.slots.get(n - 1).is_none_or(Option::is_none))
            {
                let which = format!("partition {n}: failed to toggle bootable flag");
                return refuse(&[which.as_bytes()]);
            }
            for (i, slot) in t.slots.iter_mut().enumerate() {
                let Some(p) = slot else { continue };
                let on = list.contains(&(i + 1));
                if p.boot != on {
                    p.boot = on;
                    let state = if on { "enabled" } else { "disabled" };
                    say(
                        out,
                        format!("The bootable flag on partition {} is {state} now.", i + 1),
                    )?;
                }
            }
        }
        "disk-id" => {
            let [value] = rest else {
                if rest.is_empty() {
                    writeln!(out, "{}", t.id)?;
                    return Ok(0);
                }
                return Err(Error::other("unexpected arguments"));
            };
            let before = t.id.clone();
            if t.set_id(value.to_str().unwrap_or_default()).is_err() {
                if t.gpt {
                    paint::warn("Failed to parse your UUID.")?;
                }
                return refuse(&[b"failed to set disklabel ID"]);
            }
            say(
                out,
                format!("Disk identifier changed from {before} to {}.", t.id),
            )?;
        }
        _ => {
            let (number, value) = match rest {
                [number] => (number, None),
                [number, value] => (number, Some(value.to_str().unwrap_or("\0"))),
                [] => {
                    report(name, &[b"no partition number specified"])?;
                    return Ok(1);
                }
                _ => return Err(Error::other("unexpected arguments")),
            };
            let Some(n) = chosen(name, &[number])?.and_then(|list| list.first().copied()) else {
                return Ok(1);
            };
            let gpt = t.gpt;
            let refuse = |text: &str| refuse(&[format!("partition {n}: {text}").as_bytes()]);
            let most = t.slots.len();
            if n > most {
                return refuse(&format!("partition table contains only {most} partitions"));
            }
            if let ("part-type", Some(Ok(kind))) = (what, value.map(|v| kind(gpt, v))) {
                if let Err(e) = t.retype(n - 1, &kind) {
                    paint::warn(&e.to_string())?;
                    return refuse("failed to set partition type");
                }
            }
            let Some(p) = t.slots.get_mut(n - 1).and_then(Option::as_mut) else {
                return refuse("partition is unused");
            };
            let ids = |p: &Partition| p.uuid.to_string().to_ascii_uppercase();
            match (what, value) {
                ("part-type", None) => {
                    writeln!(out, "{:>2}", p.kind)?;
                    return Ok(0);
                }
                ("part-type", Some(v)) => match kind(gpt, v) {
                    Ok(kind) => p.kind = kind,
                    Err(_) => {
                        let text = format!("failed to parse partition type '{v}'");
                        return refuse(&text);
                    }
                },
                ("part-attrs", None) => {
                    if !gpt && p.boot {
                        writeln!(out, "80")?;
                    } else if p.attributes != 0 {
                        writeln!(out, "{}", attribute_names(p.attributes)?)?;
                    }
                    return Ok(0);
                }
                ("part-attrs", Some(v)) => match attributes(v) {
                    Ok(value) if gpt => p.attributes = value,
                    _ => return refuse("failed to set partition attributes"),
                },
                ("part-label", _) if !gpt => return refuse("failed to get partition name"),
                ("part-label", None) => {
                    writeln!(out, "{}", plain(&p.name))?;
                    return Ok(0);
                }
                ("part-label", Some(v)) => {
                    if v.contains('\0') || v.encode_utf16().count() > 36 {
                        return refuse("failed to set partition name");
                    }
                    let before = std::mem::replace(&mut p.name, v.to_owned());
                    say(
                        out,
                        format!(
                            "Partition name changed from '{}' to '{}'.",
                            plain(&before),
                            plain(v)
                        ),
                    )?;
                }
                (_, _) if !gpt => return refuse("failed to get partition UUID"),
                (_, None) => {
                    writeln!(out, "{}", ids(p))?;
                    return Ok(0);
                }
                (_, Some(v)) => {
                    let Some(uuid) = Uuid::parse(v.as_bytes()) else {
                        return refuse("failed to set partition UUID");
                    };
                    let before = ids(p);
                    p.uuid = uuid;
                    let after = ids(p);
                    say(
                        out,
                        format!("Partition UUID changed from {before} to {after}."),
                    )?;
                }
            }
        }
    }
    write(&t, &mut f, mode, out)?;
    Ok(0)
}

/// The answers of sfdisk 2.41.5 for a disk of 64 MiB: a partition that is there
/// takes the last usable sector, and a new one ends on the grain.
#[test]
fn a_size_of_plus_never_shrinks_a_partition() {
    let run = |old: Option<Table>, plan, text: &str| {
        let talk = Talk {
            out: &mut io::sink(),
            quiet: true,
            terminal: false,
            found: &mut Found::default(),
        };
        let done = script(131072, old, plan, b"d", &mut text.as_bytes(), talk);
        done.unwrap().unwrap().table.unwrap()
    };
    let make = |size| {
        let text = format!("label: gpt\nstart=2048,size={size}\n");
        run(None, Plan::Replace(None), &text)
    };
    for size in [16384, 128983, 128991] {
        let t = run(Some(make(size)), Plan::One(1), ",+\n");
        assert_eq!(t.slots[0].as_ref().unwrap().size, 128991, "{size}");
    }
    let t = run(Some(make(16384)), Plan::One(2), ",+\n");
    assert_eq!(t.slots[1].as_ref().unwrap().size, 110592);
}

/// Where sfdisk 2.41.5 puts a primary partition beside an unused extended one.
#[test]
fn a_primary_partition_stays_out_of_an_extended_one() {
    let mut out = io::sink();
    let talk = Talk {
        out: &mut out,
        quiet: true,
        terminal: false,
        found: &mut Found::default(),
    };
    let text = "label: dos\nstart=2048,size=40960,type=5\n,10M\n";
    let plan = Plan::Replace(None);
    let done = script(131072, None, plan, b"d", &mut text.as_bytes(), talk);
    let t = done.unwrap().unwrap().table.unwrap();
    assert_eq!(t.slots[1].as_ref().unwrap().start, 43008);
}
