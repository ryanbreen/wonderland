//! Stage all edits in bu-part. A separate confirmation is required for each save.
use bu_part::{Partition, Scheme, Table};
use bu_screen::{Decoder, Input, InputMode, Key, Prompt, Screen, Terminal};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Error, IsTerminal, Result},
    os::unix::ffi::OsStrExt,
    time::Duration,
};

#[derive(Clone, Copy)]
struct Row {
    slot: Option<usize>,
    start: usize,
    size: usize,
}

// Include gaps in disk order, independently of partition numbering.
fn rows(t: &Table) -> Vec<Row> {
    let mut parts: Vec<_> = t.parts().collect();
    parts.sort_by_key(|(_, p)| p.start);
    let mut rows = Vec::new();
    if !t.is_dos() && !t.is_gpt() {
        // The one that is the whole disk overlaps the others.
        rows.extend(parts.iter().map(|(i, p)| Row { slot: Some(i - 1), start: p.start, size: p.size }));
        rows.extend(t.areas().into_iter().map(|(start, size)| Row { slot: None, start, size }));
        rows.sort_by_key(|row| row.start);
        if rows.is_empty() {
            rows.push(Row { slot: None, start: t.first, size: t.last + 1 - t.first });
        }
        return rows;
    }
    let mut next = t.first;
    let gap = |rows: &mut Vec<Row>, start: usize, end: usize| {
        let aligned = start.next_multiple_of(t.grain());
        let start = if aligned < end { aligned } else { start };
        if start < end {
            rows.push(Row {
                slot: None,
                start,
                size: end - start,
            });
        }
    };
    for (slot, p) in parts {
        gap(&mut rows, next, p.start);
        rows.push(Row {
            slot: Some(slot - 1),
            start: p.start,
            size: p.size,
        });
        // Logical partitions follow the extended one that holds them.
        next = next.max(p.start + p.size);
    }
    gap(&mut rows, next, t.last + 1);
    // The free areas of an extended partition stand among the logical ones.
    let free = sfdisk::logical_gaps(t).into_iter();
    rows.extend(free.map(|(start, size)| Row {
        slot: None,
        start,
        size,
    }));
    rows.sort_by_key(|row| row.start);
    rows
}

// A size in bytes, in sectors of SECTOR bytes.
fn sectors(input: &[u8], default: usize, sector: usize) -> Result<usize> {
    let input = input.trim_ascii();
    if input.is_empty() {
        return Ok(default);
    }
    let invalid = || Error::other("invalid size");
    let n = input.iter().take_while(|c| c.is_ascii_digit()).count();
    let suffix = input[n..].to_ascii_uppercase();
    let suffix = suffix.strip_suffix(b"IB").unwrap_or(&suffix);
    let power = match suffix {
        [] | b"B" => 0,
        [c] => {
            b"KMGTPEZY"
                .iter()
                .position(|k| k == c)
                .ok_or_else(invalid)?
                + 1
        }
        _ => return Err(invalid()),
    };
    let bytes = std::str::from_utf8(&input[..n])
        .ok()
        .and_then(|s| s.parse::<u128>().ok())
        .and_then(|v| v.checked_mul(1 << (10 * power)))
        .filter(|&v| v > 0)
        .ok_or_else(invalid)?;
    bytes.div_ceil(sector as u128).try_into().map_err(|_| invalid())
}

// The first slot for a new partition. Those that are the whole disk, or a header, by custom are
// not for others.
fn free_slot(t: &Table) -> Option<usize> {
    let custom: &[usize] = match t.scheme {
        Scheme::Sun => &[2],
        Scheme::Sgi => &[8, 10],
        _ => &[],
    };
    (0..t.slots.len()).find(|i| t.slots[*i].is_none() && !custom.contains(i))
}

// The partitions that a new label of this kind has by custom.
fn begin(t: &mut Table) -> Result<()> {
    if t.scheme == Scheme::Sgi {
        t.add_sgi_info();
    }
    let whole = part(0, 1, "5".into())?;
    if let (Scheme::Sun, Some((start, size))) = (t.scheme, t.usual_place(2, &whole)) {
        t.slots[2] = Some(Partition { start, size, ..whole });
    }
    Ok(())
}

fn part(start: usize, size: usize, kind: String) -> Result<Partition> {
    Ok(Partition {
        start, size, boot: false, kind,
        uuid: bu_part::random()?, name: String::new(), attributes: 0, entry: None,
    })
}

// Validate a staged edit before exposing the new layout to the cursor.
fn replace(t: &mut Table, slot: usize, part: Partition) -> Result<()> {
    let original = t.slots[slot].replace(part);
    if let Err(e) = t.validate() {
        t.slots[slot] = original;
        return Err(e);
    }
    Ok(())
}

struct Ui {
    terminal: Terminal,
    keys: Decoder,
    screen: Option<Screen<io::Stdout>>,
    lines: Vec<Vec<u8>>,
    color: bool,
    read_only: bool,
}

impl Ui {
    fn key(&mut self, status: &[u8]) -> Result<Option<Key>> {
        loop {
            if let Some(screen) = &mut self.screen {
                let (height, width) = self.terminal.size();
                let mut lines = self.lines.clone();
                lines.truncate(height.saturating_sub(1));
                lines.push(status.to_vec());
                for line in &mut lines {
                    line.truncate(width.saturating_sub(1));
                    if self.color && line.first() == Some(&b'>') {
                        let mut marked = b"\x1b[36m".to_vec();
                        marked.extend_from_slice(line);
                        marked.extend_from_slice(b"\x1b[39m");
                        *line = marked;
                    }
                }
                screen.draw(height, width, &lines, false)?;
            }
            match self.keys.read(&mut self.terminal, Duration::MAX)? {
                Input::Key(Key::Byte(3 | 4)) | Input::Eof | Input::Signal(_) => return Ok(None),
                Input::Key(key) => return Ok(Some(key)),
                Input::Suspend => {
                    if let Some(screen) = &mut self.screen {
                        screen.suspend(&self.terminal, false)?;
                    }
                }
                Input::Resize | Input::Timeout => (),
            }
        }
    }

    fn prompt(&mut self, label: &str) -> Result<Option<Vec<u8>>> {
        let mut input = Prompt::default();
        loop {
            let mut status = label.as_bytes().to_vec();
            status.extend_from_slice(input.line());
            let Some(key) = self.key(&status)? else {
                return Err(Error::other("input interrupted"));
            };
            if key == Key::Escape {
                return Ok(None);
            }
            if let Some(bytes) = input.edit(key) {
                return Ok(Some(bytes));
            }
        }
    }

    fn display(&mut self, table: &Table, layout: &[Row], cursor: usize, extra: bool, menu: usize) {
        let mode = if self.read_only { "  [read-only]" } else { "" };
        self.lines = vec![
            format!(
                "cfdisk   {}   {} sectors of {} bytes{mode}",
                table.label(),
                table.sectors,
                table.sector
            )
            .into_bytes(),
            b"   #       Start         End     Sectors  Type".to_vec(),
        ];
        let visible = self.terminal.size().0.saturating_sub(6).max(1);
        for (i, row) in layout
            .iter()
            .enumerate()
            .skip(cursor.saturating_sub(visible - 1))
            .take(visible)
        {
            let (slot, boot, kind) = match row.slot {
                None => (String::new(), ' ', "Free space"),
                Some(s) => {
                    let p = table.slots[s].as_ref().unwrap();
                    (
                        (s + 1).to_string(),
                        if p.boot || table.flags(s) == "boot" { '*' } else { ' ' },
                        p.kind.as_str(),
                    )
                }
            };
            let marker = if i == cursor { '>' } else { ' ' };
            self.lines.push(
                format!(
                    "{marker}{slot:>3}{boot}{:>11}{:>12}{:>12}  {kind}",
                    row.start,
                    row.start + row.size - 1,
                    row.size
                )
                .into_bytes(),
            );
        }
        if extra {
            let mut detail = match table.id.is_empty() {
                true => format!("Heads {}  Sectors of a track {}", table.own.shape[1], table.own.shape[2]),
                false => format!("Disk ID {}", table.id),
            };
            if let Some(s) = layout[cursor].slot {
                let p = table.slots[s].as_ref().unwrap();
                if table.is_gpt() {
                    detail = format!("{}  Name {:?}  Flags {:#x}", p.uuid, p.name, p.attributes);
                } else if !table.is_dos() {
                    detail = format!("{}  Flags {:?}", sfdisk::description(table.scheme, &p.kind), table.flags(s));
                }
            }
            self.lines.push(detail.into_bytes());
        }
        let mut bar = String::new();
        for (i, (_, title)) in MENU.iter().enumerate() {
            if i == menu {
                bar.push_str(&format!("[{title}]"));
            } else {
                bar.push_str(&format!(" {title} "));
            }
        }
        self.lines.push(bar.into_bytes());
    }

    fn edit(
        &mut self,
        key: u8,
        row: Row,
        table: &mut Table,
        file: &mut File,
    ) -> Result<&'static str> {
        if matches!(key, b'n' | b'b' | b'd' | b'r' | b't' | b's') {
            table.changeable()?;
        }
        match key {
            b'n' if row.slot.is_none() => {
                let logical = table.extended().is_some_and(|(_, p)| (p.start..=p.last()).contains(&row.start));
                let slot = free_slot(table).filter(|_| !logical);
                if !logical && slot.is_none() {
                    return Err(Error::other("no free partition slots"));
                }
                if let Some(input) = self.prompt(&format!("Partition size [{} bytes]: ", row.size * table.sector))? {
                    let size = sectors(&input, row.size, table.sector)?;
                    if size > row.size {
                        return Err(Error::other("partition exceeds free space"));
                    }
                    let kind = match table.scheme {
                        Scheme::Dos | Scheme::Gpt => sfdisk::kind(table.scheme, "L")?,
                        _ => table.usual_kind(slot.unwrap_or(0)).into(),
                    };
                    let part = part(row.start, size, kind)?;
                    match slot {
                        Some(slot) => replace(table, slot, part)?,
                        None => { table.add_logical(part)?; }
                    }
                }
            }
            b'b' | b'd' | b'r' | b't' => {
                let Some(slot) = row.slot else { return Ok("Select a partition first") };
                let mut part = table.slots[slot].clone().unwrap();
                match key {
                    b'd' => {
                        table.remove(slot);
                        return Ok("Deleted in memory");
                    }
                    b'b' if table.scheme == Scheme::Sgi => {
                        table.set_flags(slot, "boot")?;
                        return Ok("IRIX starts from this partition now");
                    }
                    b'b' if !table.is_dos() => return Ok("Boot flags require a DOS label"),
                    b'b' => part.boot = !part.boot,
                    b'r' => {
                        if let Some(input) = self.prompt(&format!("New size [{} bytes]: ", part.size * table.sector))? {
                            part.size = sectors(&input, part.size, table.sector)?;
                        }
                    }
                    _ => if let Some(input) = self.prompt("Type (linux, swap, uefi, lvm, raid, or code): ")? {
                        let code = std::str::from_utf8(input.trim_ascii()).map_err(|_| Error::other("invalid type"))?;
                        if !code.is_empty() {
                            part.kind = sfdisk::kind(table.scheme, code)?;
                        }
                    },
                }
                replace(table, slot, part)?;
            }
            b's' => { table.reorder(); }
            b'u' => if let Some(name) = self.prompt("New script file: ")? {
                super::dump(table, OsStr::from_bytes(&name))?;
                return Ok("Script saved");
            },
            b'W' => {
                if self.read_only {
                    return Err(Error::other("read-only"));
                }
                if self.prompt("Write the table? Type yes to confirm: ")?.as_deref() == Some(b"yes") {
                    table.save(file)?;
                    if matches!(bu_probe::reread(file)?, Some(Err(_))) {
                        return Ok("Partition table written, but the kernel still uses the old one");
                    }
                    return Ok("Partition table written");
                }
                return Ok("Write canceled");
            }
            b'h' | b'?' => return Ok("n new, d delete, t type, r resize, b boot, s sort, u dump, x details, W write, and q quit"),
            _ => return Ok("Use h for help"),
        }
        Ok("")
    }
}

const MENU: &[(u8, &str)] = &[
    (b'n', "New"),
    (b'd', "Delete"),
    (b'r', "Resize"),
    (b't', "Type"),
    (b'b', "Boot"),
    (b's', "Sort"),
    (b'u', "Dump"),
    (b'x', "Extra"),
    (b'W', "Write"),
    (b'h', "Help"),
    (b'q', "Quit"),
];

pub(super) fn run(
    file: &mut File,
    table: Option<Table>,
    [sectors, sector]: [usize; 2],
    read_only: bool,
    color: bool,
) -> Result<()> {
    let interactive = io::stdin().is_terminal() && io::stdout().is_terminal();
    let (terminal, screen) = if interactive {
        let tty = Terminal::open_in(InputMode::Cbreak)?;
        let mut screen = Screen::new(io::stdout(), color)?;
        screen.bracketed_paste(true)?;
        (tty, Some(screen))
    } else {
        (
            Terminal::open_input(InputMode::Line { catch_term: true })?,
            None,
        )
    };
    let mut ui = Ui {
        terminal,
        screen,
        color,
        read_only,
        keys: Decoder::whole(),
        lines: Vec::new(),
    };
    let mut table = match table {
        Some(t) => t,
        None => {
            for held in bu_probe::probe(file)?.iter().filter(|s| !s.partition) {
                let note = format!("The disk already has a signature: {}.", held.kind);
                ui.lines.push(note.into_bytes());
            }
            ui.lines
                .push(b"Choose a label for the new partition table.".to_vec());
            let Some(label) = ui.prompt("Label (gpt, dos, sgi, or sun, q quits): ")? else {
                return Ok(());
            };
            let kind = match label.to_ascii_lowercase().as_slice() {
                b"g" | b"gpt" | b"" => Scheme::Gpt,
                b"d" | b"dos" | b"mbr" => Scheme::Dos,
                b"sgi" => Scheme::Sgi,
                b"sun" => Scheme::Sun,
                b"q" => return Ok(()),
                _ => return Err(Error::other("unknown label")),
            };
            let mut table = Table::new(sectors, kind, sector)?;
            begin(&mut table)?;
            table
        }
    };
    let mut cursor = 0;
    let mut menu = 0;
    let mut extra = false;
    let mut status = String::new();
    loop {
        let layout = rows(&table);
        cursor = cursor.min(layout.len() - 1);
        if interactive {
            ui.display(&table, &layout, cursor, extra, menu);
        }
        let Some(input) = ui.key(status.as_bytes())? else {
            return Ok(());
        };
        let action = match input {
            Key::Byte(b'W') => b'W',
            Key::Byte(c) => c.to_ascii_lowercase(),
            Key::Enter => MENU[menu].0,
            Key::Up => {
                cursor = cursor.saturating_sub(1);
                continue;
            }
            Key::Down => {
                cursor += 1;
                continue;
            }
            Key::Left => {
                menu = (menu + MENU.len() - 1) % MENU.len();
                continue;
            }
            Key::Right => {
                menu = (menu + 1) % MENU.len();
                continue;
            }
            _ => continue,
        };
        match action {
            b'q' => return Ok(()),
            b'x' => extra = !extra,
            _ => {
                status = match ui.edit(action, layout[cursor], &mut table, file) {
                    Ok(message) => message.into(),
                    Err(e) if interactive && action != b'W' => bu_diag::file_error(&e),
                    Err(e) => return Err(e),
                }
            }
        }
    }
}
