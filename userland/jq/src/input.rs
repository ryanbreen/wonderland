//! The inputs of a program: values, lines, or events from files or standard input.
use crate::operate::{Result, Stop};
use crate::print::Style;
use crate::read::{Reader, Source};
use crate::value::Value;
use bu_sys::errno::reason;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::File;
use std::io::{ErrorKind, Read, Write};

/// What an input is made of.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Json,
    Lines,
    Events,
}

/// The files of the command line, one after another.
struct Files {
    names: VecDeque<OsString>,
    open: Option<Box<dyn Read>>,
    /// The name of the last one that was opened. Standard input has none.
    name: Option<OsString>,
    /// Whether anything was asked for.
    begun: bool,
    is_new: bool,
    failed: bool,
}
impl Files {
    fn next(&mut self) -> Option<()> {
        self.open = None;
        while let Some(name) = self.names.pop_front() {
            self.is_new = true;
            if name == "-" {
                self.name = None;
                match bu_sys::stdin_file() {
                    Ok(file) => self.open = Some(Box::new(file)),
                    Err(error) => {
                        self.fail(&format!("Could not open -: {}", reason(&error)));
                        continue;
                    }
                }
                return Some(());
            }
            match File::open(&name) {
                Ok(file) => {
                    self.open = Some(Box::new(file));
                    self.name = Some(name);
                    return Some(());
                }
                Err(error) => {
                    let name = name.to_string_lossy();
                    self.fail(&format!("Could not open file {name}: {}", reason(&error)));
                }
            }
        }
        None
    }
    fn fail(&mut self, message: &str) {
        self.failed = true;
        bu_sys::eprintln!("jq: error: {message}");
    }
}
impl Source for Files {
    fn read(&mut self, buffer: &mut [u8]) -> usize {
        self.begun = true;
        loop {
            if self.open.is_none() && self.next().is_none() {
                return 0;
            }
            let Some(file) = &mut self.open else { continue };
            match file.read(buffer) {
                Ok(0) => {}
                Ok(count) => return count,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => self.fail(&reason(&error)),
            }
            self.open = None;
        }
    }
    fn is_new(&mut self) -> bool {
        std::mem::take(&mut self.is_new)
    }
}

pub struct Inputs {
    reader: Reader<Files>,
    form: Form,
    /// Whether an error in the text is an event too.
    report: bool,
    /// All inputs are one array, or one string.
    slurp: bool,
    done: bool,
}

impl Inputs {
    /// Without names, standard input is read.
    pub fn new(names: Vec<OsString>, form: Form, slurp: bool, records: bool, report: bool) -> Self {
        let names = if names.is_empty() { vec!["-".into()] } else { names };
        let files = Files {
            names: names.into(),
            open: None,
            name: None,
            begun: false,
            is_new: false,
            failed: false,
        };
        let mut reader = Reader::new(files);
        reader.records = records;
        Self { reader, form, report, slurp, done: false }
    }

    /// The next input. An error in the text is one that a program can catch.
    pub fn next(&mut self) -> Result<Option<Value>> {
        if !self.slurp {
            return self.one();
        }
        if std::mem::replace(&mut self.done, true) {
            self.reader.source.begun = false;
            return Ok(None);
        }
        if self.form == Form::Lines {
            return Ok(Some(self.reader.rest()));
        }
        let mut all = Vec::new();
        while let Some(value) = self.one()? {
            all.push(value);
        }
        Ok(Some(all.into()))
    }

    #[inline]
    fn one(&mut self) -> Result<Option<Value>> {
        loop {
            let next = match self.form {
                Form::Json => self.reader.value(),
                Form::Lines => Ok(self.reader.line()),
                Form::Events => self.reader.event(),
            };
            let Err(message) = next else { return Ok(next.unwrap_or_default()) };
            // What a file that could not be read left open was told already.
            if self.reader.source.failed && message.contains(" at EOF at ") {
                return Ok(None);
            }
            if self.report {
                let place = self.reader.place();
                self.form = Form::Json;
                self.report = false;
                self.reader.records = false;
                self.reader.rest();
                return Ok(Some(vec![message.into(), place].into()));
            }
            if !self.reader.records {
                self.reader.skip();
                return Err(Stop::Error(message.into()));
            }
            let cut = message.contains("runcated") || message.contains(" at EOF at ");
            let more = if cut { "" } else { " (need RS to resync)" };
            bu_sys::eprintln!("jq: ignoring parse error: {message}{more}");
        }
    }

    /// The name of the file that is being read.
    pub fn file_name(&self) -> Value {
        match &self.reader.source.name {
            Some(name) => name.as_encoded_bytes().into(),
            None => Value::Null,
        }
    }
    pub fn line_number(&mut self) -> usize {
        self.reader.line_number(self.form != Form::Lines)
    }
    /// Where an error is, as far as anybody can tell.
    pub fn place(&mut self) -> String {
        let source = &self.reader.source;
        if !source.begun {
            return "<unknown>".into();
        }
        let name = source.name.as_ref().map_or("<stdin>".into(), |name| name.to_string_lossy());
        let name = name.into_owned();
        format!("{name}:{}", self.line_number())
    }
    pub fn failed(&self) -> bool {
        self.reader.source.failed
    }

}

/// Write a value to standard error: a string as it is, or JSON and what comes after it.
pub fn tell(value: &Value, after: &str) {
    if let Some(text) = value.text_bytes() {
        let _ = bu_sys::messages().write_all(text);
        return;
    }
    let mut line = Vec::new();
    Style::default().write(&mut line, value);
    line.extend_from_slice(after.as_bytes());
    let _ = bu_sys::messages().write_all(&line);
}
