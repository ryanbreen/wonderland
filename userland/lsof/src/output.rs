//! Rows of the table, and the fields of -F.
use crate::{
    ends::End,
    network::Row,
    options::{Amount, Options},
};
use bu_holds::File;
use std::{
    collections::HashMap,
    io::{self, Write},
};

/// The fields that -F writes when it names none.
pub const EVERY_FIELD: &[u8] = b"pgRKMcuLfaltGDdsoiPknT";
pub const FIELDS: [(char, &str); 24] = [
    ('a', "access mode: r to read, w to write, or u for both"),
    ('c', "command name"),
    ('D', "major and minor device number, in hexadecimal"),
    ('d', "device of a socket, as the kernel identifies it"),
    ('f', "file descriptor"),
    ('G', "flags that the file was opened with"),
    ('g', "process group"),
    ('i', "inode number"),
    ('K', "thread"),
    ('k', "link count"),
    ('L', "login name"),
    ('l', "lock"),
    ('M', "command name of the thread"),
    ('m', "marker between repeated listings"),
    ('n', "name of the file, or addresses"),
    ('o', "offset, decimal after 0t or hexadecimal after 0x"),
    ('P', "protocol"),
    ('p', "process, always written"),
    ('R', "parent process"),
    ('r', "device number of a special file, in hexadecimal"),
    ('s', "size"),
    ('T', "state and queues of a socket"),
    ('t', "file type"),
    ('u', "user ID"),
];

/// Who has the files open.
pub struct Holder {
    pub pid: u32,
    /// The thread and its name, but not for a process's first one.
    pub task: Option<(u32, Vec<u8>)>,
    pub parent: u32,
    pub group: i128,
    pub command: Vec<u8>,
    pub user: Option<u32>,
    pub login: Vec<u8>,
}
/// An open file, ready to print.
pub struct Item {
    pub file: File,
    pub socket: Option<Row>,
    /// What a socket is, as far as anything tells, when no table has it.
    pub fallback: Option<Vec<u8>>,
    /// The end that the descriptor holds, where -E asks for the others.
    pub end: Option<End>,
    /// The lock that the process holds on the file, by the system's table: see `locks`.
    pub held: Option<char>,
    /// Whether it is here only in case it belongs to a file that was asked for.
    pub extra: bool,
    /// What the name gains: the other ends, or the option that spares the file.
    pub suffix: Vec<u8>,
}

/// Keep a row on one line and a word in one piece: ^A for a control character, and \n and
/// the like for those with a letter.
pub fn printable(bytes: &[u8], word: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for &b in bytes {
        match b {
            8 => out.extend(b"\\b"),
            9 => out.extend(b"\\t"),
            10 => out.extend(b"\\n"),
            12 => out.extend(b"\\f"),
            13 => out.extend(b"\\r"),
            0..32 | 127 => out.extend([b'^', b ^ 0x40]),
            b' ' if word => out.extend(b"\\x20"),
            _ => out.push(b),
        }
    }
    out
}
/// makedev(3), as Linux packs a device number.
pub fn packed((major, minor): (u64, u64)) -> u64 {
    minor & 0xff | (major & 0xfff) << 8 | (minor & !0xff) << 12 | (major & !0xfff) << 32
}
/// The flags of open(2) by the short names of lsof(8), with those that have none in
/// hexadecimal.
fn flag_names(flags: u64) -> String {
    // Three of them differ between processors.
    let [direct, directory, nofollow] = if cfg!(target_arch = "aarch64") {
        [0o200000, 0o40000, 0o100000]
    } else {
        [0o40000, 0o200000, 0o400000]
    };
    const PATH: u64 = 0o10000000;
    let names = [
        ("AP", 0o2000),
        ("ND", 0o4000),
        // O_DSYNC, with or without the bit that makes it O_SYNC.
        ("SYN", 0o4010000),
        ("ASYN", 0o20000),
        ("DIR", direct),
        ("DTY", directory),
        ("NFLK", nofollow),
        ("NATM", 0o1000000),
        ("CX", 0o2000000),
        ("PATH", PATH),
        ("TMPF", 0o20000000),
    ];
    let mut set: Vec<String> = match flags & 3 {
        1 => vec!["W".into()],
        2 => vec!["RW".into()],
        _ => Vec::new(),
    };
    let mut rest = flags & !3;
    for (name, bits) in names {
        if rest & bits != 0 {
            set.push(name.into());
            rest &= !bits;
        }
    }
    if rest != 0 {
        set.push(format!("0x{rest:x}"));
    }
    set.join(",")
}
/// A size with one digit after the point and a letter for its unit.
fn human(size: u64) -> String {
    let (mut unit, mut value) = ('B', size as f64);
    for next in "KMGTPE".chars() {
        if value < 1024. {
            break;
        }
        (unit, value) = (next, value / 1024.);
    }
    match unit {
        'B' => format!("{size}B"),
        _ => format!("{value:.1}{unit}"),
    }
}
/// The letter for a line of proc_locks(5): a capital one means the whole file.
fn lock_letter(line: &[u8]) -> char {
    let write = line.windows(7).any(|w| w == b" WRITE ");
    match (write, line.trim_ascii_end().ends_with(b" 0 EOF")) {
        (true, true) => 'W',
        (true, false) => 'w',
        (false, true) => 'R',
        (false, false) => 'r',
    }
}
/// A process, a device, and an inode.
pub type Lock = (u32, (u64, u64), u64);
/// The locks of proc_locks(5), "1: POSIX ADVISORY WRITE 5 00:49:403327 0 EOF". The last line
/// for a file counts, as in the original.
pub fn locks(table: &[u8]) -> HashMap<Lock, char> {
    let lines = table.split(|&b| b == b'\n').filter_map(|line| {
        let text = std::str::from_utf8(line).ok()?;
        let mut words = text.split_whitespace();
        // Someone who waits for a lock has an arrow before its kind.
        let pid = words.nth(4)?.parse().ok()?;
        let mut file = words.next()?.split(':');
        let mut hexadecimal = || u64::from_str_radix(file.next()?, 16).ok();
        let device = (hexadecimal()?, hexadecimal()?);
        let inode = file.next()?.parse().ok()?;
        Some(((pid, device, inode), lock_letter(line)))
    });
    lines.collect()
}
impl Item {
    /// The descriptor without its access mode: a number, or a name such as cwd.
    pub fn descriptor(&self) -> &str {
        match self.file.fd.strip_suffix(['r', 'w', 'u']) {
            Some(fd) if fd.starts_with(|c: char| c.is_ascii_digit()) => fd,
            _ => &self.file.fd,
        }
    }
    fn mode(&self) -> char {
        let access = &self.file.fd[self.descriptor().len()..];
        access.chars().next().unwrap_or(' ')
    }
    /// The lock on the file. The table has those that the process took, by any descriptor.
    /// proc_pid_fdinfo(5) also has those that came with the descriptor.
    fn lock(&self) -> char {
        let own = self.file.info.split(|&b| b == b'\n');
        let own = own.filter_map(|line| line.strip_prefix(b"lock:")).last();
        self.held.or(own.map(lock_letter)).unwrap_or(' ')
    }
    /// A number that proc_pid_fdinfo(5) gives after `key`.
    fn detail(&self, key: &str) -> impl Iterator<Item = String> + '_ {
        let key = format!("{key}:");
        self.file.info.split(|&b| b == b'\n').filter_map(move |v| {
            let value = v.strip_prefix(key.as_bytes())?;
            let word = value
                .split(u8::is_ascii_whitespace)
                .find(|w| !w.is_empty())?;
            Some(String::from_utf8_lossy(word).into_owned())
        })
    }
    fn flags(&self) -> Option<u64> {
        let flags = self.detail("flags").next()?;
        u64::from_str_radix(&flags, 8).ok()
    }
    fn kind(&self) -> &str {
        match &self.socket {
            Some(row) => row.kind,
            // A folder of descriptors that cannot be read has no type, which is a number of 0
            // for the original.
            None if self.file.fd == "NOFD" => "0000",
            None => self.file.kind,
        }
    }
    fn size(&self) -> Option<u64> {
        self.file
            .size
            .or_else(|| (self.file.kind == "a_inode").then_some(0))
    }
    fn offset(&self, digits: usize) -> Option<String> {
        if !self.file.fd.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        let n = self.file.pos?;
        let decimal = n.to_string();
        Some(if digits == 0 || decimal.len() <= digits {
            format!("0t{decimal}")
        } else {
            format!("0x{n:x}")
        })
    }
    fn device(&self) -> String {
        if let Some(row) = &self.socket {
            return String::from_utf8_lossy(&row.device).into_owned();
        }
        if self.file.spared && self.file.id.is_none() {
            return "UNKNOWN".into();
        }
        let device = self.file.rdev.or(self.file.id.map(|id| id.device));
        device.map_or_else(String::new, |(major, minor)| format!("{major},{minor}"))
    }
    fn node(&self) -> String {
        if let Some(name) = self.socket.as_ref().and_then(|row| row.protocol.clone()) {
            return name;
        }
        self.file.inode.map_or_else(String::new, |n| n.to_string())
    }
    fn name(&self) -> Vec<u8> {
        let mut name = self.own_name();
        name.extend(&self.suffix);
        name
    }
    fn own_name(&self) -> Vec<u8> {
        if let Some(row) = &self.socket {
            return row.name.clone();
        }
        if let Some(name) = &self.fallback {
            return name.clone();
        }
        let raw = self.file.path.as_os_str().as_encoded_bytes();
        if raw.starts_with(b"pipe:[") {
            return b"pipe".to_vec();
        }
        let Some(anonymous) = raw.strip_prefix(b"anon_inode:") else {
            return printable(raw, false);
        };
        let ids: Vec<String> = match anonymous {
            b"[eventfd]" => self.detail("eventfd-id").collect(),
            b"[eventpoll]" => self.detail("tfd").collect(),
            b"[pidfd]" => self.detail("Pid").collect(),
            _ => Vec::new(),
        };
        if ids.is_empty() {
            return printable(anonymous, false);
        }
        let name = String::from_utf8_lossy(&anonymous[1..anonymous.len() - 1]);
        format!("[{name}:{}]", ids.join(",")).into_bytes()
    }
}

/// The fields of one process, and of its files.
pub fn fields(
    out: &mut dyn Write,
    o: &Options,
    letters: &[u8],
    holder: &Holder,
    items: &[Item],
) -> io::Result<()> {
    let end: &[u8] = if letters.contains(&b'0') {
        b"\0"
    } else {
        b"\n"
    };
    let mut line: Vec<u8> = Vec::new();
    let put = |line: &mut Vec<u8>, letter: u8, value: &[u8]| {
        if letter == b'p' || letters.contains(&letter) {
            line.push(letter);
            line.extend(value);
            line.extend(end);
        }
    };
    put(&mut line, b'p', holder.pid.to_string().as_bytes());
    if let Some((id, name)) = &holder.task {
        put(&mut line, b'K', id.to_string().as_bytes());
        put(&mut line, b'M', &printable(name, false));
    }
    put(&mut line, b'g', holder.group.to_string().as_bytes());
    put(&mut line, b'R', holder.parent.to_string().as_bytes());
    put(&mut line, b'c', &printable(&holder.command, false));
    if let Some(user) = holder.user {
        put(&mut line, b'u', user.to_string().as_bytes());
    }
    if !o.numeric_users {
        put(&mut line, b'L', &holder.login);
    }
    let close = |line: &mut Vec<u8>, out: &mut dyn Write| {
        if end == b"\0" && !line.is_empty() {
            line.push(b'\n');
        }
        let result = out.write_all(line);
        line.clear();
        result
    };
    close(&mut line, out)?;
    for item in items {
        let file = &item.file;
        put(&mut line, b'f', item.descriptor().as_bytes());
        put(&mut line, b'a', item.mode().to_string().as_bytes());
        put(&mut line, b'l', item.lock().to_string().as_bytes());
        if item.file.fd != "NOFD" {
            put(&mut line, b't', item.kind().as_bytes());
        }
        if let Some(flags) = item.flags() {
            put(&mut line, b'G', format!("0x{flags:x};0x0").as_bytes());
        }
        match &item.socket {
            Some(row) if row.device.is_empty() => (),
            Some(row) => put(&mut line, b'd', &row.device),
            None => {
                if file.spared && file.id.is_none() {
                    put(&mut line, b'd', item.device().as_bytes());
                }
                if let Some(id) = file.id {
                    let device = format!("0x{:x}", packed(id.device));
                    put(&mut line, b'D', device.as_bytes());
                }
            }
        }
        if let Some(device) = file.rdev {
            put(
                &mut line,
                b'r',
                format!("0x{:x}", packed(device)).as_bytes(),
            );
        }
        if let Some(size) = item.size() {
            put(&mut line, b's', size.to_string().as_bytes());
        }
        if let Some(offset) = item.offset(o.offset_digits) {
            put(&mut line, b'o', offset.as_bytes());
        }
        let protocol = item.socket.as_ref().and_then(|row| row.protocol.as_ref());
        match (protocol, file.inode) {
            (Some(name), _) => put(&mut line, b'P', name.as_bytes()),
            (None, Some(inode)) => put(&mut line, b'i', inode.to_string().as_bytes()),
            _ => (),
        }
        if let Some(links) = file.links.filter(|_| file.kind != "sock") {
            put(&mut line, b'k', links.to_string().as_bytes());
        }
        put(&mut line, b'n', &item.name());
        if let Some(row) = &item.socket {
            // Without -T everything known is a field.
            let shown = |letter| o.display.info.as_ref().is_none_or(|v| v.contains(&letter));
            if let Some(state) = row.state.filter(|_| shown(b's')) {
                put(&mut line, b'T', format!("ST={state}").as_bytes());
            }
            if let Some((sent, received)) = row.queues.filter(|_| shown(b'q')) {
                put(&mut line, b'T', format!("QR={received}").as_bytes());
                put(&mut line, b'T', format!("QS={sent}").as_bytes());
            }
        }
        close(&mut line, out)?;
    }
    Ok(())
}

/// The table: a heading, then a row for each file. Every column but the first and the last
/// is flush right.
pub struct Table<'a> {
    o: &'a Options,
    /// The cells of all rows, one after another.
    text: Vec<u8>,
    /// Where each cell ends. A row has CELLS of them, and the last one is the name.
    ends: Vec<usize>,
    tasks: bool,
}
const CELLS: usize = 15;
/// The FD column, which holds the access mode and the lock behind the descriptor.
const DESCRIPTOR: usize = 7;
impl<'a> Table<'a> {
    pub fn new(o: &'a Options) -> Self {
        Self {
            o,
            text: Vec::new(),
            ends: Vec::new(),
            tasks: false,
        }
    }
    fn cell(&mut self, text: &[u8]) {
        self.text.extend_from_slice(text);
        self.end()
    }
    fn end(&mut self) {
        self.ends.push(self.text.len())
    }
    fn number(&mut self, number: impl std::fmt::Display) {
        // Writing to memory does not fail.
        let _ = write!(self.text, "{number}");
        self.end()
    }
    fn rows(&self) -> impl Iterator<Item = [&[u8]; CELLS]> {
        let mut start = 0;
        self.ends.chunks_exact(CELLS).map(move |ends| {
            ends.first_chunk::<CELLS>()
                .map_or([&[][..]; CELLS], |ends| {
                    ends.map(|end| &self.text[std::mem::replace(&mut start, end)..end])
                })
        })
    }
    pub fn add(&mut self, holder: &Holder, items: &[Item]) {
        let o = self.o;
        self.tasks |= holder.task.is_some();
        let mut command = printable(&holder.command, true);
        if o.command_width > 0 {
            // The heading's width is the least.
            command.truncate(o.command_width.max("COMMAND".len()));
        }
        let user = match holder.user {
            Some(id) if o.numeric_users => format!("{id:8}").into_bytes(),
            _ => printable(&holder.login, true),
        };
        for item in items {
            self.cell(&command);
            self.number(holder.pid);
            match &holder.task {
                Some((id, name)) => {
                    self.number(id);
                    self.cell(&printable(name, true))
                }
                None => {
                    self.end();
                    self.end()
                }
            }
            self.number(holder.parent);
            self.number(holder.group);
            self.cell(&user);
            self.item(item)
        }
    }
    /// The cells that are of the file.
    fn item(&mut self, item: &Item) {
        let o = self.o;
        // Between a name such as mem and a lock, a dash stands for the mode.
        let [mode, lock] = match [item.mode(), item.lock()] {
            [' ', lock @ ('r' | 'w' | 'R' | 'W')] => ['-', lock],
            marks => marks,
        };
        self.number(format_args!("{}{mode}{lock}", item.descriptor()));
        self.cell(item.kind().as_bytes());
        match (item.flags(), o.flags) {
            (Some(flags), Some(b'g')) => self.cell(flag_names(flags).as_bytes()),
            (Some(flags), _) => self.number(format_args!("0x{flags:x};0x0")),
            (None, _) => self.end(),
        }
        self.cell(item.device().as_bytes());
        let size = || {
            item.size().map(|n| match o.human {
                true => human(n),
                false => n.to_string(),
            })
        };
        let offset = || item.offset(o.offset_digits);
        let amount = match o.amount {
            Amount::Either => size().or_else(offset),
            Amount::Size => size(),
            Amount::Offset => offset(),
        };
        self.cell(amount.unwrap_or_default().as_bytes());
        match item.file.links.filter(|_| item.file.kind != "sock") {
            Some(links) => self.number(links),
            None => self.end(),
        }
        self.cell(item.node().as_bytes());
        self.text.extend(item.name());
        if let Some(row) = &item.socket {
            let facts = o.display.facts(row);
            let unix = row.kind == "unix";
            if unix || facts.is_some() && row.queues.is_some() {
                self.text.push(b' ');
            }
            let facts = facts.unwrap_or_default();
            if !facts.is_empty() {
                self.text.extend(format!("({})", facts.join(" ")).bytes());
            }
        }
        self.end()
    }
    pub fn print(&self, out: &mut dyn Write) -> io::Result<()> {
        if self.ends.is_empty() {
            return Ok(());
        }
        let o = self.o;
        let amount = match o.amount {
            Amount::Either => "SIZE/OFF",
            Amount::Size => "SIZE",
            Amount::Offset => "OFFSET",
        };
        let headings = [
            ("COMMAND", true),
            ("PID", true),
            ("TID", self.tasks),
            ("TASKCMD", self.tasks),
            ("PPID", o.parent),
            ("PGID", o.group),
            ("USER", true),
            ("FD", true),
            ("TYPE", true),
            ("FILE-FLAG", o.flags.is_some()),
            ("DEVICE", true),
            (amount, true),
            ("NLINK", o.links),
            ("NODE", true),
        ];
        let mut widths: Vec<usize> = headings.iter().map(|(name, _)| name.len()).collect();
        for row in self.rows() {
            for (width, cell) in widths.iter_mut().zip(row) {
                *width = (*width).max(cell.len());
            }
        }
        let descriptor = widths[DESCRIPTOR] - 2;
        let mut line = Vec::new();
        for (index, (name, shown)) in headings.iter().enumerate() {
            let width = widths[index];
            match index {
                _ if !shown => (),
                0 => write!(line, "{name:width$}")?,
                3 => write!(line, " {name:width$}")?,
                DESCRIPTOR => write!(line, " {name:>descriptor$}  ")?,
                _ => write!(line, " {name:>width$}")?,
            }
        }
        line.extend(b" NAME\n");
        out.write_all(&line)?;
        for row in self.rows() {
            line.clear();
            let [cells @ .., name] = &row;
            for (index, cell) in cells.iter().enumerate() {
                if !headings[index].1 {
                    continue;
                }
                if index > 0 {
                    line.push(b' ');
                }
                let pad = widths[index].saturating_sub(cell.len());
                // COMMAND and TASKCMD are flush left.
                let left = matches!(index, 0 | 3);
                line.resize(line.len() + if left { 0 } else { pad }, b' ');
                line.extend_from_slice(cell);
                line.resize(line.len() + if left { pad } else { 0 }, b' ');
            }
            line.push(b' ');
            line.extend_from_slice(name);
            line.push(b'\n');
            out.write_all(&line)?;
        }
        Ok(())
    }
}
