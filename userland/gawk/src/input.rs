//! Explicit getline and the rule loop consume the same ARGV cursor.
//! Redirected getline uses a separate reader and never advances NR or FNR.
use super::{
    cli,
    code::{Source, Target, ARGC, ARGIND, ARGV, ERRNO, FILENAME, FNR, NR, RT, SUBSEP},
    modules, pattern,
    streams::{full, nameless, Patience, Reader, Separator},
    table::Look,
    value::{prefix, whole, Value},
    vm::{Place, Vm},
    ByteSlice, Failure, Flow, OsStr, OsStrExt, Res,
};
use std::{io::Error, path::PathBuf};
use Value::{Arr, Num};

#[derive(Default)]
pub(super) struct InputFiles {
    index: usize,
    pub(super) opened: bool,
    /// The file last opened.
    path: Vec<u8>,
    /// Where its name starts, for editing in place.
    pub(super) folder: PathBuf,
    reader: Option<Reader>,
}

impl InputFiles {
    /// The last file, and its place in ARGV.
    pub(super) fn current(&self) -> (usize, &[u8]) {
        (self.index, &self.path)
    }
}

impl Vm {
    /// Read this before the files.
    #[cfg(test)]
    pub(super) fn input_from(&mut self, data: Vec<u8>) {
        self.input.opened = true;
        self.input.reader = Some(Reader::memory(data));
    }
    /// Run the rules at ENTRY that belong to KIND and not to a record.
    pub(super) fn hook(&mut self, entry: usize, kind: &str) -> Res<()> {
        let word = match self.run(entry) {
            Err(Flow::Next) => "next",
            Err(Flow::NextFile) if kind != "BEGINFILE" => "nextfile",
            r => return r,
        };
        Err(format!("`{word}' cannot be called from a `{kind}' rule").into())
    }
    fn next_path(&mut self) -> Res<Option<Vec<u8>>> {
        while self.input.index + 1 < self.globals[ARGC as usize].num() as usize {
            self.input.index += 1;
            let i = self.input.index;
            let path = match &self.globals[ARGV as usize] {
                Arr(a) => a
                    .borrow()
                    .get(Look::Int(i as i64))
                    .map_or_else(Vec::new, |v| v.plain().to_vec()),
                _ => Vec::new(),
            };
            if path.is_empty() {
                continue;
            }
            if !self.cfg.exec {
                if let Some(e) = cli::unqualified(&path, self.cfg.traditional) {
                    bu_sys::eprintln!("{}: {e}", self.cfg.name());
                } else if let Some((k, v)) = cli::assignment(&path, &self.cfg) {
                    let function = self.code.functions.iter().any(|f| f.name == k);
                    if function || cli::reserved(&path, &self.cfg) {
                        self.leave_line();
                        let what = if function { "function" } else { "gawk builtin" };
                        return Err(format!("cannot use {what} `{k}' as variable name").into());
                    }
                    self.hold_suffix()?;
                    self.set(&k, Value::input(&v))?;
                    continue;
                }
            }
            if self.cfg.sandbox && self.cfg.args.get(i) != Some(&path) {
                return Err(format!(
                    "cannot add a new file ({}) to ARGV in sandbox mode",
                    path.diagnostic()
                )
                .into());
            }
            if !self.cfg.traditional {
                self.globals[ARGIND as usize] = Num(i as f64);
            }
            return Ok(Some(path));
        }
        Ok((!self.input.opened).then(|| "-".into()))
    }
    /// Count a record.
    #[inline(always)]
    fn counted(&mut self) {
        for slot in [NR, FNR] {
            match &mut self.globals[slot as usize] {
                Num(n) => *n += 1.,
                n => *n = Num(n.num() + 1.),
            }
        }
    }
    /// Keep the text that ended a record.
    #[inline]
    fn ended_by(&mut self, text: Value) {
        if !self.cfg.traditional {
            // After the last record there may be nothing.
            let none = text.bytes().is_some_and(<[u8]>::is_empty);
            self.globals[RT as usize] = if none { Value::Blank } else { text };
        }
    }
    /// Keep the reason of a failure, or nothing, and the system's number for it. That is 0 for a
    /// reason of our own.
    pub(super) fn failed(&mut self, why: &str) {
        let Some(info) = self.settings() else { return };
        let says = |n: &i32| bu_diag::file_error(&Error::from_raw_os_error(*n)) == why;
        let mut numbers = 1..if why.is_empty() { 1 } else { 134 };
        let number = numbers.find(says).unwrap_or(0);
        info.borrow_mut().set(b"errno", Num(number.into()));
        self.globals[ERRNO as usize] = Value::text(why.as_bytes());
    }
    pub(super) fn end_file(&mut self) -> Res<()> {
        if self.input.reader.take().is_some() {
            self.hook(self.code.end_file, "ENDFILE")?;
        }
        Ok(())
    }
    /// Pass over the records that no pattern of the rules matches, as far as the text of the
    /// input files was read already. The last record there stays, since what it leaves behind
    /// can be seen in END. Whether the next record has a match for the only pattern.
    pub(super) fn sift(&mut self) -> bool {
        let (Some(reader), Separator::Byte(b'\n')) = (&mut self.input.reader, &self.separator)
        else {
            return false;
        };
        let lines = reader.lines();
        if lines.is_empty() {
            return false;
        }
        let sieve = match self.sieve.get() {
            Some(Some(sieve)) => sieve,
            Some(None) => return false,
            // It has to be made, which takes as long as the rules for a few records.
            None if lines.len() < 2048 => return false,
            None => {
                let patterns = self.code.sieve.iter();
                let patterns = patterns.map(|&i| &self.code.regexes[i as usize][..]);
                let sieve = pattern::Sieve::new(patterns, &self.cfg, self.icase);
                let sieve = sieve.filter(|_| !self.lint);
                match self.sieve.get_or_init(|| sieve) {
                    Some(sieve) => sieve,
                    None => return false,
                }
            }
        };
        let Some(at) = sieve.first(lines) else {
            return false;
        };
        let matched = at < lines.len() && self.code.sieve.len() == 1;
        // The rules do less for a record when they are told that their pattern matches.
        let least = if self.code.sieve.len() == 1 { 2 } else { 4 };
        if at > 0 {
            let passed = bu_sys::places::count(&lines[..at], b'\n') as f64;
            let slots = [NR, FNR].map(|slot| slot as usize);
            let counts = slots.map(|slot| match self.globals[slot] {
                Num(n) => whole(n + passed).filter(|_| whole(n).is_some()),
                _ => None,
            });
            let [Some(all), Some(here)] = counts else {
                // One at a time, these can be rounded in another way.
                return false;
            };
            for (slot, n) in slots.into_iter().zip([all, here]) {
                self.globals[slot] = Num(n as f64);
            }
            reader.pass(at);
            reader.weigh(passed as usize, least);
        } else {
            reader.weigh(0, least);
        }
        matched
    }
    /// Take the next record of the input files, if that needs nothing but a look at what was read.
    #[inline(always)]
    pub(super) fn quick_record(&mut self) -> bool {
        let (Some(reader), Separator::Byte(byte)) = (&mut self.input.reader, &self.separator)
        else {
            return false;
        };
        let byte = *byte;
        let Some((buf, part, ascii)) = reader.quick(byte) else {
            return false;
        };
        self.record.point(buf, part, ascii);
        if !self.cfg.traditional {
            self.globals[RT as usize].become_byte(byte);
        }
        self.counted();
        true
    }
    /// Read the next record of the input files into the scratch buffer.
    pub(super) fn next_record(&mut self) -> Res<bool> {
        loop {
            if let Some(reader) = &mut self.input.reader {
                let next = reader.next(&self.separator, self.cfg.bytes, &mut self.scratch)?;
                if let Some(rt) = next {
                    self.ended_by(rt);
                    self.counted();
                    return Ok(true);
                }
                self.end_file()?;
            }
            let Some(path) = self.next_path()? else {
                return Ok(false);
            };
            self.input.opened = true;
            let file = std::path::Path::new(OsStr::from_bytes(&path));
            let stdin = path == b"-" || path == b"/dev/stdin";
            let directory = !self.cfg.traditional
                && if stdin {
                    bu_sys::stdin_file()
                        .and_then(|f| f.metadata())
                        .is_ok_and(|m| m.is_dir())
                } else {
                    file.is_dir()
                };
            let loaded = |module: &str| self.cfg.modules.iter().any(|m| m == module);
            let list = directory && !stdin && loaded("readdir");
            let whole = loaded("readfile");
            let reader = if list {
                modules::listing(file)
                    .map(Reader::memory)
                    .map_err(|e| bu_diag::file_error(&e).into())
            } else {
                let links = self.streams.links;
                self.with_room(|vm| vm.streams.with_room(false, |_| Reader::open(&path, links)))?
            };
            let why = match &reader {
                Err(Flow::Fail(e)) => e.text().to_owned(),
                _ if directory && !list => "Is a directory".to_owned(),
                _ => String::new(),
            };
            self.globals[FILENAME as usize] = Value::text(&path);
            self.globals[FNR as usize] = Num(0.);
            self.failed(&why);
            self.input.path.clone_from(&path);
            if self.cfg.inplace.is_some() {
                self.input.folder = self.folder()?;
            }
            if self.code.has_begin_file {
                // The rule finds an empty record.
                self.set_record(&mut Vec::new());
            }
            let begun = self.hook(self.code.begin_file, "BEGINFILE");
            if matches!(begun, Err(Flow::NextFile | Flow::Exit)) {
                self.skip_edit()?;
            }
            match begun {
                Err(Flow::NextFile) => {
                    if !directory || list {
                        self.input.reader = reader.ok();
                        self.end_file()?;
                    }
                    continue;
                }
                r => r?,
            }
            if directory && !list {
                self.warn(&format!(
                    "command line argument `{}' is a directory: skipped",
                    path.diagnostic()
                ));
                continue;
            }
            if self.cfg.traditional
                && !stdin
                && std::path::Path::new(OsStr::from_bytes(&path)).is_dir()
            {
                let why = "Is a directory".to_owned();
                return Err(Flow::Fail(Box::new(Failure::Open(path, why))));
            }
            if self.lint && !stdin {
                self.empty_input(&path)?;
            }
            let patience = self.patience(&path);
            let mut reader = reader.map_err(|_| {
                Flow::Fail(Box::new(if stdin {
                    Failure::Write(format!("error reading input file `-': {why}"))
                } else {
                    Failure::Open(path, why)
                }))
            })?;
            reader.whole = whole
                && self
                    .settings()
                    .is_some_and(|a| a.borrow().get(Look::Bytes(b"readfile")).is_some());
            reader.patience = Some(patience);
            self.input.reader = Some(reader);
        }
    }
    /// How long to wait for the input PATH.
    fn patience(&self, path: &[u8]) -> Patience {
        let between = self.globals[SUBSEP as usize].plain();
        let usual = std::env::var_os("GAWK_READ_TIMEOUT");
        Patience {
            info: self.settings().cloned(),
            limit: [path, b"READ_TIMEOUT"].join(&*between),
            again: [path, b"RETRY"].join(&*between),
            usual: usual.map_or(0., |text| prefix(text.as_bytes())),
        }
    }
    /// Run getline. The operands on the stack are a file or command, and
    /// below it nothing; those of TARGET are on top.
    pub(super) fn getline(&mut self, source: Source, target: Option<Target>) -> Res<f64> {
        // The place is found even if there is nothing to put there.
        let place = target.map(|t| self.place(t)).transpose()?;
        if let Some(item @ Place::Item(..)) = &place {
            self.look_at(item)?;
        }
        let found = if source == Source::Main {
            if self.refuses("getline") {
                return Ok(0.);
            }
            self.next_record()
        } else {
            let path = self.pop();
            if self.cfg.sandbox {
                return Err("redirection not allowed in sandbox mode".into());
            }
            let name = path;
            let path = self.text(&name)?;
            if path.is_empty() {
                return Err(nameless(match source {
                    Source::Pipe => "|",
                    Source::Coprocess => "|&",
                    _ => "<",
                }));
            }
            if self.lint {
                self.redirected(&name, &path, Err(source))?;
            }
            let mut out = std::mem::take(&mut self.scratch);
            let next = self.with_room(|vm| match vm.streams.reader(source, &path) {
                Ok(reader) if reader.patience.is_some() => {
                    reader.next(&vm.separator, vm.cfg.bytes, &mut out)
                }
                Ok(_) => {
                    let patience = vm.patience(&path);
                    vm.streams.reader(source, &path).and_then(|reader| {
                        reader.patience = Some(patience);
                        reader.next(&vm.separator, vm.cfg.bytes, &mut out)
                    })
                }
                Err(e) => Err(e),
            })?;
            self.scratch = out;
            if matches!(&next, Err(Flow::Fail(e)) if source == Source::Pipe && e.text() == full()) {
                let name = path.diagnostic();
                return Err(format!("cannot open pipe `{name}': {}", full()).into());
            }
            next.map(|rt| match rt {
                Some(rt) => {
                    self.ended_by(rt);
                    true
                }
                None => false,
            })
        };
        match found {
            Ok(false) => Ok(0.),
            Ok(true) => {
                match place {
                    Some(place) => {
                        let v = Value::input(&self.scratch);
                        self.write(place, v)?;
                    }
                    None => {
                        let mut text = std::mem::take(&mut self.scratch);
                        self.set_record(&mut text);
                        self.scratch = text;
                    }
                }
                Ok(1.)
            }
            Err(Flow::Fail(e)) if matches!(*e, Failure::Late(..)) => {
                self.failed(e.text());
                Ok(if matches!(*e, Failure::Late(_, true)) {
                    -2.
                } else {
                    -1.
                })
            }
            Err(Flow::Fail(e)) if source != Source::Main && matches!(*e, Failure::Error(_)) => {
                self.failed(e.text());
                Ok(-1.)
            }
            Err(f) => Err(f),
        }
    }
}
