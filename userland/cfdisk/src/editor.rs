//! Stage all edits in bu-part. A separate confirmation is required for each save.
use bu_part::{Partition, Scheme, Table};
use bu_screen::{Decoder, Input, InputMode, Key, Prompt, Screen, Terminal};
use sfdisk::{change, wipe::Found, View};
use std::{
    collections::HashSet,
    ffi::OsStr,
    fs::File,
    io::{self, Error, IsTerminal, Result, Write},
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
    let mut rows = areas(t);
    if rows.is_empty() {
        rows.push(Row { slot: None, start: t.first, size: t.last + 1 - t.first });
    }
    rows
}

fn areas(t: &Table) -> Vec<Row> {
    let mut parts: Vec<_> = t.parts().collect();
    parts.sort_by_key(|(_, p)| p.start);
    let mut rows = Vec::new();
    if !t.is_dos() && !t.is_gpt() {
        // The one that is the whole disk overlaps the others.
        rows.extend(parts.iter().map(|(i, p)| Row { slot: Some(i - 1), start: p.start, size: p.size }));
        rows.extend(t.areas().into_iter().map(|(start, size)| Row { slot: None, start, size }));
        rows.sort_by_key(|row| row.start);
        return rows;
    }
    let mut next = t.first;
    // What is too small for a partition that begins in line with the others is not shown.
    let gap = |rows: &mut Vec<Row>, start: usize, end: usize| {
        let start = start.next_multiple_of(t.grain());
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
    path: Vec<u8>,
}

const SMALL: &str = "The screen is too small";

/// What a list shows on a screen of this size, and how many names have a place there. It takes
/// that place from the lines above it. `None` is for a screen on which the name that Enter takes
/// would not be there, or look like another one.
fn list(above: &[Vec<u8>], title: &str, names: &[String], at: usize, (height, width): (usize, usize)) -> Option<(Vec<Vec<u8>>, usize)> {
    // The last line is for the keys.
    let body = height.saturating_sub(1);
    let room = names.len().min(10).max(body.saturating_sub(above.len() + 2)).min(body.saturating_sub(2));
    let cut = |name: &String| name.as_bytes()[..name.len().min(width.saturating_sub(5))].to_vec();
    let cuts: HashSet<_> = names.iter().map(cut).collect();
    let whole: HashSet<_> = names.iter().collect();
    if room == 0 || cuts.len() < whole.len() {
        return None;
    }
    let mut lines = above[..above.len().min(body - 2 - room)].to_vec();
    lines.extend([title.as_bytes().to_vec(), Vec::new()]);
    let top = at.saturating_sub(room / 2).min(names.len().saturating_sub(room));
    for (i, name) in names.iter().enumerate().skip(top).take(room) {
        lines.push(format!("{} {name}", if i == at { ">> " } else { "   " }).into_bytes());
    }
    Some((lines, room))
}

enum Heard {
    Key(Key),
    /// The screen has another size, and what is on it has to fit that.
    Resize,
    End,
}

impl Ui {
    fn key(&mut self, status: &[u8]) -> Result<Option<Key>> {
        loop {
            match self.hear(status)? {
                Heard::Key(key) => return Ok(Some(key)),
                Heard::Resize => {}
                Heard::End => return Ok(None),
            }
        }
    }

    fn hear(&mut self, status: &[u8]) -> Result<Heard> {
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
                Input::Key(Key::Byte(3 | 4)) | Input::Eof | Input::Signal(_) => return Ok(Heard::End),
                Input::Key(key) => return Ok(Heard::Key(key)),
                Input::Suspend => {
                    if let Some(screen) = &mut self.screen {
                        screen.suspend(&self.terminal, false)?;
                    }
                }
                Input::Resize => return Ok(Heard::Resize),
                Input::Timeout => (),
            }
        }
    }

    fn prompt(&mut self, label: &str) -> Result<Option<Vec<u8>>> {
        let mut input = Prompt::default();
        loop {
            let mut status = label.as_bytes().to_vec();
            status.extend_from_slice(input.line());
            let Some(key) = self.key(&status)? else {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "input interrupted"));
            };
            if key == Key::Escape {
                return Ok(None);
            }
            if let Some(bytes) = input.edit(key) {
                return Ok(Some(bytes));
            }
        }
    }

    /// Choose a line of a list with the arrows, or with its first letter. `None` is for Escape, and for q.
    fn pick(&mut self, title: &str, names: &[String], mut at: usize) -> Result<Option<usize>> {
        let above = self.lines.clone();
        let chosen = loop {
            let shown = list(&above, title, names, at, self.terminal.size());
            let fits = shown.is_some();
            let (lines, room) = shown.unwrap_or_default();
            self.lines = lines;
            let keys = match fits {
                true => "Up, Down, or a letter to choose, Enter to take it, and Escape to go back",
                false => SMALL,
            };
            let key = match self.hear(keys.as_bytes())? {
                Heard::Key(key) => key,
                Heard::Resize => continue,
                Heard::End => return Err(io::Error::new(io::ErrorKind::Interrupted, "input interrupted")),
            };
            match key {
                Key::Escape | Key::Byte(b'q') if !fits => break None,
                _ if !fits => {}
                Key::Up => at = at.saturating_sub(1),
                Key::Down => at = (at + 1).min(names.len() - 1),
                Key::PageUp => at = at.saturating_sub(room),
                Key::PageDown => at = (at + room).min(names.len() - 1),
                Key::Home => at = 0,
                Key::End => at = names.len() - 1,
                Key::Enter => break Some(at),
                Key::Escape => break None,
                Key::Byte(b) => {
                    let begins = |i: &usize| names[*i].as_bytes().first().is_some_and(|c| c.eq_ignore_ascii_case(&b));
                    match (1..=names.len()).map(|by| (at + by) % names.len()).find(begins) {
                        Some(next) => at = next,
                        None if b == b'q' => break None,
                        None => {}
                    }
                }
                _ => {}
            }
        };
        self.lines = above;
        Ok(chosen)
    }

    /// The type for a partition: a line of a list, or what is typed where there is no screen.
    fn kind(&mut self, table: &Table, now: &str) -> Result<Option<String>> {
        if self.screen.is_some() {
            let (names, at) = kinds(table.scheme, now);
            let (codes, names): (Vec<_>, Vec<_>) = names.into_iter().unzip();
            return Ok(self.pick("The type of the partition:", &names, at)?.map(|at| codes[at].clone()));
        }
        let Some(input) = self.prompt("Type (linux, swap, uefi, lvm, raid, or code): ")? else { return Ok(None) };
        let code = std::str::from_utf8(input.trim_ascii()).map_err(|_| Error::other("invalid type"))?;
        if code.is_empty() {
            return Ok(None);
        }
        sfdisk::kind(table.scheme, code).map(Some)
    }

    fn display(&mut self, table: &Table, layout: &[Row], cursor: usize, extra: bool, (menu, chosen): (&[&Entry], usize)) -> Result<()> {
        let mode = if self.read_only { "  [read-only]" } else { "" };
        let bytes = table.sectors * table.sector;
        let mut head = [b"Disk: ", self.path.as_slice(), mode.as_bytes()].concat();
        head.extend(format!("\nSize: {}, {bytes} bytes, {} sectors", sfdisk::human(bytes, true), table.sectors).bytes());
        head.extend(format!("\nLabel: {}", table.label()).bytes());
        if !table.id.is_empty() {
            head.extend(format!(", identifier: {}", table.id).bytes());
        }
        self.lines = head.split(|b| *b == b'\n').map(<[u8]>::to_vec).collect();
        self.lines.push(Vec::new());
        // A low screen has the partitions rather than what is above them.
        self.lines.truncate(self.terminal.size().0.saturating_sub(6));
        let visible = self.terminal.size().0.saturating_sub(self.lines.len() + 5).max(1);
        // The columns of the list that fdisk shows, with the free areas among the partitions.
        let columns = sfdisk::columns(table, View::default())?;
        let mut cells = vec![columns.iter().map(|c| c.as_bytes().to_vec()).collect::<Vec<_>>()];
        for row in layout.iter().skip(cursor.saturating_sub(visible - 1)).take(visible) {
            let (slot, part) = match row.slot.and_then(|s| Some((s + 1, table.slots[s].clone()?))) {
                Some(found) => found,
                None => (0, part(row.start, row.size, String::new())?),
            };
            let cell = |c: &&str| match *c {
                "Device" if slot == 0 => b"Free space".to_vec(),
                "Device" | "Start" | "End" | "Sectors" | "Size" => sfdisk::cell(table, &self.path, slot, &part, c, View::default()),
                _ if slot == 0 => Vec::new(),
                _ => sfdisk::cell(table, &self.path, slot, &part, c, View::default()),
            };
            cells.push(columns.iter().map(cell).collect());
        }
        let first = cursor.saturating_sub(visible - 1);
        for (i, row) in cells.iter().enumerate() {
            let mut line = if i > 0 && first + i - 1 == cursor { b">> ".to_vec() } else { b"   ".to_vec() };
            for (at, (cell, name)) in row.iter().zip(&columns).enumerate() {
                let width = cells.iter().map(|row| row[at].len()).max().unwrap_or(0);
                let blank = vec![b' '; width - cell.len()];
                line.push(b' ');
                match matches!(*name, "Device" | "Type" | "Name" | "Attrs" | "Flags") {
                    true => line.extend([cell.as_slice(), &blank].concat()),
                    false => line.extend([&blank, cell.as_slice()].concat()),
                }
            }
            self.lines.push(line.trim_ascii_end().to_vec());
        }
        if extra {
            let mut detail = match table.id.is_empty() {
                true => format!("Heads {}  Sectors of a track {}", table.own.shape[1], table.own.shape[2]),
                false => String::new(),
            };
            if let Some(p) = layout[cursor].slot.and_then(|s| table.slots[s].as_ref()) {
                if table.is_gpt() {
                    detail = format!("Type {}  UUID {}  Name {:?}  Flags {:#x}", p.kind, p.uuid, p.name, p.attributes);
                } else if table.is_dos() {
                    detail = format!("Cylinder, head, and sector {} to {}", p.positions()[0], p.positions()[1]);
                }
            }
            self.lines.push(detail.into_bytes());
        }
        self.lines.push(Vec::new());
        let mut bar = String::new();
        for (i, (_, title, _)) in menu.iter().enumerate() {
            if i == chosen {
                bar.push_str(&format!("[{title}]"));
            } else {
                bar.push_str(&format!(" {title} "));
            }
        }
        self.lines.push(bar.into_bytes());
        Ok(())
    }

    /// The label for a disk that has none, or the table that a script makes. `None` quits.
    fn begin(&mut self, [sectors, sector]: [usize; 2]) -> Result<Option<Table>> {
        let label = match self.screen.is_some() {
            true => {
                let names = LABELS.map(|(name, what)| format!("{name:<7}{what}"));
                self.pick("The kind of table to make:", &names, 0)?.map(|at| LABELS[at].0.as_bytes().to_vec())
            }
            false => self.prompt("Label (gpt, dos, sgi, or sun, L loads a script, q quits): ")?,
        };
        let Some(label) = label else {
            return Ok(None);
        };
        let kind = match label.to_ascii_lowercase().as_slice() {
            b"g" | b"gpt" | b"" => Scheme::Gpt,
            b"d" | b"dos" | b"mbr" => Scheme::Dos,
            b"sgi" => Scheme::Sgi,
            b"sun" => Scheme::Sun,
            b"q" => return Ok(None),
            b"l" | b"load" => {
                let name = self.prompt("Script file: ")?.unwrap_or_default();
                let file = File::open(OsStr::from_bytes(&name))?;
                let talk = change::Talk {
                    out: &mut io::sink(),
                    quiet: true,
                    terminal: false,
                    found: &mut Found::default(),
                };
                let mut script = io::BufReader::new(file);
                let plan = change::Plan::Replace(None);
                let done = change::script([sectors, sector], None, plan, &self.path, &mut script, talk)?;
                let table = done.and_then(|done| done.table);
                return table.map(Some).ok_or_else(|| Error::other("the script makes no partition table"));
            }
            _ => return Err(Error::other("unknown label")),
        };
        let mut table = Table::new(sectors, kind, sector)?;
        begin(&mut table)?;
        Ok(Some(table))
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
                    _ => if let Some(kind) = self.kind(table, &part.kind)? { part.kind = kind; },
                }
                replace(table, slot, part)?;
            }
            b's' => { table.reorder(); }
            b'u' => if let Some(name) = self.prompt("New script file: ")? {
                let mut script = Vec::new();
                sfdisk::dump(&mut script, table, &self.path, false)?;
                File::create_new(OsStr::from_bytes(&name))?.write_all(&script)?;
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
            b'h' | b'?' => {
                self.lines = vec![b"The keys of cfdisk".to_vec(), Vec::new()];
                let menu = MENU.iter().map(|(key, _, what)| (char::from(*key).to_string(), *what));
                let moves = [("Up, Down", "Go to another line"), ("Left, Right", "Go to another word of the menu"), ("Enter", "Do what that word says"), ("Escape", "Go back from a question")];
                for (key, what) in moves.map(|(key, what)| (key.into(), what)).into_iter().chain(menu) {
                    self.lines.push(format!("  {key:<12} {what}").into_bytes());
                }
                self.lines.extend([Vec::new(), b"Nothing changes on the disk before W and yes.".to_vec()]);
                self.key(b"Press a key to go back")?;
            }
            b'n' => return Ok("Select free space for a new partition"),
            _ => return Ok("Use h for help"),
        }
        Ok("")
    }
}

/// The types for a partition and what the list says of them, and which one it has now. One that
/// has no name here comes first, by its number or its GUID.
fn kinds(scheme: Scheme, now: &str) -> (Vec<(String, String)>, usize) {
    let all = bu_part::types::table(scheme).iter().map(|(code, name)| {
        let shown = match scheme {
            Scheme::Gpt => (*name).to_string(),
            _ => format!("{name}  ({code})"),
        };
        ((*code).to_string(), shown)
    });
    let mut all: Vec<_> = all.collect();
    let at = all.iter().position(|(code, _)| code.eq_ignore_ascii_case(now)).unwrap_or_else(|| {
        all.insert(0, (now.to_string(), format!("{now}  (the type now)")));
        0
    });
    (all, at)
}

/// What a new table can be.
const LABELS: [(&str, &str); 5] = [
    ("gpt", "for a computer with UEFI, and for a large disk"),
    ("dos", "for an older computer, with an MBR"),
    ("sgi", "for an SGI workstation"),
    ("sun", "for a Sun workstation"),
    ("load", "a script that sfdisk wrote"),
];

/// A key, its word in the menu, and what it does.
type Entry = (u8, &'static str, &'static str);

/// The words that mean something for a row.
fn menu(table: &Table, row: Row) -> Vec<&'static Entry> {
    let fits = |key: u8| match key {
        b'n' => row.slot.is_none(),
        b'd' | b'r' | b't' => row.slot.is_some(),
        b'b' => row.slot.is_some() && (table.is_dos() || table.scheme == Scheme::Sgi),
        _ => true,
    };
    MENU.iter().filter(|entry| fits(entry.0)).collect()
}

const MENU: &[Entry] = &[
    (b'n', "New", "Make a partition in this free space"),
    (b'd', "Delete", "Delete this partition"),
    (b'r', "Resize", "Give this partition another size"),
    (b't', "Type", "Change the type of this partition"),
    (b'b', "Boot", "Set or clear the boot flag of this partition"),
    (b's', "Sort", "Number the partitions in the order of their places"),
    (b'u', "Dump", "Save the table as a script for sfdisk"),
    (b'x', "Extra", "Show or hide more about this partition"),
    (b'W', "Write", "Write the table to the disk"),
    (b'h', "Help", "Show the keys"),
    (b'q', "Quit", "Leave without another write"),
];

pub(super) fn run(
    file: &mut File,
    path: &OsStr,
    table: Option<Table>,
    [sectors, sector]: [usize; 2],
    read_only: bool,
    color: bool,
) -> Result<()> {
    let interactive = io::stdin().is_terminal() && io::stdout().is_terminal();
    let (terminal, screen) = if interactive {
        let tty = Terminal::open_in(InputMode::Cbreak)?.with_unsaved()?;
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
        path: path.as_bytes().to_vec(),
    };
    let mut table = match table {
        Some(t) => t,
        None => {
            for held in bu_probe::probe(file)?.iter().filter(|s| !s.partition) {
                let note = format!("The disk already has a signature: {}.", held.kind);
                ui.lines.push(note.into_bytes());
            }
            ui.lines
                .push(b"The disk has no partition table. Nothing is written before you say so.".to_vec());
            let notes = ui.lines.len();
            loop {
                match ui.begin([sectors, sector]) {
                    Ok(Some(table)) => break table,
                    Ok(None) => return Ok(()),
                    Err(e) if interactive && e.kind() != io::ErrorKind::Interrupted => {
                        ui.lines.truncate(notes);
                        ui.lines.push(bu_diag::file_error(&e).into_bytes());
                    }
                    Err(e) => return Err(e),
                }
            }
        }
    };
    let mut cursor = 0;
    let mut chosen = MENU[0].0;
    let mut extra = false;
    let mut status = String::new();
    loop {
        let layout = rows(&table);
        cursor = cursor.min(layout.len() - 1);
        let menu = if interactive { menu(&table, layout[cursor]) } else { MENU.iter().collect() };
        let at = menu.iter().position(|entry| entry.0 == chosen).unwrap_or(0);
        if interactive {
            ui.display(&table, &layout, cursor, extra, (&menu, at))?;
        }
        let hint = if status.is_empty() { menu[at].2 } else { &status };
        // The names of the columns, a partition, and this line.
        let small = interactive && ui.terminal.size().0 < 3;
        let hint = if small { SMALL } else { hint };
        let input = match ui.hear(hint.as_bytes())? {
            Heard::Key(input) => input,
            Heard::Resize => continue,
            Heard::End => return Ok(()),
        };
        if small && input != Key::Byte(b'q') {
            continue;
        }
        status.clear();
        let action = match input {
            Key::Byte(b'W') => b'W',
            Key::Byte(c) => c.to_ascii_lowercase(),
            Key::Enter => menu[at].0,
            Key::Up => {
                cursor = cursor.saturating_sub(1);
                continue;
            }
            Key::Down => {
                cursor += 1;
                continue;
            }
            Key::Left => {
                chosen = menu[(at + menu.len() - 1) % menu.len()].0;
                continue;
            }
            Key::Right => {
                chosen = menu[(at + 1) % menu.len()].0;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_seen_can_be_chosen() {
        let above = vec![b"above".to_vec(); 30];
        for scheme in [Scheme::Gpt, Scheme::Dos, Scheme::Sun, Scheme::Sgi] {
            let names: Vec<_> = kinds(scheme, "").0.into_iter().map(|(_, name)| name).collect();
            for (height, width) in [(24, 80), (10, 80), (4, 80), (50, 132), (200, 80)] {
                for at in 0..names.len() {
                    let (lines, _) = list(&above, "Types:", &names, at, (height, width)).unwrap();
                    assert!(lines.len() < height, "{height}");
                    let chosen = format!(">>  {}", names[at]).into_bytes();
                    assert_eq!(lines.iter().filter(|line| **line == chosen).count(), 1);
                }
            }
            for size in [(3, 80), (24, 8), (1, 1), (0, 0)] {
                assert!(list(&above, "Types:", &names, 0, size).is_none(), "{size:?}");
            }
        }
        // The first words are enough for what a label can be.
        let labels = LABELS.map(|(name, what)| format!("{name:<7}{what}"));
        assert!(list(&[], "", &labels, 4, (12, 20)).is_some());
    }

    #[test]
    fn a_type_without_a_name_stays() {
        let own = "01234567-89AB-CDEF-0123-456789ABCDEF";
        for (scheme, now) in [(Scheme::Gpt, own), (Scheme::Dos, "f7")] {
            let (names, at) = kinds(scheme, now);
            assert_eq!((&names[at].0[..], names[at].1.contains(now)), (now, true));
        }
        let (names, at) = kinds(Scheme::Dos, "83");
        assert_eq!(names[at].0, "83");
        assert_eq!(names.len(), bu_part::types::table(Scheme::Dos).len());
    }
}
