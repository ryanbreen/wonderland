//! Questions, which a person answers on the terminal, and a script through a descriptor.
use crate::{stop, Gpg};
use bu_pgp::{
    files,
    say::{shown, Failure, Result},
};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{Read, Write},
    os::unix::ffi::OsStringExt,
    path::Path,
};

impl Gpg {
    /// The answer to a question, without the end of its line. None where there is no more input.
    pub fn ask(&self, kind: &str, word: &str, text: &str) -> Result<Option<OsString>> {
        let con = &self.con;
        con.flush();
        if let Some(from) = &self.set.commands {
            con.status(format!("{kind} {word}"));
            let line = line(&mut *files::input(from, true)?)?;
            if line.is_some() {
                con.status("GOT_IT");
            }
            return Ok(line);
        }
        if con.batch.get() {
            return Err(stop(con, "Sorry, we are in batchmode - can't get input"));
        }
        if self.set.no_tty {
            return Err(stop(
                con,
                "Sorry, no terminal at all requested - can't get input",
            ));
        }
        let open = File::options().read(true).write(true).open("/dev/tty");
        let mut terminal = open.map_err(|e| {
            let why = bu_diag::file_error(&e);
            stop(con, format_args!("cannot open '/dev/tty': {why}"))
        })?;
        terminal.write_all(text.as_bytes())?;
        line(&mut terminal)
    }
    /// A question that yes or no answers. No answer is no. Where --yes may answer it, whoever asks
    /// looks for that.
    pub fn agrees(&self, word: &str, text: &str) -> Result<bool> {
        if self.set.no {
            return Ok(false);
        }
        let own = self.ask("GET_BOOL", word, &format!("{text} (y/N) "))?;
        let own = own.map(OsString::into_vec).unwrap_or_default();
        Ok(own.eq_ignore_ascii_case(b"y") || own.eq_ignore_ascii_case(b"yes"))
    }
    /// The file that a result goes to: the one that was asked for, or else this one. Nothing is
    /// written over without a yes.
    pub fn place(&self, usual: Option<OsString>) -> Result<OsString> {
        let own = self.set.output.clone().or(usual);
        let mut own = own.unwrap_or_else(|| "-".into());
        loop {
            // What is no file, like a terminal or /dev/null, keeps nothing that could be lost.
            let special =
                own == "-" || self.set.special && own.as_encoded_bytes().starts_with(b"-&");
            if special || self.set.yes || !Path::new(&own).is_file() {
                return Ok(own);
            }
            let there = Failure::new("File exists", 33_587_235);
            if self.con.batch.get() && self.set.commands.is_none() {
                return Err(there);
            }
            let name = shown(own.as_encoded_bytes());
            if self.agrees(
                "openfile.overwrite.okay",
                &format!("File '{name}' exists. Overwrite?"),
            )? {
                return Ok(own);
            }
            let next = self.ask("GET_LINE", "openfile.askoutname", "Enter new filename: ")?;
            match next.filter(|own| !own.is_empty()) {
                Some(next) => own = next,
                None => return Err(there),
            }
        }
    }
    pub fn output(&self, usual: Option<OsString>) -> Result<Box<dyn Write>> {
        let own = self.place(usual)?;
        if own == "-" {
            self.con.verbose("writing to stdout");
        }
        files::output(OsStr::new(&own), self.set.special, &self.con)
    }
}
/// A line, byte by byte, so that whoever reads next finds the rest.
fn line(from: &mut dyn Read) -> Result<Option<OsString>> {
    let mut own = Vec::new();
    let mut byte = [0];
    loop {
        match from.read(&mut byte) {
            Ok(0) if own.is_empty() => return Ok(None),
            Ok(0) => break,
            Ok(_) if byte[0] == b'\n' => break,
            Ok(_) => own.push(byte[0]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
    let own = own.trim_ascii().to_vec();
    Ok(Some(OsString::from_vec(own)))
}
