//! Explicit getline and the rule loop consume the same ARGV cursor.
//! Redirected getline uses a separate reader and never advances NR or FNR.
use super::*;
use streams::Reader;

#[derive(Default)]
pub(super) struct InputFiles {
    index: usize,
    opened: bool,
    reader: Option<Reader>,
}

#[cfg(test)]
impl Vm {
    /// Read this before the files.
    pub(super) fn input_from(&mut self, data: Vec<u8>) {
        self.input.opened = true;
        self.input.reader = Some(Reader::memory(data));
    }
}

impl Evaluator<'_> {
    async fn hook(&mut self, which: Pattern) -> Res<()> {
        let program = self.program.clone();
        for (i, (p, b)) in program.rules.iter().enumerate() {
            if *p == which {
                if let Some(&at) = program.rule_at.get(i) {
                    self.count(at, 0);
                }
                self.block(b).await.map_err(|flow| {
                    let word = match flow {
                        Flow::Next => "next",
                        Flow::NextFile if which != Pattern::BeginFile => "nextfile",
                        flow => return flow,
                    };
                    let rule = match which {
                        Pattern::Begin => "BEGIN",
                        Pattern::End => "END",
                        Pattern::BeginFile => "BEGINFILE",
                        _ => "ENDFILE",
                    };
                    format!("`{word}' cannot be called from a `{rule}' rule").into()
                })?
            }
        }
        Ok(())
    }
    fn next_path(&mut self) -> Res<Option<Vec<u8>>> {
        while self.input.index + 1 < self.get("ARGC").num() as usize {
            self.input.index += 1;
            let i = self.input.index;
            let path = self.item("ARGV", &i.to_string()).text();
            if path.is_empty() {
                continue;
            }
            if !self.cfg.exec {
                if let Some(e) = cli::unqualified(&path, self.cfg.traditional) {
                    eprintln!("{}: {e}", self.cfg.name());
                } else if let Some((k, v)) = cli::assignment(&path, self.cfg.bytes) {
                    self.set(&k, Input(v));
                    continue;
                }
            }
            if self.cfg.sandbox && self.cfg.args.get(i) != Some(&path) {
                return Err("opening new files not allowed in sandbox mode".into());
            }
            self.set("ARGIND", Num(i as f64));
            return Ok(Some(path));
        }
        Ok((!self.input.opened).then(|| "-".into()))
    }
    async fn end_file(&mut self) -> Res<()> {
        if self.input.reader.take().is_some() {
            self.hook(Pattern::EndFile).await?
        }
        Ok(())
    }
    async fn main_record(&mut self) -> Res<Option<Vec<u8>>> {
        loop {
            if self.input.reader.is_none() {
                let Some(path) = self.next_path()? else {
                    return Ok(None);
                };
                self.input.opened = true;
                let file = std::path::Path::new(OsStr::from_bytes(&path));
                let directory = !self.cfg.traditional && path != b"-" && file.is_dir();
                let list = directory && self.cfg.modules.iter().any(|m| m == "readdir");
                self.set("FILENAME", Str(path.clone()));
                self.set("FNR", Num(0.));
                self.set("ERRNO", Str(Vec::new()));
                let reader = if list {
                    modules::listing(file)
                        .map(Reader::memory)
                        .map_err(|e| bu_diag::file_error(&e).into())
                } else {
                    Reader::open(&path)
                };
                if let Err(Flow::Error(msg)) = &reader {
                    self.set("ERRNO", Str(msg.as_bytes().to_vec()))
                } else if directory && !list {
                    self.set("ERRNO", Str("Is a directory".into()));
                }
                match self.hook(Pattern::BeginFile).await {
                    Err(Flow::NextFile) => {
                        if !directory || list {
                            self.input.reader = reader.ok();
                            self.end_file().await?;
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
                let mut reader = reader.map_err(|e| match e {
                    Flow::Error(why) => Flow::Open(path, why),
                    other => other,
                })?;
                reader.whole = self.cfg.modules.iter().any(|m| m == "readfile")
                    && matches!(self.global("PROCINFO"), Arr(a) if a.borrow().contains_key(b"readfile".as_slice()));
                self.input.reader = Some(reader);
            }
            let mut reader = self.input.reader.take().unwrap();
            let next = reader.next(self);
            self.input.reader = Some(reader);
            if let Some((s, rt)) = next? {
                self.set("RT", Str(rt));
                for k in ["NR", "FNR"] {
                    let n = self.get(k).num() + 1.;
                    self.set(k, Num(n))
                }
                return Ok(Some(s));
            }
            self.end_file().await?;
        }
    }
    pub(super) async fn getline(
        &mut self,
        target: Option<&Expr>,
        src: Option<&(String, Box<Expr>)>,
    ) -> Res<Value> {
        stack::boxed(self.stack, async move {
            let result = if let Some((op, e)) = src {
                if self.cfg.sandbox {
                    return Err("redirection not allowed in sandbox mode".into());
                }
                let path = self.eval_string(e).await?;
                let mut streams = std::mem::take(&mut self.streams);
                let record = streams.reader(op, &path).and_then(|r| r.next(self));
                self.streams = streams;
                record.map(|row| {
                    row.map(|(s, rt)| {
                        self.set("RT", Str(rt));
                        s
                    })
                })
            } else {
                self.main_record().await
            };
            match result {
                Ok(Some(s)) => {
                    match target {
                        Some(e) => self.assign(e, self.input_value(s)).await?,
                        None => self.record(s)?,
                    }
                    Ok(Num(1.))
                }
                Ok(None) => Ok(Num(0.)),
                Err(Flow::Error(e)) => {
                    self.set("ERRNO", Str(e.into_bytes()));
                    Ok(Num(-1.))
                }
                Err(f) => Err(f),
            }
        })
        .await
    }
    async fn rules(&mut self) -> Res<()> {
        self.hook(Pattern::Begin).await?;
        let program = self.program.clone();
        if program.rules.iter().all(|(p, _)| *p == Pattern::Begin) {
            return Ok(());
        }
        let mut active = vec![false; program.rules.len()];
        while let Some(s) = self.main_record().await? {
            self.record(s)?;
            for (i, (p, b)) in program.rules.iter().enumerate() {
                let at = program.rule_at.get(i).copied().unwrap_or_default();
                if matches!(p, Pattern::Always | Pattern::Test(_) | Pattern::Range(..)) {
                    self.count(at, 0);
                }
                let selected = match p {
                    Pattern::Always => true,
                    Pattern::Test(x) => self.eval(x).await?.truth(),
                    Pattern::Range(a, z) => {
                        let hit = active[i] || self.eval(a).await?.truth();
                        active[i] = hit && !self.eval(z).await?.truth();
                        hit
                    }
                    _ => false,
                };
                if selected {
                    self.count(at, 1);
                    match self.block(b).await {
                        Err(Flow::Next) => break,
                        Err(Flow::NextFile) => {
                            self.end_file().await?;
                            break;
                        }
                        r => r?,
                    }
                }
            }
        }
        Ok(())
    }
    pub(super) async fn run_rules(&mut self) -> Res<()> {
        match self.rules().await {
            Err(Flow::Exit) => (),
            r => r?,
        }
        match self.hook(Pattern::End).await {
            Err(Flow::Exit) => Ok(()),
            r => r,
        }
    }
}
