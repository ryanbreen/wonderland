//! GNU cpio manual, Options. The modes that refuse an option, and the words
//! they use, are from the reference's diagnostics.
use super::*;
use std::cell::RefCell;
use std::fs::File;
use std::io::{BufRead, Seek, SeekFrom};

/// What an option is called in messages, and the modes it means nothing in.
const REFUSED: &[(&str, &str, &[u8])] = &[
    ("swap", "--swap-bytes (--swap)", b"cp"),
    ("swap-bytes", "--swap-bytes (--swap)", b"cp"),
    ("swap-halfwords", "--swap-halfwords (--swap)", b"cp"),
    ("I", "-I", b"c"),
    ("O", "-O", b"x"),
    ("to-stdout", "--to-stdout", b"cp"),
    ("append", "--append", b"xp"),
    ("link", "--link", b"cx"),
    ("make-directories", "--make-directories", b"c"),
    (
        "preserve-modification-time",
        "--preserve-modification-time",
        b"c",
    ),
    ("no-preserve-owner", "--no-preserve-owner", b"c"),
    ("sparse", "--sparse", b"c"),
    ("unconditional", "--unconditional", b"c"),
    ("renumber-inodes", "--renumber-inodes", b"xp"),
    ("device-independent", "--renumber-inodes", b"xp"),
    ("reproducible", "--renumber-inodes", b"xp"),
    ("ignore-devno", "--ignore-devno", b"xp"),
    ("reset-access-time", "--reset", b"x"),
    ("dereference", "--dereference", b"x"),
    ("no-absolute-filenames", "--no-absolute-pathnames", b"p"),
    ("list", "--list", b"cp"),
    ("rename-batch-file", "--rename-batch-file", b"cp"),
];

/// The options that only cpio has.
#[derive(Default)]
pub struct Settings {
    mode: Option<u8>,
    used: Vec<&'static str>,
    patterns: Vec<Vec<u8>>,
    force_local: bool,
    pub(crate) block: Option<u64>,
    /// The directory that copy-pass mode writes to.
    pub target: Vec<u8>,
    pub append: bool,
    /// Where new members go in an archive that grows, and the first new inode.
    pub resume: Option<(u64, u64)>,
    pub relative: bool,
    pub link: bool,
    pub nonmatching: bool,
    pub rename: bool,
    dots: bool,
    swap_bytes: bool,
    swap_words: bool,
    tty: RefCell<Option<io::BufReader<File>>>,
    /// The new names, one line for each member.
    names: Option<RefCell<io::BufReader<File>>>,
}

fn misuse(text: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!(
        "{text}\nTry 'cpio --help' or '/usr/bin/cpio --usage' for more information."
    ))
}

/// The long option, or our own name, for an option letter.
pub fn letter(c: u8) -> Option<&'static str> {
    Some(match c {
        b'0' => "null",
        b'A' => "append",
        b'B' => "B",
        b'C' => "io-size",
        b'D' => "directory",
        b'E' => "pattern-file",
        b'F' => "file",
        b'H' => "format",
        b'I' => "I",
        b'L' => "dereference",
        b'M' => "message",
        b'O' => "O",
        b'R' => "owner",
        b'S' => "swap-halfwords",
        b'V' => "dot",
        b'W' => "warning",
        b'a' => "reset-access-time",
        b'b' => "swap",
        b'c' => "c",
        b'd' => "make-directories",
        b'f' => "nonmatching",
        b'i' => "extract",
        b'l' => "link",
        b'm' => "preserve-modification-time",
        b'n' => "numeric-uid-gid",
        b'o' => "create",
        b'p' => "pass-through",
        b'r' => "rename",
        b's' => "swap-bytes",
        b't' => "list",
        b'u' => "unconditional",
        b'v' => "verbose",
        _ => return None,
    })
}

fn format(value: &[u8]) -> Result<Format> {
    Ok(match value {
        b"newc" | b"NEWC" => Format::Newc,
        b"crc" | b"CRC" => Format::Crc,
        b"odc" | b"ODC" => Format::Odc,
        b"bin" | b"BIN" => Format::Bin,
        b"tar" | b"TAR" | b"ustar" | b"USTAR" | b"hpodc" | b"HPODC" | b"hpbin" | b"HPBIN" => {
            let shown = String::from_utf8_lossy(value);
            let text = format!("archive format `{shown}' is not supported");
            return Err(io::Error::other(text));
        }
        _ => {
            let shown = String::from_utf8_lossy(value);
            return Err(misuse(format!(
                "invalid archive format `{shown}'; valid formats are:\n\
                 crc newc odc bin ustar tar (all-caps also recognized)"
            )));
        }
    })
}

/// One line, unless it is empty.
fn answer(input: &mut impl BufRead) -> Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    let limit = PATH_LIMIT as u64 + 1;
    let count = input.take(limit).read_until(b'\n', &mut line)?;
    if line.last() == Some(&b'\n') {
        line.pop();
    } else if count as u64 == limit {
        // The rest of a line that is too long is not the next name.
        input.skip_until(b'\n')?;
    }
    Ok((!line.is_empty()).then_some(line))
}

impl Options {
    /// Take an option of cpio. Return false when there is no such option.
    pub fn cpio_option(
        &mut self,
        key: &'static str,
        arg: &mut dyn FnMut() -> Result<Vec<u8>>,
    ) -> Result<bool> {
        let c = &mut self.cpio;
        let mut mode = |op| match c.mode.replace(op) {
            None => Ok(()),
            Some(_) => Err(misuse("Mode already defined")),
        };
        match key {
            "create" => mode(b'c')?,
            "extract" => mode(b'x')?,
            "pass-through" => mode(b'p')?,
            "B" => c.block = Some(5120),
            "block-size" | "io-size" => {
                let unit = if key == "io-size" { 1 } else { 512 };
                // Like the reference, take the number at the start.
                let value = arg()?;
                let count = value.iter().take_while(|c| c.is_ascii_digit()).count();
                let value = digits(&value[..count], 10).ok().filter(|&n| n > 0);
                c.block = value.and_then(|n| n.checked_mul(unit));
                if c.block.is_none() {
                    return Err(misuse("invalid block size"));
                }
            }
            "force-local" => c.force_local = true,
            "pattern-file" => c.patterns.push(arg()?),
            // Volumes never end, and remote archives are refused.
            "message" | "rsh-command" => drop(arg()?),
            "warning" => {
                let value = arg()?;
                if !matches!(&value[..], b"none" | b"truncate" | b"all") {
                    let shown = String::from_utf8_lossy(&value);
                    let text = format!("Invalid value for --warning option: {shown}");
                    return Err(misuse(text));
                }
            }
            "append" => c.append = true,
            "link" => c.link = true,
            "nonmatching" => c.nonmatching = true,
            "rename" => c.rename = true,
            "rename-batch-file" => {
                let name = arg()?;
                let file = File::open(path(&name)).map_err(|e| {
                    let why = bu_diag::file_error(&e);
                    report(&[b"cpio: ", &name, b": Cannot open: ", why.as_bytes(), b"\n"])
                })?;
                c.names = Some(RefCell::new(io::BufReader::new(file)));
            }
            "dot" => c.dots = true,
            "swap" => (c.swap_bytes, c.swap_words) = (true, true),
            "swap-bytes" => c.swap_bytes = true,
            "swap-halfwords" => c.swap_words = true,
            "absolute-filenames" => (self.absolute, c.relative) = (true, false),
            "no-absolute-filenames" => (self.absolute, c.relative) = (false, true),
            "file" | "I" | "O" => self.archive = arg()?,
            "c" => self.format = Some(Format::Odc),
            "format" => self.format = Some(format(&arg()?)?),
            "directory" => self.enter(&arg()?),
            "owner" => self.owner(&arg()?)?,
            "list" => {}
            "verbose" => self.verbose(),
            "quiet" => self.quiet = true,
            "null" => self.null = true,
            "make-directories" => self.parents = true,
            "preserve-modification-time" => self.times = true,
            "reset-access-time" => self.metadata.preserve(None)?,
            "dereference" => self.dereference = true,
            "numeric-uid-gid" => self.numeric = true,
            "to-stdout" => self.extraction.stdout = true,
            "only-verify-crc" => self.verify = true,
            "no-preserve-owner" => self.no_owner = true,
            "sparse" => self.sparse = true,
            "unconditional" => self.unconditional = true,
            "renumber-inodes" => self.renumber = true,
            "ignore-devno" => self.ignore_dev = true,
            "ignore-dirnlink" => self.ignore_dirnlink = true,
            "reproducible" | "device-independent" => {
                self.ignore_dev = true;
                self.ignore_dirnlink = true;
                self.renumber = true;
            }
            _ => return Ok(false),
        }
        self.cpio.used.push(key);
        Ok(true)
    }

    /// Set the owner from USER, USER:GROUP, USER:, or :GROUP. A dot can stand
    /// for the colon, except within a login name.
    fn owner(&mut self, spec: &[u8]) -> Result<()> {
        let fail = |why: &str| misuse(format!("{}: {why}", String::from_utf8_lossy(spec)));
        let name = std::ffi::OsStr::from_bytes;
        let mut at = spec.iter().position(|&c| c == b':');
        if at.is_none() && chown::user(name(spec)).is_none() {
            at = spec.iter().position(|&c| c == b'.');
        }
        let user = &spec[..at.unwrap_or(spec.len())];
        let group = at.map(|n| &spec[n + 1..]);
        if user.is_empty() && group.is_none_or(<[u8]>::is_empty) {
            return Err(fail("can not omit both user and group"));
        }
        if !user.is_empty() {
            let (uid, login) = chown::user(name(user)).ok_or_else(|| fail("invalid user"))?;
            self.uid = Some(uid);
            if group.is_some_and(<[u8]>::is_empty) {
                let named = !user[0].is_ascii_digit() && user[0] != b'+';
                self.gid = login.filter(|_| named);
                if self.gid.is_none() {
                    return Err(fail("cannot get the login group of a numeric UID"));
                }
            }
        }
        if let Some(group) = group.filter(|g| !g.is_empty()) {
            self.gid = Some(chown::group(name(group)).ok_or_else(|| fail("invalid group"))?);
        }
        Ok(())
    }

    /// Check the options together once all are known.
    pub fn finish_cpio(&mut self) -> Result<()> {
        let list = self.cpio.used.contains(&"list");
        let Some(mode) = self.cpio.mode.or(list.then_some(b'x')) else {
            return Err(misuse("You must specify one of -oipt options."));
        };
        for (key, shown, modes) in REFUSED {
            if self.cpio.used.contains(key) && modes.contains(&mode) {
                let mode = match mode {
                    b'c' => "create",
                    b'x' => "extract",
                    _ => "pass-through",
                };
                return Err(misuse(format!("{shown} is meaningless with --{mode}")));
            }
        }
        self.op = if list { b't' } else { mode };
        if self.no_owner && (self.uid.is_some() || self.gid.is_some()) {
            return Err(misuse("--no-preserve-owner cannot be used with --owner"));
        }
        if !self.cpio.force_local {
            tar::volume::local(&self.archive)?;
        }
        match mode {
            b'x' => {
                for file in std::mem::take(&mut self.cpio.patterns) {
                    let data = std::fs::read(path(&file)).map_err(|e| {
                        let why = bu_diag::file_error(&e);
                        report(&[b"cpio: ", &file, b": Cannot open: ", why.as_bytes(), b"\n"])
                    })?;
                    for line in data.split(|&c| c == b'\n').filter(|line| !line.is_empty()) {
                        self.operand(line.to_vec(), true)?;
                    }
                }
            }
            b'c' => {
                if !self.files.is_empty() {
                    return Err(misuse("Too many arguments"));
                }
                if self.cpio.append && self.archive == b"-" {
                    let text = "--append is used but no archive file name is given \
                                (use -F or -O options)";
                    return Err(misuse(text));
                }
            }
            _ => {
                if self.format.is_some() {
                    let text = "Archive format is not specified in copy-pass mode \
                                (use --format option)";
                    return Err(misuse(text));
                }
                if self.cpio.used.contains(&"file") {
                    let text = "-F can be used only with --create or --extract";
                    return Err(io::Error::other(text));
                }
                let target = self
                    .files
                    .pop()
                    .ok_or_else(|| misuse("Not enough arguments"))?;
                if !self.files.is_empty() {
                    return Err(misuse("Too many arguments"));
                }
                self.cpio.target = target.name().to_vec();
                // These are the caller's own files, so set-ID bits stay.
                self.preserve = true;
            }
        }
        Ok(())
    }

    /// Find where an archive that grows ends, and take over its format.
    pub fn resume(&mut self) -> Result<()> {
        let file = File::open(path(&self.archive)).map_err(|e| self.unopened(e))?;
        let mut input = Input {
            inner: io::BufReader::new(file),
            pos: 0,
            header: 0,
            reach: 0,
        };
        let mut inode = 0;
        let end = loop {
            let Some(e) = next(&mut input, &mut self.format).map_err(short)? else {
                // Junk in front of the end marker stays. It can be a damaged member.
                break input.header;
            };
            inode = inode.max(e.id.1 + 1);
            let align = self.format.unwrap_or(Format::Bin).align();
            skip(&mut input, e.stored + pad(e.stored, align)).map_err(short)?;
        };
        // New members go where the end marker is. Another archive after it, as in a
        // Linux initramfs, would be lost, so only padding may follow.
        let mut rest = [0; 16384];
        loop {
            let n = input.read(&mut rest)?;
            if n == 0 {
                break;
            }
            if rest[..n].iter().any(|&b| b != 0) {
                let text = b": Cannot append: more data follows the end of the archive\n";
                return Err(report(&[b"cpio: ", &reporting::named(&self.archive), text]));
            }
        }
        self.cpio.resume = Some((end, inode));
        Ok(())
    }

    /// Open the archive that `resume` measured, without its end marker.
    pub fn reopen(&self, end: u64) -> Result<File> {
        let mut file = File::options()
            .write(true)
            .open(path(&self.archive))
            .map_err(|e| self.unopened(e))?;
        file.set_len(end)?;
        file.seek(SeekFrom::Start(end))?;
        Ok(file)
    }

    /// Mark a file as done, with -V.
    pub fn dot(&self, end: bool) {
        if self.cpio.dots {
            let _ = io::stderr().write_all(if end { b"\n" } else { b"." });
        }
    }

    /// Say how many archive blocks went by.
    pub fn blocks(&self, bytes: u64) {
        self.dot(true);
        if !self.quiet {
            let count = bytes.div_ceil(self.cpio.block.unwrap_or(512));
            let plural = if count == 1 { "" } else { "s" };
            let _ = writeln!(io::stderr(), "{count} block{plural}");
        }
    }

    /// Ask on the terminal, or a list, for the name to extract a member as. An
    /// empty answer, or the end of the list, leaves the member out.
    pub fn renamed(&self, name: Vec<u8>) -> Result<Option<Vec<u8>>> {
        if let (Some(names), b'x') = (&self.cpio.names, self.op) {
            return answer(&mut *names.borrow_mut());
        }
        if !self.cpio.rename || self.op != b'x' {
            return Ok(Some(name));
        }
        let fail = |e| io::Error::other(format!("/dev/tty: {}", bu_diag::file_error(&e)));
        let mut slot = self.cpio.tty.borrow_mut();
        if slot.is_none() {
            let file = File::options()
                .read(true)
                .write(true)
                .open("/dev/tty")
                .map_err(fail)?;
            *slot = Some(io::BufReader::new(file));
        }
        let Some(tty) = slot.as_mut() else {
            return Ok(None);
        };
        let prompt = [b"rename ", &reporting::named(&name)[..], b" -> "].concat();
        tty.get_ref().write_all(&prompt).map_err(fail)?;
        answer(tty).map_err(fail)
    }

    /// The data of a member with its bytes and halfwords in the order asked for.
    pub fn swapped<'a>(&self, e: &Entry, inner: &'a mut dyn Read) -> Swapped<'a> {
        let mut order = Swapped {
            inner,
            words: self.cpio.swap_words,
            bytes: self.cpio.swap_bytes,
            group: [0; 4],
            ready: 0..0,
        };
        for (on, unit, what) in [
            (&mut order.words, 4, "halfwords"),
            (&mut order.bytes, 2, "bytes"),
        ] {
            if *on && !e.stored.is_multiple_of(unit) {
                *on = false;
                report(&[
                    format!("cpio: cannot swap {what} of ").as_bytes(),
                    &reporting::named(&e.name),
                    format!(": odd number of {what}\n").as_bytes(),
                ]);
            }
        }
        order
    }
}

/// An archive that ends early is an error of its own.
fn short(e: io::Error) -> io::Error {
    match e.kind() {
        io::ErrorKind::UnexpectedEof => bad("premature end of file"),
        _ => e,
    }
}

pub struct Swapped<'a> {
    inner: &'a mut dyn Read,
    words: bool,
    bytes: bool,
    group: [u8; 4],
    ready: std::ops::Range<usize>,
}
impl Read for Swapped<'_> {
    fn read(&mut self, out: &mut [u8]) -> Result<usize> {
        if !self.words && !self.bytes {
            return self.inner.read(out);
        }
        if self.ready.is_empty() {
            let mut len = 0;
            while len < 4 {
                match self.inner.read(&mut self.group[len..])? {
                    0 => break,
                    n => len += n,
                }
            }
            if self.bytes {
                self.group.swap(0, 1);
                self.group.swap(2, 3);
            }
            if self.words {
                self.group.rotate_left(2);
            }
            self.ready = 0..len;
        }
        let n = out.len().min(self.ready.len());
        out[..n].copy_from_slice(&self.group[self.ready.start..][..n]);
        self.ready.start += n;
        Ok(n)
    }
}

/// Write zeros as holes, one page at a time.
pub fn write_sparse(r: &mut impl Read, file: &mut File, size: u64) -> Result<()> {
    let mut page = [0; 4096];
    let mut left = size;
    while left > 0 {
        let part = &mut page[..left.min(4096) as usize];
        r.read_exact(part)?;
        if part.iter().all(|&b| b == 0) {
            file.seek(SeekFrom::Current(part.len() as i64))?;
        } else {
            file.write_all(part)?;
        }
        left -= part.len() as u64;
    }
    file.set_len(size)
}
