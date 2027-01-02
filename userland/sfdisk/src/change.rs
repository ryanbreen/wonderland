//! Writing a table: the script on standard input, the options that change one
//! field, and the reports on either side of the write.
use super::*;
use crate::wipe::{Found, Manner, Wipe};
use bu_part::{foreign::Headers, Besides};
use bu_sys::disk::Block;
use std::{
    fs::File,
    io::{BufRead, IsTerminal, Read, Seek},
    os::{
        fd::AsFd,
        unix::fs::{FileTypeExt, MetadataExt},
    },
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
    /// Have each part of that data on the disk before the next one is read.
    pub settle: bool,
    /// Put the second GPT behind the last partition, and not at the end of the disk.
    pub mini: bool,
    /// The open disk is also a claim on it, as `open_disk` told.
    pub claimed: bool,
    /// The bytes of a sector, where the user names them.
    pub sector: Option<usize>,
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
    let Some(t) = load(&mut f, mode.sector)? else {
        return Ok(true);
    };
    Ok(backup::save(name, path, &mut f, &t, prefix, mode.quiet, out)? == 0)
}

/// Open the disk for writing, and lock it if that is asked for. Without --force or
/// --no-reread, one that is in use is refused. The result also tells whether the open file is
/// a claim, with which the kernel refuses to mount what is on the disk.
pub fn open_disk(
    name: &str,
    path: &OsStr,
    mode: Mode<'_>,
    checked: bool,
    out: &mut impl Write,
) -> Result<Option<(File, bool)>> {
    let locked = |file: Option<File>, claimed: bool| {
        if let Some(file) = &file {
            bu_probe::lock(file, name, path, mode.lock)?;
        }
        Ok(file.map(|file| (file, claimed)))
    };
    if mode.no_act {
        return locked(open(name, path, false)?, false);
    }
    if !checked || mode.unchecked {
        return locked(open_shared(name, path)?, false);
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
        return locked(open_shared(name, path)?, false);
    }
    let file = locked(open(name, path, true)?, true)?;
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
pub fn write(t: &Table, besides: &Besides, f: &mut File, mode: Mode<'_>, out: &mut impl Write) -> Result<()> {
    if !mode.no_act {
        t.save_with(f, besides)?;
        return written(f, mode, out);
    }
    match mode.quiet {
        true => Ok(()),
        false => writeln!(out, "The partition table is unchanged (--no-act)."),
    }
}

/// Have the kernel read the table that was written. That does not depend on whether the
/// messages about it can be written.
fn written(f: &File, mode: Mode<'_>, out: &mut impl Write) -> Result<()> {
    let result = match mode.silent {
        true => None,
        false => bu_probe::reread(f).unwrap_or_else(|e| Some(Err(e))),
    };
    told(result, mode, out)
}
/// The same for a disk with these claims, of which the kernel has dropped these partitions.
fn announce(
    t: &Table,
    f: &File,
    claims: bu_probe::Held,
    gone: &[bu_probe::Known],
    mode: Mode<'_>,
    out: &mut impl Write,
) -> Result<()> {
    let whole = claims.whole();
    if gone.is_empty() {
        return written(whole.as_ref().unwrap_or(f), mode, out);
    }
    // What is left can have other numbers now.
    let result = t.inform(f).and_then(|refused| match refused.into_iter().next() {
        Some((_, _, e)) => Err(e),
        None => Ok(()),
    });
    told(Some(result), mode, out)
}
/// Have the kernel take these partitions again, as the table stays the old one.
fn give_back(f: &File, gone: &[bu_probe::Known]) -> Result<()> {
    for (n, e) in bu_probe::restore(f, gone) {
        let why = bu_diag::file_error(&e);
        paint::warn(&format!("The kernel did not take partition {n} back: {why}. partprobe(8) has it read the table again."))?;
    }
    Ok(())
}
/// Say that the table was written, and whether the kernel has it.
fn told(result: Option<Result<()>>, mode: Mode<'_>, out: &mut impl Write) -> Result<()> {
    let mut say = |text: &str| match mode.quiet {
        true => Ok(()),
        false => writeln!(out, "{text}"),
    };
    let said = say("\nThe partition table has been altered.");
    let Some(result) = result else {
        return said;
    };
    said.and(say("Calling ioctl() to re-read partition table."))?;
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

/// The report of a new partition of this table.
pub fn added(t: &Table, number: usize, p: &Partition) -> String {
    format!(
        "Created a new partition {number} of type '{}' and of size {}.",
        description(t.scheme, &p.kind),
        bu_part::units::long((p.size * t.sector) as u64)
    )
}

pub fn created(t: &Table) -> String {
    match t.scheme {
        Scheme::Gpt => format!("Created a new GPT disklabel (GUID: {}).\n", t.id),
        Scheme::Dos => format!("Created a new DOS (MBR) disklabel with disk identifier {}.\n", t.id),
        Scheme::Sun => "Created a new Sun disklabel.\n".into(),
        _ => format!("Created a new {} disklabel.\n", t.label().to_uppercase()),
    }
}

/// Whether partition `n` can be changed. What it needs is reported.
pub fn changeable(name: &str, path: &OsStr, table: Option<&Table>, n: usize) -> Result<bool> {
    let why = match table {
        None => "no partition table was found".to_string(),
        // The next logical partition can be made, after the four primary ones.
        Some(t) if n > t.slots.len() + usize::from(t.is_dos()) => {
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
    let sector = sector(f, mode.sector)?;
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
        protect_boot: false,
        no_new_table: false,
        quiet: mode.quiet,
    };
    let mut found = Found::new(f, old.as_ref(), manner)?;
    found.warn(out, None, matches!(plan, Plan::Replace(_)))?;
    if !mode.quiet {
        head(out, path, [bytes, sector], old.as_ref(), View::default())?;
        if let Some(t) = &old {
            identity(out, t)?;
            writeln!(out, "\nOld situation:")?;
            parts(out, path, t, View::default())?;
        }
        writeln!(out)?;
        if terminal {
            if old.is_none() {
                let kind = match plan {
                    Plan::Replace(Some(kind)) => kind.name(),
                    _ => "dos",
                };
                writeln!(out, "sfdisk is going to create a new '{kind}' disk label.\nUse 'label: <name>' before you define a first partition\nto override the default.\n")?;
            }
            writeln!(out, "Type 'help' to get more information.\n")?;
        }
        out.flush()?;
    }
    let mut input = io::stdin().lock();
    let talk = Talk {
        out,
        quiet: mode.quiet,
        terminal,
        found: &mut found,
    };
    let done = script([bytes / sector, sector], old, plan, path, &mut input, talk);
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
        (Some(log), Some((n, old))) => shift::Move::new(path, n, &old, &table, log)?,
        _ => None,
    };
    let held = |f: &File| bu_probe::held(Path::new(OsStr::from_bytes(path)), f, mode.claimed);
    if let Some(carry) = &carry {
        if mode.no_act {
            carry.need_free(held(f))?;
        } else {
            // A table that cannot be written costs nothing, nor does a log.
            table.check(f)?;
            let log = carry.log()?;
            if !mode.quiet {
                carry.show(out, false)?;
                out.flush()?;
            }
            // From here to the end, only the disk itself can stop this. What nobody uses now
            // is claimed until the table is written.
            let _steady = shift::Steady::new()?;
            let mut claims = carry.need_free(held(f))?;
            let gone = match mode.silent {
                true => Vec::new(),
                false => carry.drop_old(&mut claims, f)?,
            };
            let moved = carry.carry(f, log, mode.settle).and_then(|missing| {
                // What the data went over is gone already.
                let mut besides = found.besides(&table);
                let [from, to] = carry.new_place();
                besides.marks.retain(|(at, bytes)| at + bytes.len() as u64 <= from || *at >= to);
                table.save_with(f, &besides).map_err(|e| carry.stranded(&e))?;
                Ok(missing)
            });
            let missing = match moved {
                Ok(missing) => missing,
                Err(e) => {
                    give_back(f, &gone)?;
                    return Err(e);
                }
            };
            let told = announce(&table, f, claims, &gone, mode, out).and_then(|()| out.flush());
            if let Some(missing) = missing {
                let text = format!("--move-data: the data has moved, and the table is written, but {missing}");
                return paint::warn(&text).and(told).map(|()| 1);
            }
            return told.map(|()| 0);
        }
    }
    write(&table, &found.besides(&table), f, mode, out)?;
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
    Replace(Option<Scheme>),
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
    label: Option<Scheme>,
    id: Option<String>,
    first: Option<usize>,
    last: Option<usize>,
    /// How many partitions a GPT has room for.
    length: Option<usize>,
    /// The bytes of the sectors that the script counts.
    unit: Option<usize>,
    /// What partitions are aligned to, in sectors of the disk.
    grain: Option<usize>,
    /// Those that only some tables have.
    more: Headers,
}
impl Header {
    /// Take a header line, or tell that it is unknown. The sectors of the disk have this many
    /// bytes.
    fn take(&mut self, key: &str, v: &str, sector: usize) -> Result<bool> {
        match key {
            "label" => self.label = Some(Scheme::named(v).ok_or_else(invalid)?),
            "label-id" => self.id = Some(v.to_owned()),
            "unit" if v == "sectors" => {}
            "sector-size" => {
                let unit = v.parse().ok().filter(|n: &usize| *n >= 512 && n.is_power_of_two());
                self.unit = Some(unit.ok_or_else(invalid)?);
                if unit != Some(sector) {
                    paint::warn("The script and device sector size differ; the sizes will be recalculated to match the device.")?;
                }
            }
            "grain" => {
                let bytes = decimal(v).and_then(|v| bu_part::units::parse(&v)).ok_or_else(invalid)?;
                let bytes = usize::try_from(bytes).map_err(|_| invalid())?;
                // The dump of a disk with smaller sectors can name less than one of these.
                self.grain = Some((bytes / sector).max(1)).filter(|_| bytes > 0);
            }
            "first-lba" => self.first = Some(sectors(v, sector)?),
            "last-lba" => self.last = Some(sectors(v, sector)?),
            "table-length" => self.length = Some(v.parse().map_err(|_| invalid())?),
            "device" => {}
            "unit" => return Err(invalid()),
            _ => return self.more.take(key, v),
        }
        Ok(true)
    }

    /// What keeps the headers from making a table of N sectors.
    fn refused(&self, [n, sector]: [usize; 2], gpt: bool) -> Option<Vec<&'static str>> {
        let width = |entries: usize| entries.saturating_mul(128).div_ceil(sector);
        if !gpt || n < 2 * width(128) + 4 {
            return None;
        }
        if self.length == Some(0) {
            return Some(vec![NO_HEADERS]);
        }
        // The two copies, each with its header, and the MBR.
        let low = width(self.length.unwrap_or(128)).saturating_add(2);
        let good = |at: Option<usize>| {
            at.is_none_or(|at| (low..=n.saturating_sub(low)).contains(&at))
        };
        let why = match (good(self.first), good(self.last)) {
            (true, true) => return None,
            (false, _) => "First LBA specified by script is out of range.",
            _ => "Last LBA specified by script is out of range.",
        };
        Some(vec![why, NO_HEADERS])
    }

    /// Give a GPT the room and the ends that the headers name.
    fn fit(&self, t: &mut Table) -> Result<()> {
        if let Some(entries) = self.length {
            t.reserve(entries)?;
        }
        t.first = self.first.unwrap_or(t.first);
        t.last = self.last.unwrap_or(t.last);
        Ok(())
    }

    /// Make the table, and report it. `None` means that the headers do not allow it, which
    /// has been told. The first and last sector are for a GPT only.
    fn table(
        &mut self,
        size: [usize; 2],
        other: Scheme,
        quiet: bool,
        out: &mut impl Write,
        found: &mut Found,
    ) -> Result<Option<Table>> {
        let kind = self.label.unwrap_or(other);
        let gpt = kind == Scheme::Gpt;
        if self.unit.is_some_and(|unit| unit != size[1]) {
            for (key, value) in [("first-lba", &mut self.first), ("last-lba", &mut self.last)] {
                if value.take().is_some() && !quiet {
                    writeln!(out, "Ignore \"{key}\" header due to sector size mismatch.")?;
                }
            }
        }
        if let Some(why) = self.refused(size, gpt) {
            give_up(out, &why, quiet)?;
            return Ok(None);
        }
        let mut t = match self.more.table(size[0], kind, size[1]) {
            Ok(t) => t,
            Err(why) => {
                give_up(out, &[&why.to_string(), "Failed to apply script headers, disk label not created"], quiet)?;
                return Ok(None);
            }
        };
        self.grain.into_iter().for_each(|grain| t.align(grain));
        // One that is no identifier leaves the random one, as in the reference.
        let _ = self.id.as_ref().map(|id| t.set_id(&if gpt { id.clone() } else { hexadecimal(id) }));
        if !quiet {
            out.write_all(created(&t).as_bytes())?;
        }
        if gpt {
            if let Err(why) = self.fit(&mut t) {
                let label = "Failed to apply script headers, disk label not created: No space left on device";
                give_up(out, &[&why.to_string(), label], quiet)?;
                return Ok(None);
            }
            if let Some(entries) = self.length.filter(|&n| n < 128 && !quiet) {
                writeln!(out, "The maximal number of partitions is {entries} (default is 128).")?;
            }
        } else if self.length.is_some() {
            give_up(out, &["Failed to apply script headers, disk label not created: Invalid argument"], quiet)?;
            return Ok(None);
        }
        found.label(out, &mut t)?;
        Ok(Some(t))
    }
}

/// Whether no partition can be added, not even a logical one.
fn is_full(t: &Table) -> bool {
    let mut slots = t.slots.iter();
    slots.all(|slot| slot.as_ref().is_some_and(|p| !t.is_outer(p)))
}

/// Run a script. `None` means that it gave up, and that nothing may be
/// written.
///
/// The disk has as many sectors as SIZE says, and of as many bytes.
pub fn script<W: Write>(
    size: [usize; 2],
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
        Plan::Replace(Some(kind)) => kind,
        _ => old.as_ref().map_or(Scheme::Dos, |t| t.scheme),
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
                table = header.table(size, other, quiet, out, found)?;
                if table.is_none() {
                    return Ok(None);
                }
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
        // What to do about a line that says nothing: a user at a terminal can try again.
        let confused = |out: &mut W, path: &[u8], t: Option<&Table>| -> Result<bool> {
            out.flush()?;
            if terminal {
                paint::warn("unsupported command")?;
                return Ok(true);
            }
            paint::warn(&format!("line {count}: unsupported command"))?;
            if !quiet {
                writeln!(out, "\nNew situation:")?;
                if let Some(t) = t {
                    identity(out, t)?;
                    parts(out, path, t, View::default())?;
                }
            }
            give_up(out, &[], quiet).map(|_| false)
        };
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
                if confused(out, path, table.as_ref())? {
                    continue;
                }
                return Ok(None);
            }
            // A table that stays keeps its own label, whatever the headers of
            // a dump say.
            out.flush()?;
            let Ok(known) = header.take(key.trim(), v.trim(), size[1]) else {
                if confused(out, path, table.as_ref().or(old.as_ref()))? {
                    continue;
                }
                return Ok(None);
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
        let unit = header.unit.unwrap_or(size[1]);
        if unit != size[1] {
            // The line may not fit the sectors of the disk, which is told where it is read.
            out.flush()?;
        }
        if replace && table.is_none() {
            // A line that says nothing makes no table either.
            let kind = header.label.unwrap_or(other);
            let mut trial = match header.more.table(size[0], kind, size[1]) {
                Ok(trial) => trial,
                // This is told below too.
                Err(_) => Table::new(size[0], kind, size[1])?,
            };
            // Headers that do not fit are reported below.
            if trial.is_gpt() && unit == size[1] && header.refused(size, true).is_none() {
                let _ = header.fit(&mut trial);
            }
            if matches!(add(&mut trial, slot, None, line, unit), Err(e) if is_invalid(&e)) {
                if confused(out, path, old.as_ref())? {
                    continue;
                }
                return Ok(None);
            }
            table = header.table(size, other, quiet, out, found)?;
            if table.is_none() {
                return Ok(None);
            }
            if !quiet && !terminal {
                out.write_all(&prompt(next, true))?;
            }
        }
        // There is nothing to add to, and no label was asked for.
        let Some(t) = &mut table else {
            let text = format!("Failed to add #{next} partition: Invalid argument");
            return give_up(out, &[&text], quiet);
        };
        let before = (t.slots.clone(), t.records.clone());
        let was = match plan {
            Plan::One(i) => {
                slot = Some(i - 1);
                t.slots.get_mut(i - 1).and_then(Option::take)
            }
            _ => None,
        };
        let changed = was.is_some();
        let i = match add(t, slot, was, line, unit) {
            Ok(Made::Number(i)) => i,
            Ok(Made::No(text, why)) => {
                let end = match plan {
                    Plan::One(_) if text.is_some() => None,
                    Plan::One(_) => Some(format!("Failed to resize partition #{next}.")),
                    _ => Some(format!("Failed to add #{next} partition: {why}")),
                };
                let said: Vec<_> = text.iter().chain(&end).map(String::as_str).collect();
                if !terminal {
                    return give_up(out, &said, quiet);
                }
                out.flush()?;
                said.iter().try_for_each(|text| paint::warn(text))?;
                (t.slots, t.records) = before;
                continue;
            }
            Err(e) if is_invalid(&e) => {
                (t.slots, t.records) = before;
                if confused(out, path, table.as_ref())? {
                    continue;
                }
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        if !changed && !quiet {
            let p = t.slots[i - 1].as_ref().ok_or_else(invalid)?;
            writeln!(out, "{}", added(t, i, p))?;
            if terminal {
                let name = String::from_utf8_lossy(&node(path, i)).into_owned();
                let size = bu_part::units::short((p.size * t.sector) as u64);
                let kind = description(t.scheme, &p.kind);
                writeln!(out, "{name:>12} : {:12} {:12} ({size}) {kind}", p.start, p.last())?;
            }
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

/// The identifier of a DOS table in a script: a hexadecimal number with or without 0x, as
/// dumps of other programs have it. Everywhere else, only 0x makes it one.
fn hexadecimal(id: &str) -> String {
    let digits = id.strip_prefix("0x").or_else(|| id.strip_prefix("0X")).unwrap_or(id);
    let end = digits.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(digits.len());
    let number = u64::from_str_radix(&digits[..end], 16).ok();
    number.map_or_else(|| id.to_owned(), |n| format!("0x{:x}", n & 0xffff_ffff))
}
fn is_invalid(e: &Error) -> bool {
    e.to_string() == invalid().to_string()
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

/// Whether one of these areas, in sectors, overlaps the bytes of a part.
fn hits(areas: &[(usize, usize)], sector: usize, [from, to]: [u64; 2]) -> bool {
    let hit = |&(at, len): &(usize, usize)| from < ((at + len) * sector) as u64 && ((at * sector) as u64) < to;
    areas.iter().any(hit)
}

const NO_FLAG: &[u8] = b"toggle boot flags is supported for MBR or PMBR only";
const IN_USE: &str = "a partition that would go is in use; nothing was changed, and --force deletes it all the same";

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
    let Some((mut f, _)) = (if modify {
        open_disk(
            name,
            path,
            Mode {
                quiet: true,
                ..mode
            },
            false,
            out,
        )?
    } else {
        open(name, path, false)?.map(|f| (f, false))
    }) else {
        return Ok(1);
    };
    let refuse = |parts: &[&[u8]]| -> Result<u8> {
        report(name, &[&[path.as_bytes(), b": "], parts].concat())?;
        Ok(1)
    };
    let table = match modify {
        true => load_grown(&mut f, mode.sector)?,
        false => load(&mut f, mode.sector)?,
    };
    let Some(mut t) = table else {
        if what == "activate" {
            report(name, &[NO_FLAG])?;
            return Ok(1);
        }
        return refuse(&[match what.starts_with("part-") {
            true => b"no partition table found".as_slice(),
            false => b"does not contain a recognized partition table",
        }]);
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
    let mut stale = None;
    let mut claims = None;
    match what {
        "delete" => {
            let Some(mut list) = chosen(name, rest)? else {
                return Ok(1);
            };
            if !(mode.force || mode.unchecked || mode.no_act) {
                let gone = |n| list.is_empty() || list.contains(&n);
                let areas: Vec<_> = t.parts().filter(|(n, _)| gone(*n)).map(|(_, p)| (p.start, p.size)).collect();
                let held = bu_probe::held(Path::new(path), &f, false);
                let used = match &held {
                    Some(held) => held.parts.iter().any(|&part| hits(&areas, t.sector, part)),
                    None => bu_probe::in_use(Path::new(path)).ok().flatten().is_some(),
                };
                if used {
                    return refuse(&[IN_USE.as_bytes()]);
                }
                claims = held.map(|held| (held, areas));
            }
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
        "relocate" if mode.mini && t.is_gpt() => match t.shrink() {
            Ok(old) => stale = Some(old).filter(|_| t.displaced),
            Err(why) => return refuse(&[why.to_string().as_bytes()]),
        },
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
            if t.is_gpt() {
                return protective(name, &mut f, operands, mode, out);
            }
            if !t.is_dos() {
                report(name, &[NO_FLAG])?;
                return Ok(1);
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
                match t.scheme {
                    Scheme::Gpt => paint::warn("Failed to parse your UUID.")?,
                    Scheme::Dos => paint::warn("Incorrect value.")?,
                    _ => {}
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
            let scheme = t.scheme;
            let gpt = t.is_gpt();
            let foreign = !gpt && !t.is_dos();
            let refuse = |text: &str| refuse(&[format!("partition {n}: {text}").as_bytes()]);
            let most = t.slots.len();
            if n > most {
                return refuse(&format!("partition table contains only {most} partitions"));
            }
            if let ("part-type", Some(Ok(kind))) = (what, value.map(|v| kind(scheme, v))) {
                if let Err(e) = t.retype(n - 1, &kind) {
                    paint::warn(&e.to_string())?;
                    return refuse("failed to set partition type");
                }
            }
            if what == "part-attrs" && foreign && t.slots[n - 1].is_some() {
                let Some(value) = value else {
                    let flags = t.flags(n - 1);
                    if !flags.is_empty() {
                        writeln!(out, "{flags}")?
                    }
                    return Ok(0);
                };
                if t.set_flags(n - 1, value).is_err() {
                    return refuse("failed to set partition attributes");
                }
                write(&t, &Besides::default(), &mut f, mode, out)?;
                return Ok(0);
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
                ("part-type", Some(v)) => match kind(scheme, v) {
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
                        writeln!(out, "{}", attribute_text(p.attributes))?;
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
    // The second copy that was at the end would be taken for the table once the first is lost.
    let mut besides = Besides::default();
    besides.marks.extend(stale.map(|at| ((at * t.sector) as u64, b"EFI PART".to_vec())));
    if let Some((mut claims, areas)) = claims {
        t.check(&mut f)?;
        let steady = shift::Steady::new()?;
        // Nobody can mount what goes. While another partition is in use, nobody can have the
        // whole disk, and the kernel drops these before the table is written. It would not
        // read that again. Without a word to the kernel, they stay claimed until then.
        let stays = |[from, end]: [u64; 2]| {
            let at = |n: usize| (n * t.sector) as u64;
            t.parts().any(|(_, p)| {
                at(p.start) == from && (t.is_outer(p) || at(p.start + p.size) == end)
            })
        };
        let goes = |part| hits(&areas, t.sector, part) && !stays(part);
        let gone = match mode.silent {
            true => Vec::new(),
            false => match claims.forget(&f, goes) {
                Ok(gone) => gone,
                Err((_, e)) if e.kind() == io::ErrorKind::ResourceBusy => {
                    return refuse(&[IN_USE.as_bytes()]);
                }
                Err((n, e)) => {
                    let why = bu_diag::file_error(&e);
                    let why = format!("the kernel does not drop partition {n}: {why}; nothing was changed, and --force deletes it all the same");
                    return refuse(&[why.as_bytes()]);
                }
            },
        };
        if let Err(e) = t.save_with(&mut f, &besides) {
            give_back(&f, &gone)?;
            return Err(e);
        }
        drop(steady);
        announce(&t, &f, claims, &gone, mode, out)?;
    } else {
        write(&t, &besides, &mut f, mode, out)?;
    }
    Ok(0)
}

/// List or set the boot flags of the MBR in front of a GPT, for firmware that starts only
/// a disk with one. Nothing else in it changes, and any write of the GPT clears them.
fn protective(
    name: &str,
    f: &mut File,
    operands: &[&OsStr],
    mode: Mode<'_>,
    out: &mut impl Write,
) -> Result<u8> {
    let [path, rest @ ..] = operands else {
        return Err(invalid());
    };
    writeln!(out, "Activation is unsupported for GPT -- entering nested PMBR.")?;
    let mut mbr = [0; 512];
    f.rewind()?;
    f.read_exact(&mut mbr)?;
    let used = |mbr: &[u8], i: usize| (1..=4).contains(&i) && mbr[446 + 16 * (i - 1) + 4] != 0;
    if rest.is_empty() {
        for i in (1..=4).filter(|&i| used(&mbr, i) && mbr[446 + 16 * (i - 1)] == 0x80) {
            out.write_all(&node(path.as_bytes(), i))?;
            writeln!(out)?;
        }
        return Ok(0);
    }
    let list = match rest {
        [only] if *only == "-" => Vec::new(),
        _ => match chosen(name, rest)? {
            Some(list) => list,
            None => return Ok(1),
        },
    };
    if let Some(n) = list.iter().find(|&&n| !used(&mbr, n)) {
        let which = format!(": partition {n}: failed to toggle bootable flag");
        report(name, &[path.as_bytes(), which.as_bytes()])?;
        return Ok(1);
    }
    for i in (1..=4).filter(|&i| used(&mbr, i)).collect::<Vec<_>>() {
        let flag = &mut mbr[446 + 16 * (i - 1)];
        let on = if list.contains(&i) { 0x80 } else { 0 };
        if std::mem::replace(flag, on) != on && !mode.quiet {
            let state = if on == 0 { "disabled" } else { "enabled" };
            writeln!(out, "The bootable flag on partition {i} is {state} now.")?;
        }
    }
    let mut say = |text: &str| match mode.quiet {
        true => Ok(()),
        false => writeln!(out, "{text}"),
    };
    if mode.no_act {
        say("The partition table is unchanged (--no-act).")?;
        return Ok(0);
    }
    f.rewind()?;
    f.write_all(&mbr)?;
    f.sync_all()?;
    say("\nThe partition table has been altered.")?;
    if f.metadata()?.file_type().is_block_device() {
        say("Syncing disks.")?;
    }
    Ok(0)
}

/// The areas that no partition and no boot record of a logical one takes. A record that has
/// only a link to the next one counts too, since the partitions behind it hang on it.
///
/// A partition that stands for the whole disk is one like the others, unless its type says that
/// it is unused, and nothing is found in it.
fn unused(t: &Table, file: &File) -> Result<Vec<(usize, usize)>> {
    let cut = |(at, len): (usize, usize)| {
        let records = t.chain.iter().filter(|&&r| (at..at + len).contains(&r));
        let records = records.map(|&r| (r, r + 1)).collect();
        between(records, at, at + len, t.grain(), |end| end)
    };
    if !t.is_dos() && !t.is_gpt() {
        // A label, and what a machine starts from, are in no partition.
        let least = t.begin().max(t.free_from()).max((1 << 20) / t.sector);
        let mut whole = Vec::new();
        for (i, p) in t.parts().filter(|(_, p)| p.size > 0) {
            let is_unused = matches!(t.scheme, Scheme::Sun | Scheme::Bsd) && p.kind == "0";
            if t.stands_for_all(i - 1, p) && !(is_unused && crate::wipe::probe(file, t, p)?.is_empty()) {
                whole.push((p.start, p.start + p.size));
            }
        }
        let rest = all_gaps(t).into_iter().filter(|(at, len)| at + len > least);
        let rest = rest.flat_map(|(at, len)| between(whole.clone(), at.max(least), at + len, 1, |end| end));
        return Ok(rest.collect());
    }
    Ok(all_gaps(t).into_iter().flat_map(cut).collect())
}

/// --discard-free: tell the disk that nobody needs what lies between the partitions.
/// Whatever makes it doubtful that the table tells all of what is there is refused.
pub fn discard(name: &str, path: &OsStr, mode: Mode<'_>, out: &mut impl Write) -> Result<u8> {
    let refuse = |why: &str| -> Result<u8> {
        report(name, &[path.as_bytes(), b": ", why.as_bytes()])?;
        Ok(1)
    };
    let file = match mode.no_act {
        true => open(name, path, false)?,
        false => open_shared(name, path)?,
    };
    let Some(mut f) = file else { return Ok(1) };
    bu_probe::lock(&f, name, path, mode.lock)?;
    let device = f.metadata()?.file_type().is_block_device();
    if device {
        // The file of a loop device may have changed since the kernel read it. A user
        // without the right to drop that sees what there is.
        let _ = Block::Flush.apply(f.as_fd());
    }
    let table = load(&mut f, mode.sector)?;
    notes(table.as_ref())?;
    let Some(t) = table else {
        return refuse("does not contain a recognized partition table");
    };
    t.validate()?;
    // The boot sector of a file system ends as a DOS table does.
    if let Some(kind) = Found::new(&f, Some(&t), Manner::default())?.first() {
        return refuse(&format!("the disk itself has a {kind} signature, which wipefs(8) can erase"));
    }
    if !t.is_gpt() && t.parts().next().is_none() {
        return refuse("the table has no partitions; blkdiscard(8) discards a whole disk");
    }
    let areas = unused(&t, &f)?;
    // The partitions may be in use, but not the disk as a whole. What nobody uses now is
    // claimed until the end.
    let Some(held) = bu_probe::held(Path::new(path), &f, false) else {
        return refuse("the system does not tell how the disk is in use");
    };
    if held.parts.contains(&bu_probe::WHOLE) {
        return refuse("the disk itself is in use, and not only its partitions");
    }
    let wanted = |part| hits(&areas, t.sector, part);
    if held.parts.iter().any(|&part| wanted(part)) {
        return refuse("a part that the table leaves free is in use");
    }
    // A partition that the table has lost can still be mounted.
    if device {
        let (major, minor) = bu_mount::device(f.metadata()?.rdev());
        let Some(known) = bu_probe::entry::partitions(Path::new("/"), major, minor) else {
            return refuse("the system does not tell which partitions the kernel has of it");
        };
        for (n, [start, size]) in known {
            if wanted([start, start + size]) {
                return refuse(&format!("the kernel has a partition {n} where the table has none"));
            }
        }
    }
    for (at, len) in areas {
        if !mode.quiet {
            writeln!(out, "Discarding region {at}-{}", at + len - 1)?;
            out.flush()?;
        }
        if mode.no_act {
            continue;
        }
        let [at, len] = [at, len].map(|n| (n * t.sector) as u64);
        let done = match device {
            true => bu_sys::storage::clear(&f, bu_sys::storage::Clear::Discard, at, len),
            // ENOTTY
            false => Err(Error::from_raw_os_error(25)),
        };
        if let Err(e) = done {
            paint::warn(&format!("BLKDISCARD ioctl failed: {}", bu_diag::file_error(&e)))?;
            return Ok(1);
        }
    }
    Ok(0)
}

#[cfg(test)]
fn tempfile(name: &str) -> File {
    let path = std::env::temp_dir().join(format!("sfdisk-{name}-{}", std::process::id()));
    let file = File::options().read(true).write(true).create_new(true).open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    file.set_len(64 << 20).unwrap();
    file
}

/// A label whose only partition is the one for the whole disk: with a type, or with a file
/// system in it, nothing is free, and otherwise all behind the label is.
#[test]
fn a_partition_that_is_the_whole_disk_can_be_in_use() {
    for (kind, is_ext2, is_free) in [("0", false, true), ("7", false, false), ("0", true, false)] {
        let mut f = tempfile("whole");
        let mut t = Table::new(131072, Scheme::Bsd, 512).unwrap();
        let c = t.slots[2].as_mut().unwrap();
        (c.kind, c.size) = (kind.into(), 131072);
        t.save(&mut f).unwrap();
        if is_ext2 {
            f.seek(io::SeekFrom::Start(1080)).unwrap();
            f.write_all(&[0x53, 0xef]).unwrap();
        }
        let expected = if is_free { vec![(2048, 129024)] } else { vec![] };
        assert_eq!(unused(&t, &f).unwrap(), expected, "{kind} {is_ext2}");
    }
}

/// The table that a script makes on a disk of this many sectors.
#[cfg(test)]
fn made(sectors: usize, text: &[u8]) -> Table {
    let talk = Talk { out: &mut io::sink(), quiet: true, terminal: false, found: &mut Found::default() };
    let mut text = text;
    let done = script([sectors, 512], None, Plan::Replace(None), b"d", &mut text, talk);
    done.unwrap().and_then(|done| done.table).expect("the script makes a table")
}

/// Tables of every kind, made at random, come back from their dumps: with the same bytes, and
/// for a DOS table, whose boot records can go elsewhere, with the same partitions.
#[test]
fn a_dump_makes_the_same_table_again() {
    use bu_part::foreign::{ROOT, SWAP};
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut random = |most: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 16) as usize % most
    };
    let bytes = |f: &mut File, at: usize, n: usize| {
        let mut b = vec![0; n];
        f.seek(io::SeekFrom::Start(at as u64)).unwrap();
        f.read_exact(&mut b).unwrap();
        b
    };
    for round in 0..200 {
        let kind = Scheme::USUAL[round % 5];
        let sectors = 40960 + random(90000);
        let shape = [1 + random(64), 1 + random(63)];
        let mut t = Table::shaped(sectors, kind, 512, shape).unwrap();
        let in_first = kind == Scheme::Bsd && random(3) == 0;
        if in_first {
            t.put_in_first_sector();
            if random(2) == 0 {
                let whole = Partition { start: 0, size: sectors, kind: "0".into(), boot: false, uuid: Uuid([0; 16]), name: String::new(), attributes: 0, entry: None };
                t.slots[2] = Some(whole);
            }
        } else if kind == Scheme::Bsd && random(3) == 0 {
            t.slots[2] = None;
        }
        if kind == Scheme::Gpt {
            t.pmbr_boot = random(2) == 0;
            if random(3) == 0 {
                t.reserve(1 + random(200)).unwrap();
            }
        }
        if kind == Scheme::Sun && random(2) == 0 {
            t.add_sun_whole();
        }
        if kind == Scheme::Sgi {
            if random(2) == 0 {
                t.add_sgi_info();
            }
            t.own.marks = [0xffff; 2];
        }
        let step = if kind == Scheme::Sun { t.step() } else { 1 };
        let mut at = match kind {
            // The first partition of these can start with the disk.
            Scheme::Sun | Scheme::Bsd if random(2) == 0 => 0,
            Scheme::Sgi => 4096,
            _ => t.free_from().max(64),
        };
        for i in 0..4.min(t.slots.len()) {
            if t.slots[i].is_some() || at > 0 && random(3) == 0 {
                continue;
            }
            at = at.next_multiple_of(step);
            let size = 1 + random(9000);
            if at + size > t.last.min(t.stop() - 1) {
                break;
            }
            let codes: &[&str] = if kind == Scheme::Bsd { &["1", "7", "8"] } else { &["82", "83", "8e"] };
            let code = if kind == Scheme::Gpt { sfdisk_kind(random(3)) } else { codes[random(3)].into() };
            t.slots[i] = Some(Partition {
                start: at,
                size,
                kind: code,
                boot: kind == Scheme::Dos && random(4) == 0,
                uuid: random_uuid(),
                name: if kind == Scheme::Gpt { ["", "one two", "a\"b\\c", "\u{e9}"][random(4)].into() } else { String::new() },
                attributes: match kind {
                    Scheme::Gpt => [0, 1, 5, 1 << 7, (1 << 63) | (1 << 40), 1 << 50][random(6)],
                    Scheme::Sun => [0, 1, 0x10, 0x11][random(4)],
                    _ => 0,
                },
                entry: None,
            });
            at += size + random(3000);
        }
        if kind == Scheme::Sgi && t.slots[1].is_some() {
            [t.own.marks[ROOT], t.own.marks[SWAP]] = [[1, 0xffff], [0xffff, 1], [5, 3]][random(3)];
        }
        if kind == Scheme::Dos && t.slots[3].is_none() && at + 9000 < t.last {
            let part = |kind: &str, start, size| Partition { start, size, kind: kind.into(), boot: false, uuid: Uuid([0; 16]), name: String::new(), attributes: 0, entry: None };
            t.slots[3] = Some(part("5", at, 8000));
            t.add_logical(part("83", at + 100, 1000)).unwrap();
            t.add_logical(part("82", at + 1200, 1 + random(5000))).unwrap();
        }
        let mut f = tempfile("random");
        f.set_len(sectors as u64 * 512).unwrap();
        t.save(&mut f).unwrap_or_else(|e| panic!("{round} {kind:?}: {e}"));
        // What a label says besides, which nobody here changes: names, speeds, and sizes.
        let (sector, places): (usize, &[(usize, usize)]) = match kind {
            Scheme::Sun => (0, &[(0, 128), (176, 188), (420, 432)]),
            Scheme::Sgi => (0, &[(8, 24), (44, 72)]),
            Scheme::Bsd => (usize::from(!in_first), &[(4, 40), (72, 132), (156, 160), (161, 164)]),
            _ => (0, &[]),
        };
        let label = if in_first { 64 } else { 0 };
        let mut m = bytes(&mut f, sector * 512, 512);
        for &(from, to) in places {
            if random(2) == 0 {
                m[label + from..label + to].iter_mut().for_each(|b| *b = random(256) as u8);
            }
        }
        if kind == Scheme::Bsd {
            if !in_first && random(2) == 0 {
                m[138] = m[138].max(8);
            }
            let words = |m: &[u8]| m.chunks_exact(2).fold([0; 2], |all, w| [all[0] ^ w[0], all[1] ^ w[1]]);
            m[label + 136..label + 138].fill(0);
            let sum = words(&m[label..label + 148 + 16 * usize::from(m[label + 138])]);
            m[label + 136..label + 138].copy_from_slice(&sum);
        } else if kind == Scheme::Sun {
            m[510..].fill(0);
            let sum = m.chunks_exact(2).fold([0; 2], |all, w| [all[0] ^ w[0], all[1] ^ w[1]]);
            m[510..].copy_from_slice(&sum);
        } else if kind == Scheme::Sgi {
            m[504..508].fill(0);
            let sum = m.chunks_exact(4).fold(0_u32, |all, w| all.wrapping_add(u32::from_be_bytes(w.try_into().unwrap())));
            m[504..508].copy_from_slice(&sum.wrapping_neg().to_be_bytes());
        }
        f.seek(io::SeekFrom::Start(sector as u64 * 512)).unwrap();
        f.write_all(&m).unwrap();

        let t = load(&mut f, None).unwrap().unwrap();
        t.changeable().unwrap();
        // The sum at the end of an Alpha's sector is made again by whoever writes it.
        let mut text = Vec::new();
        dump(&mut text, &t, b"d", false).unwrap();
        let said = String::from_utf8_lossy(&text).into_owned();
        let new = made(sectors, &text);
        let mut g = tempfile("restored");
        g.set_len(sectors as u64 * 512).unwrap();
        new.save(&mut g).unwrap_or_else(|e| panic!("{e}\n{said}"));
        let back = load(&mut g, None).unwrap().unwrap();
        let mut again = Vec::new();
        dump(&mut again, &back, b"d", false).unwrap();
        assert_eq!(said, String::from_utf8_lossy(&again), "round {round}");
        if kind == Scheme::Dos {
            continue;
        }
        let end = if in_first { 504 } else { 34 * 512 };
        assert!(bytes(&mut f, 0, end) == bytes(&mut g, 0, end), "round {round}: other bytes from\n{said}");
        let tail = (sectors - 60) * 512;
        assert!(bytes(&mut f, tail, 60 * 512) == bytes(&mut g, tail, 60 * 512), "round {round}: another end from\n{said}");
    }
}
#[cfg(test)]
fn sfdisk_kind(i: usize) -> String {
    let all = ["", "S", "U"];
    kind(Scheme::Gpt, all[i]).unwrap()
}
#[cfg(test)]
fn random_uuid() -> Uuid {
    random().unwrap()
}

/// A start that the table cannot keep, or that is the label's, is refused. Those that the system
/// of the table has there itself are taken, and no default is there.
#[test]
fn a_script_keeps_starts_and_the_label() {
    let run = |text: &str| {
        let talk = Talk { out: &mut io::sink(), quiet: true, terminal: false, found: &mut Found::default() };
        let done = script([409600, 512], None, Plan::Replace(None), b"d", &mut text.as_bytes(), talk).unwrap();
        done.map(|done| done.table.unwrap().parts().map(|(i, p)| (i, p.start)).collect::<Vec<_>>())
    };
    for text in [
        "label: sun\nstart=20480,size=100\n",
        "label: bsd\nd1 : start=1,size=100\n",
        "label: bsd\nd2 : start=0,size=100\n",
        "label: bsd\nd1 : start=15,size=100\n",
        "label: sgi\nd1 : start=0,size=100\n",
        "label: gpt\ngeometry: 25/255/63\n,10\n",
        "label: sun\nlabel-bytes: 0x1fc=dead\n,10\n",
    ] {
        assert_eq!(run(text), None, "{text}");
    }
    let all = [
        ("label: sun\n,100\n", vec![(1, 16065)]),
        ("label: sun\ngeometry: 100/4/32\nd1 : start=20480,size=100\n", vec![(1, 20480)]),
        ("label: sun\nd1 : start=0,size=100\n", vec![(1, 0)]),
        ("label: bsd\n,100\n", vec![(1, 16), (3, 0)]),
        ("label: bsd\nd1 : start=0,size=100\n", vec![(1, 0), (3, 0)]),
        ("label: bsd\nd3 : start=0,size=409600\n", vec![(3, 0)]),
        ("label: sgi\n,100\n", vec![(1, 16065)]),
        ("label: sgi\nd9 : start=0,size=4096,type=0\nd11 : start=0,size=401625,type=6\n", vec![(9, 0), (11, 0)]),
    ];
    for (text, expected) in all {
        assert_eq!(run(text), Some(expected), "{text}");
    }
}

/// The layout that `dos.rs` calls a hole: the first record holds only a link.
#[test]
fn a_boot_record_with_only_a_link_is_not_free() {
    let mut t = Table::new(131072, Scheme::Dos, 512).unwrap();
    let part = |kind: &str, start, size| Partition {
        start,
        size,
        kind: kind.into(),
        boot: false,
        uuid: Uuid([0; 16]),
        name: String::new(),
        attributes: 0,
        entry: None,
    };
    t.slots[0] = Some(part("5", 22528, 65536));
    t.slots.push(Some(part("83", 36864, 8192)));
    t.records = vec![22528];
    t.chain = vec![22528, 34816];
    let areas = unused(&t, &tempfile("hole")).unwrap();
    assert!(areas.iter().any(|&(at, len)| at < 34816 && at + len == 34816), "{areas:?}");
    assert!(!areas.iter().any(|&(at, len)| (at..at + len).contains(&34816)), "{areas:?}");
}

/// A dump of a GPT with 256 entries, of which only a later one is in use.
#[test]
fn the_first_partition_can_be_behind_the_usual_entries() {
    let talk = Talk {
        out: &mut io::sink(),
        quiet: true,
        terminal: false,
        found: &mut Found::default(),
    };
    let text = "label: gpt\ntable-length: 256\nd129 : start=2048, size=4096\n";
    let done = script([131072, 512], None, Plan::Replace(None), b"d", &mut text.as_bytes(), talk);
    let t = done.unwrap().unwrap().table.unwrap();
    assert_eq!((t.slots.len(), t.parts().next().unwrap().0), (256, 129));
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
        let done = script([131072, 512], old, plan, b"d", &mut text.as_bytes(), talk);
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
    let done = script([131072, 512], None, plan, b"d", &mut text.as_bytes(), talk);
    let t = done.unwrap().unwrap().table.unwrap();
    assert_eq!(t.slots[1].as_ref().unwrap().start, 43008);
}

/// The dump of a small disk with sectors of 512 bytes, whose grain is one of them.
#[test]
fn a_dump_with_a_grain_below_a_sector_is_restored() {
    let talk = Talk {
        out: &mut io::sink(),
        quiet: true,
        terminal: false,
        found: &mut Found::default(),
    };
    let text = "label: gpt\nfirst-lba: 34\nlast-lba: 8158\ngrain: 512\nsector-size: 512\nd1 : start=2048, size=2048\n";
    let done = script([1024, 4096], None, Plan::Replace(None), b"d", &mut text.as_bytes(), talk);
    let t = done.unwrap().unwrap().table.unwrap();
    let p = t.slots[0].as_ref().unwrap();
    assert_eq!((p.start, p.size, t.grain()), (256, 256, 1));
}
