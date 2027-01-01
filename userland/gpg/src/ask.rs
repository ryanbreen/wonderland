//! Questions, which a person answers on the terminal, and a script through a descriptor.
use crate::{stop, Desk, Gpg};
use bu_pgp::{
    files::{self, Target},
    say::{shown, Failure, Result},
};
use bu_secret::Secret;
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{Read, Write},
    os::unix::ffi::OsStringExt,
    path::Path,
};

impl Desk {
    /// The answer to a question, without the end of its line. None where there is no more input.
    pub fn ask(&self, kind: &str, word: &str, text: &str) -> Result<Option<OsString>> {
        let con = &self.con;
        con.flush();
        if self.set.commands.is_some() {
            con.status(format!("{kind} {word}"));
            let line = self.answer()?;
            if line.is_some() {
                con.status("GOT_IT");
            }
            return Ok(line.map(trimmed));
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
        Ok(line(&mut terminal)?.map(trimmed))
    }
    /// A question that yes or no answers. No answer is no. Where --yes may answer it, whoever asks
    /// looks for that.
    pub fn agrees(&self, word: &str, text: &str) -> Result<bool> {
        if self.set.no {
            return Ok(false);
        }
        let own = self.ask("GET_BOOL", word, &format!("{text} (y/N) "))?;
        let own = own.map(OsString::into_vec).unwrap_or_default();
        // Every guide to a first key says to answer O, for okay, to this one question.
        let words: &[&[u8]] = match word {
            "keygen.userid.cmd" => &[b"y", b"yes", b"o", b"okay"],
            _ => &[b"y", b"yes"],
        };
        Ok(words.iter().any(|word| own.eq_ignore_ascii_case(word)))
    }
    /// Whether the user allows the use of a key that wants to be asked for. Only a person can, or a
    /// script that answers in the place of one.
    pub fn allows(&self, text: &str) -> Result<bool> {
        let can = self.set.commands.is_some() || !(self.con.batch.get() || self.set.no_tty);
        Ok(can && self.agrees("keyuse.okay", text)?)
    }
}
impl Gpg {
    /// The file that a result goes to: the one that was asked for, or else this one. Nothing is
    /// written over without a yes.
    pub fn place(&self, usual: Option<OsString>) -> Result<OsString> {
        let own = self.set.output.clone().or(usual);
        let mut own = own.unwrap_or_else(|| "-".into());
        loop {
            // What is no file, like a terminal or /dev/null, keeps nothing that could be lost.
            let special =
                own == "-" || self.set.special && own.as_encoded_bytes().starts_with(b"-&");
            let asks = !(self.set.yes || self.set.dry_run);
            if special || !asks || !Path::new(&own).is_file() {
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
    /// What takes a result, which is nothing where only a look was asked for.
    pub fn target(&self, name: &OsStr) -> Result<Box<dyn Target>> {
        let is_file =
            name != "-" && !(self.set.special && name.as_encoded_bytes().starts_with(b"-&"));
        match self.set.dry_run && is_file {
            true => Ok(Box::new(files::Nowhere)),
            false => files::output(name, self.set.special, &self.con),
        }
    }
    pub fn output(&self, usual: Option<OsString>) -> Result<Box<dyn Target>> {
        let own = self.place(usual)?;
        if own == "-" {
            self.con.verbose("writing to stdout");
        }
        self.target(&own)
    }
}
impl Desk {
    /// The next line of the script that answers. The one after that is for the next question.
    pub fn answer(&self) -> Result<Option<Secret>> {
        let mut answers = self.answers.borrow_mut();
        let from = match (&mut *answers, &self.set.commands) {
            (Some(own), _) => own,
            (None, Some(name)) => answers.insert(files::input(name, true)?),
            _ => return Ok(None),
        };
        line(&mut **from)
    }
}
/// A line, byte by byte, so that whoever reads next finds the rest.
pub fn line(from: &mut dyn Read) -> Result<Option<Secret>> {
    // It may be a secret, of which no copy stays where it does not grow.
    let mut own = Vec::with_capacity(bu_secret::MOST);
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
    Ok(Some(Secret(own)))
}
fn trimmed(own: Secret) -> OsString {
    OsString::from_vec(own.trim_ascii().to_vec())
}
