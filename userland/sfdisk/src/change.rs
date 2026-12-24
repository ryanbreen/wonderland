//! Writing a table: the script on standard input, the options that change one
//! field, and the reports on either side of the write.
use super::*;
use std::{fs::File, io::BufRead};

/// The options that decide how a changed table is written.
#[derive(Clone, Copy, Default)]
pub struct Mode {
    pub quiet: bool,
    pub no_act: bool,
    pub force: bool,
    /// Do not check whether the disk is in use.
    pub unchecked: bool,
    /// Do not tell the kernel about the new table.
    pub silent: bool,
}

/// Open the disk for writing. Without --force or --no-reread, one that is in
/// use is refused.
pub fn open_disk(
    name: &str,
    path: &OsStr,
    mode: Mode,
    checked: bool,
    out: &mut impl Write,
) -> Result<Option<File>> {
    if mode.no_act {
        return open(name, path, false);
    }
    if !checked || mode.unchecked {
        return open_shared(name, path);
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
        writeln!(
            io::stderr(),
            "This disk is currently in use - repartitioning is probably a bad idea.\n\
             Umount all file systems, and swapoff all swap partitions on this disk.\n\
             Use the --no-reread flag to suppress this check.\n"
        )?;
        if !mode.force {
            report(name, &[b"Use the --force flag to overrule all checks."])?;
            return Ok(None);
        }
        return open_shared(name, path);
    }
    let file = open(name, path, true)?;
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
pub fn write(t: &Table, f: &mut File, mode: Mode, out: &mut impl Write) -> Result<()> {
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
    writeln!(
        io::stderr(),
        "Re-reading the partition table failed.: {}",
        bu_diag::file_error(e)
    )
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

/// Run a script, and show the table before and after it.
pub fn from_script(
    f: &mut File,
    old: Option<Table>,
    path: &[u8],
    plan: Plan,
    mode: Mode,
    out: &mut impl Write,
) -> Result<u8> {
    let bytes = bu_probe::size(f)? as usize;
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
    let mut log = Vec::new();
    let table = script(bytes / 512, old, plan, path, io::stdin().lock(), &mut log);
    if !mode.quiet {
        out.write_all(&log)?;
        if table.is_err() {
            writeln!(out)?;
        }
        out.flush()?;
    }
    let table = table?;
    if !mode.quiet {
        writeln!(out, "\nNew situation:")?;
        identity(out, &table)?;
        parts(out, path, &table, View::default())?;
    }
    write(&table, f, mode, out)?;
    Ok(0)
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

pub fn script(
    n: usize,
    old: Option<Table>,
    plan: Plan,
    path: &[u8],
    input: impl BufRead,
    log: &mut Vec<u8>,
) -> Result<Table> {
    let kind = match plan {
        Plan::Replace(Some(gpt)) => gpt,
        _ => old.as_ref().is_some_and(|t| t.gpt),
    };
    let keep = !matches!(plan, Plan::Replace(_)) && old.is_some();
    let mut next = match plan {
        Plan::One(i) => i,
        _ if keep => {
            let last = old.as_ref().and_then(|t| t.parts().last().map(|(i, _)| i));
            last.unwrap_or(0) + 1
        }
        _ => 1,
    };
    let (mut t, mut old) = match old {
        Some(t) if keep => (t, None),
        old => (Table::new(n, kind)?, old),
    };
    let prompt = |next: usize| [node(path, next).as_slice(), b": "].concat();
    let mut total = 0;
    // Whether the script has asked for a new label, and whether it was reported.
    let (mut labeled, mut shown) = (false, keep);
    for line in io::Read::take(input, 65537).split(b'\n') {
        let line = line?;
        total += line.len() + 1;
        if total > 65536 {
            return Err(Error::other("script exceeds 64 KiB"));
        }
        let mut bytes = line.trim_ascii();
        if bytes.is_empty() || bytes.starts_with(b"#") {
            continue;
        }
        let mut slot = None;
        // A dump may be restored to a differently named image. The device
        // prefix has no authority to redirect writes away from the operand.
        let header = bytes.starts_with(b"device:");
        if let Some(rest) = bytes
            .strip_prefix(path)
            .filter(|r| r.contains(&b':'))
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
            .filter(|_| !header)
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
        if let Some((h, v)) = named.split_once(':').filter(|(key, _)| !key.contains('=')) {
            if shown {
                return Err(invalid());
            }
            let v = v.trim();
            match h.trim() {
                "label" => {
                    t = Table::new(
                        n,
                        match v {
                            "gpt" => true,
                            "dos" | "mbr" => false,
                            _ => return Err(invalid()),
                        },
                    )?;
                    labeled = true
                }
                "label-id" => {
                    t.set_id(v)?;
                    labeled = true
                }
                "unit" if v == "sectors" => {}
                "sector-size" if v == "512" => {}
                "grain" if matches!(v, "512" | "1048576" | "1M" | "1MiB") => {}
                "first-lba" => t.first = sectors(v)?,
                "last-lba" => t.last = sectors(v)?,
                "table-length" if v == "128" => {}
                "device" => {}
                "unit" | "sector-size" | "grain" | "table-length" => return Err(invalid()),
                other => {
                    writeln!(io::stderr(), "Unknown script header '{other}' -- ignore.")?;
                    log.extend_from_slice(b">>> ");
                    continue;
                }
            }
            log.extend_from_slice(b">>> Script header accepted.\n");
            continue;
        }
        let line = std::str::from_utf8(bytes).map_err(|_| invalid())?;
        if line == "write" {
            break;
        }
        if line == "quit" {
            log.extend_from_slice(b">>> ");
            return Ok(old.take().unwrap_or(t));
        }
        if !shown {
            log.extend_from_slice(b">>> ");
            log.extend_from_slice(created(&t).as_bytes());
            shown = true;
        }
        log.extend_from_slice(&prompt(next));
        let was = match plan {
            Plan::One(i) => {
                slot = Some(i - 1);
                t.slots.get_mut(i - 1).ok_or_else(invalid)?.take()
            }
            _ => None,
        };
        let changed = was.is_some();
        let i = add(&mut t, slot, was, line)?;
        if changed {
            return t.validate().map(|_| t);
        }
        let p = t.slots[i - 1].as_ref().ok_or_else(invalid)?;
        writeln!(log, "{}", added(t.gpt, i, p))?;
        next = i + 1;
        if matches!(plan, Plan::One(_)) {
            return Ok(t);
        }
    }
    if shown {
        log.extend_from_slice(&prompt(next));
        log.extend_from_slice(b"Done.\n");
    } else {
        log.extend_from_slice(b">>> Done.\n");
        if !labeled {
            // Nothing was asked for, so the table that is there stays.
            return old.take().ok_or_else(invalid);
        }
        log.extend_from_slice(created(&t).as_bytes());
    }
    t.validate()?;
    Ok(t)
}

/// The numbers of the partitions an option names.
fn chosen(name: &str, operands: &[&OsStr]) -> Result<Option<Vec<usize>>> {
    let mut list = Vec::new();
    for arg in operands {
        match arg.to_str().and_then(|s| s.parse().ok()).filter(|&n| n > 0) {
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
    mode: Mode,
    out: &mut impl Write,
) -> Result<u8> {
    let [path, rest @ ..] = operands else {
        report(name, &[b"no disk device specified"])?;
        return Ok(1);
    };
    let modify = match what {
        "delete" => true,
        "activate" | "disk-id" => !rest.is_empty(),
        _ => rest.len() > 1,
    };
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
    let Some(mut t) = Table::load(&mut f)? else {
        return refuse(&[b"does not contain a recognized partition table"]);
    };
    let say = |out: &mut dyn Write, text: String| {
        if mode.quiet {
            return Ok(());
        }
        writeln!(out, "{text}")
    };
    match what {
        "delete" => {
            let Some(list) = chosen(name, rest)? else {
                return Ok(1);
            };
            if list.is_empty() {
                t.slots.fill(None);
            }
            for n in list {
                if t.slots.get_mut(n - 1).and_then(Option::take).is_none() {
                    let which = format!("partition {n}: failed to delete");
                    return refuse(&[which.as_bytes()]);
                }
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
                    writeln!(out, "{}", p.name)?;
                    return Ok(0);
                }
                ("part-label", Some(v)) => {
                    if v.contains('\0') || v.encode_utf16().count() > 36 {
                        return refuse("failed to set partition name");
                    }
                    let before = std::mem::replace(&mut p.name, v.to_owned());
                    say(
                        out,
                        format!("Partition name changed from '{before}' to '{v}'."),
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
