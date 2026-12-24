//! Explicit getline and the rule loop consume the same ARGV cursor.
//! Redirected getline uses a separate reader and never advances NR or FNR.
use super::{
    cli,
    code::{Source, Target, ARGC, ARGIND, ARGV, ERRNO, FILENAME, FNR, NR, RT},
    program_name,
    record::non_decimal,
    streams::Reader,
    table::Look,
    value::Value,
    vm::{Place, Vm},
    ByteSlice, Failure, Flow, OsStr, OsStrExt, Res,
};
use Value::{Arr, Num};

#[derive(Default)]
pub(super) struct InputFiles {
    index: usize,
    opened: bool,
    reader: Option<Reader>,
}

impl Vm {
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
                if let Some((k, v)) = cli::assignment(&path, self.cfg.bytes) {
                    self.set(&k, Value::input(&v))?;
                    continue;
                }
            }
            if self.cfg.sandbox && self.cfg.args.get(i) != Some(&path) {
                return Err("opening new files not allowed in sandbox mode".into());
            }
            self.globals[ARGIND as usize] = Num(i as f64);
            return Ok(Some(path));
        }
        Ok((!self.input.opened).then(|| "-".into()))
    }
    pub(super) fn end_file(&mut self) -> Res<()> {
        if self.input.reader.take().is_some() {
            self.run(self.code.end_file)?;
        }
        Ok(())
    }
    /// Read the next record of the input files into the scratch buffer.
    pub(super) fn next_record(&mut self) -> Res<bool> {
        loop {
            if let Some(reader) = &mut self.input.reader {
                let next = reader.next(&self.separator, self.cfg.bytes, &mut self.scratch)?;
                if let Some(rt) = next {
                    self.globals[RT as usize] = rt;
                    for slot in [NR, FNR] {
                        let n = &mut self.globals[slot as usize];
                        *n = Num(n.num() + 1.);
                    }
                    return Ok(true);
                }
                self.end_file()?;
            }
            let Some(path) = self.next_path()? else {
                return Ok(false);
            };
            self.input.opened = true;
            if !self.cfg.traditional
                && path != b"-"
                && std::path::Path::new(OsStr::from_bytes(&path)).is_dir()
            {
                eprintln!(
                    "{}: warning: command line argument `{}' is a directory: skipped",
                    program_name(&self.cfg),
                    path.diagnostic()
                );
                continue;
            }
            self.globals[FILENAME as usize] = Value::text(&path);
            self.globals[FNR as usize] = Num(0.);
            let reader = Reader::open(&path);
            let why = match &reader {
                Err(Flow::Fail(e)) => e.text().to_owned(),
                _ => String::new(),
            };
            self.globals[ERRNO as usize] = Value::text(why.as_bytes());
            match self.run(self.code.begin_file) {
                Err(Flow::NextFile) => continue,
                r => r?,
            }
            self.input.reader =
                Some(reader.map_err(|_| Flow::Fail(Box::new(Failure::Open(path, why))))?);
        }
    }
    /// Run getline. The operands on the stack are a file or command, and
    /// below it nothing; those of TARGET are on top.
    pub(super) fn getline(&mut self, source: Source, target: Option<Target>) -> Res<f64> {
        // The place is found even if there is nothing to put there.
        let place = target.map(|t| self.place(t)).transpose()?;
        if let Some(item @ Place::Item(..)) = &place {
            self.read(item)?;
        }
        let found = if source == Source::Main {
            self.next_record()
        } else {
            let path = self.pop();
            if self.cfg.sandbox {
                return Err("redirection not allowed in sandbox mode".into());
            }
            let path = self.text(&path)?;
            let mut out = std::mem::take(&mut self.scratch);
            let next = self
                .streams
                .reader(source, &path)
                .and_then(|r| r.next(&self.separator, self.cfg.bytes, &mut out));
            self.scratch = out;
            next.map(|rt| match rt {
                Some(rt) => {
                    self.globals[RT as usize] = rt;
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
                        let mut v = Value::input(&self.scratch);
                        if self.cfg.non_decimal {
                            v = non_decimal(v);
                        }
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
            Err(Flow::Fail(e)) if matches!(*e, Failure::Error(_)) => {
                self.globals[ERRNO as usize] = Value::text(e.text().as_bytes());
                Ok(-1.)
            }
            Err(f) => Err(f),
        }
    }
}
