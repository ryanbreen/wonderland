//! The commands, and the disk that they work on.
use crate::{
    disk::{self, Disk, Label},
    help, kind,
    place::{place, Grain, Old, Refused, Room, Span},
    rescue,
    room::{resized, room},
    show::{self, plain, Form, Systems},
    talk::{Answer, Result, Stop, Talk, Word},
    unit::{self, Place, Unit, Wrong},
    words,
};
use bu_part::{Partition, Table};
use bu_uuid::Uuid;
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    path::PathBuf,
};

/// What the starts and the ends of partitions are aligned to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Align {
    None,
    Cylinder,
    Minimal,
    Optimal,
}
impl Align {
    pub fn read(word: &OsStr) -> std::result::Result<Self, String> {
        let name = bu_choice::choose("--align", word, &[&["none"], &["cylinder"], &["minimal"], &["optimal"]])?;
        Ok(match name {
            "none" => Self::None,
            "cylinder" => Self::Cylinder,
            "minimal" => Self::Minimal,
            _ => Self::Optimal,
        })
    }
    fn grain(self, disk: &Disk, table: &Table, logical: bool) -> Grain {
        match self {
            Self::Cylinder if !table.gpt => {
                let track = disk.shape.track;
                let outer = table.extended().filter(|_| logical);
                let least = outer.map_or(0, |(_, p)| p.start as u64 + 2 * track);
                Grain { offset: 0, size: disk.shape.cylinder(), old: Some(Old { track, least, logical }) }
            }
            // A GPT knows no cylinders.
            Self::None | Self::Cylinder => Grain::NONE,
            Self::Minimal => disk.least,
            Self::Optimal => disk.best,
        }
    }
}

const NUMBER: &str = "Partition number?";
const ON: [&str; 2] = ["on", "off"];

pub struct Session {
    pub talk: Talk,
    align: Align,
    form: Form,
    unit: Unit,
    disk: Option<Disk>,
    /// The table as it was read, or as it was written since.
    label: Option<Label>,
    systems: Systems,
    /// Whether a disk of the system has a new table.
    changed: bool,
}

/// A partition that a table does not have yet.
pub fn partition(gpt: bool, [first, last]: Span, kind: String) -> io::Result<Partition> {
    Ok(Partition {
        start: first as usize,
        size: (last - first + 1) as usize,
        kind,
        boot: false,
        uuid: if gpt { bu_part::random()? } else { Uuid([0; 16]) },
        name: String::new(),
        attributes: 0,
        entry: None,
    })
}

/// A script gets no message for a word that is missing, but it is an error.
fn failed(stop: Stop) -> Stop {
    match stop {
        Stop::Missing => Stop::Failed,
        stop => stop,
    }
}

/// The first 36 characters of a name, which is what a GPT has room for.
fn name_that_fits(talk: &mut Talk, name: &str) -> Result<String> {
    if name.contains(char::REPLACEMENT_CHARACTER) {
        return talk.error("Invalid or incomplete multibyte or wide character in a partition name.");
    }
    let mut left = 36_usize;
    let mut fits = |c: &char| match left.checked_sub(c.len_utf16()) {
        Some(rest) => {
            left = rest;
            true
        }
        None => false,
    };
    let short: String = name.chars().take_while(|c| *c != '\0' && fits(c)).collect();
    if short != name {
        talk.warn("failed to translate partition name")?;
    }
    Ok(short)
}

impl Session {
    pub fn new(script: bool, fix: bool, align: Align, form: Form) -> Self {
        Self {
            talk: Talk::new(script, fix, form != Form::Table),
            align,
            form,
            unit: Unit::Compact,
            disk: None,
            label: None,
            systems: Vec::new(),
            changed: false,
        }
    }

    /// Show the tables of all disks.
    pub fn list(&mut self) -> io::Result<u8> {
        bu_probe::need_devices()?;
        for path in disk::all()? {
            if let Err(Stop::Io(e)) = self.show_other(&path) {
                return Err(e);
            }
        }
        Ok(0)
    }

    /// Run the commands of the command line, or the ones that the user types. The result is the
    /// status.
    pub fn run(&mut self, operands: &[&OsStr]) -> io::Result<u8> {
        let (path, commands) = match operands.split_first() {
            Some((path, commands)) => (PathBuf::from(path), commands),
            None => {
                let first = disk::all().ok().and_then(|all| all.into_iter().next());
                match first {
                    Some(path) => (path, &[][..]),
                    None => return self.end(Err(Stop::Failed), "No device found"),
                }
            }
        };
        self.disk = match Disk::open(&path, self.align == Align::Cylinder, false, &mut self.talk) {
            Ok(disk) => Some(disk),
            Err(stop) => return self.end(Err(stop), ""),
        };
        let line: Vec<OsString> = commands.iter().map(OsString::from).collect();
        if line.is_empty() {
            // A script has no commands to wait for.
            return match self.talk.script {
                true => Ok(0),
                false => self.interact(),
            };
        }
        // The words of the shell are split once more, so that one of them can have a command
        // with all of its words.
        let text = line.join(OsStr::new(" "));
        self.talk.queue = words::split(&text.to_string_lossy()).into();
        let mut result = Ok(());
        while let (Ok(()), Some(word)) = (&result, self.talk.queue.pop_front()) {
            result = self.command(&word);
        }
        self.end(result, "")
    }

    /// End with the status for this result.
    fn end(&mut self, result: Result<()>, message: &str) -> io::Result<u8> {
        self.talk.end_progress()?;
        if !message.is_empty() {
            writeln!(bu_sys::messages(), "Error: {message}")?;
        }
        let status = match result {
            Ok(()) | Err(Stop::Quit) => 0,
            Err(Stop::Missing) => u8::from(!self.talk.script),
            Err(Stop::Failed | Stop::Changed) => 1,
            Err(Stop::Io(e)) => return Err(e),
        };
        if self.changed && !self.talk.script {
            writeln!(bu_sys::messages(), "Information: You may need to update /etc/fstab.\n")?;
        }
        Ok(status)
    }

    fn interact(&mut self) -> io::Result<u8> {
        self.talk.interactive = true;
        let mut out = self.talk.out();
        writeln!(out, "parted (Wonderland) {}", env!("CARGO_PKG_VERSION"))?;
        if let Some(disk) = &self.disk {
            writeln!(out, "Using {}", disk.name())?;
        }
        writeln!(out, "Each command writes its change at once. Type 'help' for a list of commands.")?;
        drop(out);
        loop {
            self.talk.next = help::names().collect();
            let line = match self.talk.line("(parted) ") {
                Ok(Some(line)) => line,
                Ok(None) => break,
                Err(stop) => return self.end(Err(stop), ""),
            };
            self.talk.queue = words::split(&line).into();
            while let Some(word) = self.talk.queue.pop_front() {
                match self.command(&word) {
                    Ok(()) => {}
                    Err(Stop::Quit) => return self.end(Ok(()), ""),
                    // An error of the output has nobody to tell it to.
                    Err(Stop::Io(e)) if bu_diag::is_write_error(&e) => return Err(e),
                    Err(stop) => {
                        if let Stop::Io(e) = stop {
                            writeln!(bu_sys::messages(), "Error: {}", bu_diag::file_error(&e))?;
                        }
                        // The table that was changed in memory is not the one on the disk.
                        self.talk.queue.clear();
                        self.forget();
                        // Whoever wrote the other commands counted on this one.
                        if !self.talk.terminal {
                            return self.end(Err(Stop::Failed), "");
                        }
                    }
                }
            }
        }
        writeln!(self.talk.out())?;
        self.end(Ok(()), "")
    }

    fn forget(&mut self) {
        self.label = None;
        self.systems.clear();
    }

    /// Run a command, whose words are in the queue.
    fn command(&mut self, word: &str) -> Result<()> {
        let mut out = bu_sys::stdout();
        if let Some(disk) = &mut self.disk {
            disk.agreed.clear();
        }
        let Some(name) = words::find(help::names(), word) else {
            help::list(&mut self.talk.out())?;
            self.talk.queue.clear();
            // On the command line, that is no error for scripts, and nothing follows.
            return match self.talk.interactive && !self.talk.terminal {
                true => Err(Stop::Failed),
                false => Ok(()),
            };
        };
        let result = match name {
            "align-check" => self.align_check(),
            "help" => {
                match self.talk.queue.pop_front() {
                    None => help::list(&mut out)?,
                    Some(word) => {
                        if let Some(name) = words::find(help::names(), &word) {
                            help::explain(name, &mut out)?;
                        }
                    }
                }
                Ok(())
            }
            "mklabel" | "mktable" => self.mklabel(),
            "mkpart" => self.mkpart(),
            "name" => self.name(),
            "print" => self.print(),
            "quit" => Err(Stop::Quit),
            "rescue" => self.rescue(),
            "resizepart" => self.resizepart(),
            "rm" => self.rm(),
            "select" => self.select(),
            "disk_set" => self.disk_flag(true),
            "disk_toggle" => self.disk_flag(false),
            "set" => self.flag(true),
            "toggle" => self.flag(false),
            "type" => self.kind(),
            "unit" => self.unit(),
            _ => {
                writeln!(out, "parted (Wonderland) {}", env!("CARGO_PKG_VERSION"))?;
                Ok(())
            }
        };
        self.talk.end_progress()?;
        if matches!(result, Err(Stop::Changed)) {
            self.forget();
            self.show(false)?;
            return Err(Stop::Failed);
        }
        result
    }

    /// The disk, which is gone after the user has chosen one that did not open.
    fn disk(&mut self) -> Result<&mut Disk> {
        match &mut self.disk {
            Some(disk) => Ok(disk),
            None => self.talk.error("No disk is chosen.  Choose one with select."),
        }
    }

    /// The disk, and its label, which is read if that was not done since the last error.
    fn load(&mut self) -> Result<(&mut Disk, &mut Talk, &mut Label)> {
        self.disk()?;
        let disk = self.disk.as_mut().ok_or(Stop::Failed)?;
        let label = match self.label.take() {
            Some(label) => label,
            None => {
                let label = disk.read(&mut self.talk)?;
                self.systems = match &label {
                    Label::Table(table) => disk.systems(table),
                    _ => Vec::new(),
                };
                label
            }
        };
        Ok((disk, &mut self.talk, self.label.insert(label)))
    }

    /// The disk and its table, for a command that needs one.
    fn table(&mut self) -> Result<(&mut Disk, &mut Talk, &mut Table)> {
        if matches!(self.load()?.2, Label::Unknown) {
            // The user has the message, and gets it again with the next command.
            self.forget();
        }
        let disk = self.disk.as_mut().ok_or(Stop::Failed)?;
        let talk = &mut self.talk;
        match self.label.as_mut().ok_or(Stop::Failed)? {
            Label::Table(table) => Ok((disk, talk, table)),
            Label::Unknown => Err(Stop::Failed),
            Label::Loop(_) => {
                let text = format!("{} has a file system and no partition table.", disk.name());
                talk.error(text)
            }
        }
    }
    /// The same for a command that changes the table.
    fn changing(&mut self) -> Result<(&mut Disk, &mut Talk, &mut Table)> {
        let (disk, talk, table) = self.table()?;
        disk.need_write(talk)?;
        if let Err(e) = table.changeable() {
            return talk.error(bu_diag::file_error(&e));
        }
        Ok((disk, talk, table))
    }

    /// Write the table that a command has changed.
    fn write(&mut self) -> Result<()> {
        let (disk, talk, table) = self.table()?;
        let result = disk.write(table, talk);
        self.changed |= disk.transport != "file" && disk.is_changed;
        result
    }

    /// Ask for the number of a partition, and find its slot.
    fn number(&mut self) -> Result<usize> {
        let word = match self.talk.text(NUMBER) {
            Err(Stop::Missing) => return self.talk.error("Expecting a partition number."),
            word => word?,
        };
        let (_, talk, table) = self.table()?;
        let slot = word.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
        match slot.filter(|i| matches!(table.slots.get(*i), Some(Some(_)))) {
            Some(slot) => Ok(slot),
            None => talk.error("Partition doesn't exist."),
        }
    }

    /// The partition in a slot that `number` found.
    fn part(table: &Table, slot: usize) -> Result<&Partition> {
        table.slots.get(slot).and_then(Option::as_ref).ok_or(Stop::Failed)
    }

    /// Read a place on the disk.
    fn place(&mut self, word: &str) -> Result<Place> {
        let disk = self.disk.as_ref().ok_or(Stop::Failed)?;
        let text = match unit::read(word, self.unit, &disk.shape) {
            Ok(place) => return Ok(place),
            Err(Wrong::Number) => "Invalid number.".into(),
            Err(Wrong::Small) => "Use a smaller unit instead of a value < 1".into(),
            Err(Wrong::Outside) => {
                format!("The location {word} is outside of the device {}.", disk.name())
            }
            Err(Wrong::Text(text)) => text,
        };
        self.talk.error(text)
    }

    /// Ask before a partition in use changes.
    fn may_change(&mut self, slot: usize) -> Result<()> {
        let (disk, talk, table) = self.changing()?;
        let p = Self::part(table, slot)?;
        if !disk.is_used([p.start as u64, p.last() as u64]) {
            return Ok(());
        }
        disk.ask_for(slot as u32 + 1, talk)
    }

    fn mklabel(&mut self) -> Result<()> {
        let kind = self.talk.choose("New disk label type?", None, &[], &help::LABELS)?;
        let Some(kind) = kind else {
            return self.talk.error("Expecting a disk label type.");
        };
        self.disk()?;
        let disk = self.disk.as_mut().ok_or(Stop::Failed)?;
        disk.need_write(&mut self.talk)?;
        let shown = disk.name();
        if disk.is_partition()? {
            let text = format!("Warning: {shown} is a partition, and no disk.  A table in it destroys what it has.  Are you sure you want to continue?");
            if self.talk.ask(&text, &[Answer::Yes, Answer::No])? != Answer::Yes {
                return Err(Stop::Failed);
            }
        }
        let is_used = disk.is_any_used();
        if is_used {
            let text = format!("Partition(s) on {shown} are being used.");
            // Whoever reads the answers of a script cannot see what is lost.
            if self.talk.script {
                return self.talk.error(text);
            }
            let answers = [Answer::Ignore, Answer::Cancel];
            if self.talk.ask_user(&format!("Warning: {text}"), &answers)? != Answer::Ignore {
                return Err(Stop::Failed);
            }
        }
        let (is_something, remains) = disk.old(self.label.is_some(), &mut self.talk)?;
        if !self.talk.script && is_something {
            let text = format!("Warning: The existing disk label on {shown} will be destroyed and all data on this disk will be lost. Do you want to continue?");
            if self.talk.ask(&text, &[Answer::Yes, Answer::No])? != Answer::Yes {
                return Err(Stop::Failed);
            }
        }
        self.forget();
        let disk = self.disk.as_mut().ok_or(Stop::Failed)?;
        let shape = disk.shape;
        let table = Table::new(shape.sectors as usize, kind == "gpt", shape.sector as usize);
        let Ok(mut table) = table else {
            return self.talk.error(format!("{shown} is too small for a table of the type {kind}."));
        };
        table.first = table.low();
        let result = disk.write_new(&mut table, &remains, is_used, &mut self.talk);
        self.changed |= disk.transport != "file" && disk.is_changed;
        result?;
        self.label = Some(Label::Table(Box::new(table)));
        Ok(())
    }

    /// The file system for a new partition, if the next word is not a number already.
    fn system(&mut self) -> Result<Option<&'static str>> {
        if let Some(word) = self.talk.queue.front() {
            if word.starts_with(|c: char| c.is_ascii_digit() || c == '-') {
                return Ok(None);
            }
        } else if self.talk.script {
            return Err(Stop::Failed);
        }
        let list = kind::systems();
        match self.talk.choose("File system type?", Some("ext2"), &[], &list)? {
            Some(word) => Ok(kind::system(word)),
            None => self.talk.error("Expecting a file system type."),
        }
    }

    fn mkpart(&mut self) -> Result<()> {
        let (_, _, table) = self.changing()?;
        let gpt = table.gpt;
        let (mut name, mut part) = (String::new(), "primary");
        if gpt {
            name = self.talk.text_for("Partition name?", "").map_err(failed)?.unwrap_or_default();
        } else {
            let room = table.slots[..4].iter().any(Option::is_none);
            let outer = table.extended().is_some();
            let mut types = Vec::new();
            types.extend(room.then_some("primary"));
            types.extend((room && !outer).then_some("extended"));
            types.extend(outer.then_some("logical"));
            if types.is_empty() {
                return self.talk.error("Can't create any more partitions.");
            }
            if self.talk.script && self.talk.queue.is_empty() {
                return Err(Stop::Failed);
            }
            let usual = types.first().copied().filter(|_| types.len() == 1);
            part = match self.talk.choose("Partition type?", usual, &types, &types)? {
                Some(part) => part,
                None => return self.talk.error("Expecting a partition type."),
            };
        }
        let system = if part == "extended" { None } else { self.system()? };
        let word = self.talk.text("Start?").map_err(failed)?;
        let start = self.place(&word)?;
        let word = self.talk.text("End?").map_err(failed)?;
        let end = self.place(&word)?.end_of(start.at);
        self.need_order(start.at, &end)?;

        let align = self.align;
        let (disk, _, table) = self.table()?;
        let room = room(&disk.shape, table, part == "logical");
        let grain = align.grain(disk, table, part == "logical");
        let span = self.settle(&room, &start, &end, grain)?;
        let (disk, talk, table) = self.table()?;
        let cylinder = disk.shape.cylinder() as usize;
        let kind = match part {
            "extended" => "f".into(),
            _ => kind::type_for(gpt, system),
        };
        let mut new = partition(gpt, span, kind)?;
        new.name = name_that_fits(talk, &name)?;
        if let Err(text) = add(table, new, part == "logical", cylinder) {
            return talk.error(text);
        }
        self.systems.retain(|(at, _)| *at != span[0] as usize);
        self.systems.push((span[0] as usize, system));
        self.write()
    }

    fn need_order(&mut self, start: u64, end: &Place) -> Result<()> {
        if end.at >= start {
            return Ok(());
        }
        // Nothing ends before the first sector.
        let before = i64::from(end.open && end.at == 0);
        let length = end.at as i64 - before - start as i64 + 1;
        self.talk.error(format!(
            "Can't have the end before the start! (start sector={start} length={length})"
        ))
    }

    /// The sectors for a new partition. Where it cannot be as the user wants, or is slow there,
    /// the user is asked, and a script gets an error or a warning.
    fn settle(&mut self, room: &Room, start: &Place, end: &Place, grain: Grain) -> Result<Span> {
        let gpt = matches!(&self.label, Some(Label::Table(table)) if table.gpt);
        let span = match place(room, start, end, grain) {
            Ok(span) => span,
            Err(Refused::Taken) if gpt || !room.used.iter().any(|p| p[0] <= start.at && start.at <= p[1]) => {
                return self.talk.error("Unable to satisfy all constraints on the partition.");
            }
            Err(Refused::Taken) => return self.talk.error("Can't have overlapping partitions."),
            Err(Refused::Closest(span)) => {
                self.need_fit(gpt, span)?;
                let disk = self.disk.as_ref().ok_or(Stop::Failed)?;
                let range = |[from, to]: Span| {
                    let [a, b] = [from, to].map(|at| disk.shape.show(at, self.unit));
                    format!("{a} to {b} (sectors {from}..{to})")
                };
                let text = format!(
                    "You requested a partition from {}.\nThe closest location we can manage is {}.",
                    range([start.at, end.at]),
                    range(span)
                );
                if self.talk.script {
                    return self.talk.error(text);
                }
                let text = format!("Warning: {text}\nIs this still acceptable to you?");
                if self.talk.ask(&text, &[Answer::Yes, Answer::No])? != Answer::Yes {
                    return Err(Stop::Failed);
                }
                span
            }
        };
        self.need_fit(gpt, span)?;
        let told = matches!(self.align, Align::Minimal | Align::Optimal);
        if told && !grain.fits(span[0]) {
            let text = format!(
                "Warning: The resulting partition is not properly aligned for best performance: {}s % {}s != {}s",
                span[0], grain.size, grain.offset
            );
            if self.talk.ask(&text, &[Answer::Ignore, Answer::Cancel])? != Answer::Ignore {
                return Err(Stop::Failed);
            }
        }
        Ok(span)
    }

    /// Refuse sectors that a DOS table cannot name: it has 32 bits for a start and for a length.
    fn need_fit(&mut self, gpt: bool, [first, last]: Span) -> Result<()> {
        const MOST: u64 = u32::MAX as u64;
        let limit = format!("exceeds the msdos-partition-table-imposed maximum of {MOST}");
        if !gpt && last - first >= MOST {
            let length = last - first + 1;
            return self.talk.error(format!("partition length of {length} sectors {limit}"));
        }
        if !gpt && first > MOST {
            return self.talk.error(format!("starting sector number, {first} {limit}"));
        }
        Ok(())
    }

    fn resizepart(&mut self) -> Result<()> {
        self.changing()?;
        let slot = self.number()?;
        self.may_change(slot)?;
        let unit = self.unit;
        let (disk, talk, table) = self.table()?;
        let own = Self::part(table, slot)?;
        let old = [own.start as u64, own.last() as u64];
        let usual = disk.shape.show(old[1], unit);
        let Some(word) = talk.text_for("End?", &usual)? else {
            return Ok(());
        };
        let end = self.place(&word)?.end_of(old[0]);
        self.need_order(old[0], &end)?;
        let (disk, talk, table) = self.table()?;
        let last = match resized(&disk.shape, table, slot, &end, word == usual) {
            Ok(last) => last,
            Err(why) => return talk.error(why),
        };
        if last == old[1] {
            return Ok(());
        }
        if last < old[1] {
            let text = "Warning: Shrinking a partition can cause data loss, are you sure you want to continue?";
            if talk.ask(text, &[Answer::Yes, Answer::No])? != Answer::Yes {
                return Err(Stop::Failed);
            }
        }
        let gpt = table.gpt;
        self.need_fit(gpt, [old[0], last])?;
        let (_, _, table) = self.table()?;
        if let Some(Some(p)) = table.slots.get_mut(slot) {
            p.size = (last - old[0] + 1) as usize;
        }
        self.write()
    }

    fn rm(&mut self) -> Result<()> {
        self.changing()?;
        let slot = self.number()?;
        self.may_change(slot)?;
        let (_, _, table) = self.table()?;
        table.remove(slot);
        self.write()
    }

    fn name(&mut self) -> Result<()> {
        let (_, talk, table) = self.changing()?;
        if !table.gpt {
            return talk.error("msdos disk labels do not support partition name.");
        }
        let slot = self.number()?;
        let (_, talk, table) = self.table()?;
        let old = Self::part(table, slot)?.name.clone();
        let name = match talk.text_for("Partition name?", &plain(&old))? {
            Some(name) => name_that_fits(talk, &name)?,
            None => old,
        };
        if let Some(Some(p)) = table.slots.get_mut(slot) {
            p.name = name;
        }
        self.write()
    }

    /// Ask for a flag, and for its new state unless it is turned over.
    fn flag_of(
        talk: &mut Talk,
        asks: bool,
        flags: &[&'static str],
        is_set: impl Fn(&str) -> bool,
    ) -> Result<(&'static str, bool)> {
        let one = flags.first().copied().filter(|_| flags.len() == 1);
        if talk.script && talk.queue.is_empty() {
            return Err(Stop::Missing);
        }
        let flag = talk.choose("Flag to Invert?", one, &[], flags)?.ok_or(Stop::Failed)?;
        let new = if is_set(flag) { "off" } else { "on" };
        if !asks {
            return Ok((flag, new == "on"));
        }
        if talk.script && talk.queue.is_empty() {
            return Err(Stop::Missing);
        }
        let state = talk.choose("New state?", Some(new), &ON, &ON)?.ok_or(Stop::Failed)?;
        Ok((flag, state == "on"))
    }

    fn flag(&mut self, asks: bool) -> Result<()> {
        self.changing()?;
        let slot = self.number()?;
        let (_, talk, table) = self.table()?;
        let p = Self::part(table, slot)?;
        let flags: Vec<_> = kind::flags(table.gpt, p).collect();
        if talk.script && talk.queue.is_empty() {
            return Err(Stop::Failed);
        }
        let (flag, on) = Self::flag_of(talk, asks, &flags, |flag| kind::is_set(table.gpt, p, flag))?;
        kind::set(table, slot, flag, on);
        self.write()
    }

    fn disk_flag(&mut self, asks: bool) -> Result<()> {
        let (disk, talk, table) = self.changing()?;
        if !table.gpt {
            // This one says how the option --align is, and changes nothing on the disk.
            Self::flag_of(talk, asks, &["cylinder_alignment"], |_| disk.cylinders)?;
            return Ok(());
        }
        let (_, on) = Self::flag_of(talk, asks, &["pmbr_boot"], |_| table.pmbr_boot)?;
        table.pmbr_boot = on;
        self.write()
    }

    fn kind(&mut self) -> Result<()> {
        self.changing()?;
        let slot = self.number()?;
        let (_, talk, table) = self.table()?;
        let old = &Self::part(table, slot)?.kind;
        let (question, usual) = match table.gpt {
            true => ("Partition type-uuid?", old.to_ascii_lowercase()),
            false => ("Partition type-id?", format!("0x{old:0>2}")),
        };
        let word = talk.text_for(question, &usual)?.unwrap_or(usual);
        let new = if table.gpt {
            let id = Uuid::parse(word.as_bytes()).filter(|id| id.0 != [0; 16]);
            id.map(|id| id.to_string().to_ascii_uppercase())
        } else {
            let digits = word.strip_prefix("0x").or_else(|| word.strip_prefix("0X"));
            let id = u8::from_str_radix(digits.unwrap_or(&word), 16).ok();
            id.filter(|id| *id != 0).map(|id| format!("{id:x}"))
        };
        let Some(new) = new else {
            return talk.error(if table.gpt { "Invalid type-uuid." } else { "Invalid type-id." });
        };
        if !table.gpt {
            if let Err(e) = table.retype(slot, &new) {
                return talk.error(bu_diag::file_error(&e));
            }
        }
        if let Some(Some(p)) = table.slots.get_mut(slot) {
            p.kind = new;
        }
        self.write()
    }

    fn align_check(&mut self) -> Result<()> {
        let list = ["minimal", "optimal"];
        let kind = match self.talk.script && self.talk.queue.is_empty() {
            true => "optimal",
            false => {
                let kind = self.talk.choose("alignment type(min/opt)", Some("optimal"), &["minimal"], &list)?;
                kind.ok_or(Stop::Failed)?
            }
        };
        let slot = self.number()?;
        let (disk, talk, table) = self.table()?;
        let grain = if kind == "minimal" { disk.least } else { disk.best };
        let start = Self::part(table, slot)?.start as u64;
        let fits = grain.fits(start);
        if talk.script {
            return if fits { Ok(()) } else { Err(Stop::Failed) };
        }
        let mut out = bu_sys::stdout();
        let number = slot + 1;
        if fits {
            writeln!(out, "{number} aligned")?;
            return Ok(());
        }
        writeln!(out, "{number} not aligned: {start}s % {}s != {}s", grain.size, grain.offset)?;
        Ok(())
    }

    fn unit(&mut self) -> Result<()> {
        if self.talk.script && self.talk.queue.is_empty() {
            return Err(Stop::Missing);
        }
        let names: Vec<_> = unit::UNITS.iter().map(|(name, _)| *name).collect();
        let name = self.talk.choose("Unit?", Some(self.unit.name()), &[], &names)?;
        let name = name.ok_or(Stop::Failed)?;
        if let Some((_, unit)) = unit::UNITS.iter().find(|(own, _)| *own == name) {
            self.unit = *unit;
        }
        Ok(())
    }

    fn select(&mut self) -> Result<()> {
        let old = self.disk.as_ref().map(Disk::name);
        let prompt = format!("New device?  [{}]? ", old.unwrap_or_default());
        match self.talk.word(&prompt)? {
            Word::Is(name) => {
                // No later command works on the old disk when this one does not open.
                self.disk = None;
                self.forget();
                self.disk = Some(Disk::open(&PathBuf::from(name), self.align == Align::Cylinder, false, &mut self.talk)?);
            }
            Word::Missing if !self.talk.script => return Err(Stop::Missing),
            _ => {}
        }
        let name = self.disk()?.name();
        writeln!(self.talk.out(), "Using {name}")?;
        Ok(())
    }

    fn print(&mut self) -> Result<()> {
        let word = self.talk.queue.front().cloned().unwrap_or_default();
        let what = ["devices", "free", "list", "all"].into_iter().find(|name| word.eq_ignore_ascii_case(name));
        let number = !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit());
        if what.is_some() || number {
            self.talk.queue.pop_front();
        }
        match what {
            Some("devices") => return self.devices(),
            Some("list" | "all") => return self.print_all(),
            _ => {}
        }
        if number {
            let slot = word.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
            let (_, talk, table) = self.table()?;
            return match slot.map(|slot| Self::part(table, slot)) {
                Some(Ok(_)) => Ok(()),
                _ => talk.error("Partition doesn't exist."),
            };
        }
        self.show(what == Some("free"))
    }

    fn show(&mut self, free: bool) -> Result<()> {
        self.load()?;
        let (Some(disk), Some(label)) = (&self.disk, &self.label) else {
            return Err(Stop::Failed);
        };
        let mut out = bu_sys::stdout();
        show::table(disk, label, &self.systems, self.unit, self.form, free, &mut out)?;
        if matches!(label, Label::Unknown) {
            self.forget();
            if self.talk.script {
                return Err(Stop::Failed);
            }
        }
        Ok(())
    }

    /// The disks other than the open one.
    fn others(&self) -> Result<Vec<PathBuf>> {
        let own = self.disk.as_ref().map(|disk| &disk.path);
        let all = disk::all().unwrap_or_default().into_iter();
        Ok(all.filter(|path| Some(path) != own).collect())
    }

    fn devices(&mut self) -> Result<()> {
        let mut out = bu_sys::stdout();
        let line = |disk: &Disk| format!("{} ({})", disk.name(), disk.shape.show_size(Unit::Compact));
        if let Some(disk) = &self.disk {
            writeln!(out, "{}", line(disk))?;
        }
        for path in self.others()? {
            if let Ok(disk) = Disk::open(&path, self.align == Align::Cylinder, true, &mut self.talk) {
                writeln!(out, "{}", line(&disk))?;
            }
        }
        Ok(())
    }

    fn print_all(&mut self) -> Result<()> {
        let done = |result| match result {
            Err(Stop::Failed) => Ok(()),
            result => result,
        };
        done(self.show(false))?;
        if self.form == Form::Table {
            writeln!(bu_sys::stdout())?;
        }
        for path in self.others()? {
            done(self.show_other(&path))?;
        }
        Ok(())
    }

    /// Show the table of a disk that is not the open one.
    fn show_other(&mut self, path: &std::path::Path) -> Result<()> {
        let mut disk = Disk::open(path, self.align == Align::Cylinder, true, &mut self.talk)?;
        let label = disk.read(&mut self.talk)?;
        let systems = match &label {
            Label::Table(table) => disk.systems(table),
            _ => Vec::new(),
        };
        let mut out = bu_sys::stdout();
        show::table(&disk, &label, &systems, self.unit, self.form, false, &mut out)?;
        if self.form == Form::Table {
            writeln!(out)?;
        }
        Ok(())
    }

    fn rescue(&mut self) -> Result<()> {
        self.changing()?;
        let word = self.talk.text("Start?").map_err(failed)?;
        let start = self.place(&word)?;
        let word = self.talk.text("End?").map_err(failed)?;
        let end = self.place(&word)?.end_of(start.at);
        self.need_order(start.at, &end)?;
        let unit = self.unit;
        let (disk, talk, table) = self.table()?;
        let Some(found) = rescue::search(disk, talk, table, [start.range[0], end.range[1]], unit)? else {
            return Ok(());
        };
        let kind = kind::type_for(table.gpt, Some(found.system));
        let new = partition(table.gpt, found.span, kind)?;
        if let Err(text) = add(table, new, found.logical, disk.shape.cylinder() as usize) {
            return talk.error(text);
        }
        self.systems.push((found.span[0] as usize, Some(found.system)));
        self.write()
    }
}

/// Give a new partition a place in the table.
fn add(table: &mut Table, new: Partition, logical: bool, cylinder: usize) -> std::result::Result<(), String> {
    if logical {
        let added = table.insert_logical(new, cylinder);
        return added.map(drop).map_err(|e| bu_diag::file_error(&e));
    }
    let count = if table.gpt { table.slots.len() } else { 4 };
    match table.slots[..count].iter_mut().find(|slot| slot.is_none()) {
        Some(slot) => {
            *slot = Some(new);
            Ok(())
        }
        None => Err("Can't create any more partitions.".into()),
    }
}
