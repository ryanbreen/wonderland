//! Messages and signatures: --verify, --decrypt, and a file without any command.
use crate::{stop, Gpg};
use bu_pgp::{
    encrypt::Armored,
    files::{self, Target},
    packet::{tag, Literal, Packets},
    say::{percent, shown, Failure, Result},
    verify::Task,
};
use std::{
    ffi::{OsStr, OsString},
    io::Read,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
};

/// The name of a file without the end that says what is in it.
fn plain(name: &OsStr) -> Option<OsString> {
    let raw = name.as_bytes();
    let ends = [&b".gpg"[..], b".pgp", b".asc", b".sig", b".sign"];
    let own = ends.iter().find_map(|end| raw.strip_suffix(*end))?;
    let whole = !own.is_empty() && !own.ends_with(b"/");
    whole.then(|| OsString::from_vec(own.to_vec()))
}

impl Gpg {
    pub fn read(&self, operands: &[OsString]) -> Result<()> {
        let con = &self.con;
        let verifies = self.set.command == "verify";
        if self.set.command.is_empty() {
            con.log("WARNING: no command supplied.  Trying to guess what you mean ...");
        }
        if self.set.many {
            return self.each(operands);
        }
        let hyphen = OsString::from("-");
        let first = operands.first().unwrap_or(&hyphen);
        if operands.len() > 1 && !verifies {
            let own = if self.set.command.is_empty() {
                ""
            } else {
                "--decrypt "
            };
            return Err(self.usage(&format!("{own}[filename]")));
        }
        let from = files::input(first, self.set.special).map_err(|e| {
            let name = shown(first.as_encoded_bytes());
            if !self.set.command.is_empty() {
                con.log(format_args!("can't open '{name}': {}", e.text));
                return e;
            }
            let own = stop(con, format_args!("can't open '{name}': {}", e.text));
            con.status("FAILURE gpg-exit 33554433");
            own
        })?;
        let mut packets = Packets::new(from, true);
        if operands.len() > 1 {
            let mut open = || self.checker().data(&operands[1..], self.set.special);
            return self.checker().detached(&mut packets, &mut open);
        }
        if self.set.command.is_empty() {
            use tag::{PUBLIC_KEY, PUBLIC_SUBKEY, SECRET_KEY, SECRET_SUBKEY};
            let key = [PUBLIC_KEY, SECRET_KEY, PUBLIC_SUBKEY, SECRET_SUBKEY];
            if packets.peek().is_some_and(|own| key.contains(&own)) {
                return self.guess(packets);
            }
        }
        self.message(&mut packets, first)
    }
    /// Several files, where one that is no good does not stand in the way of the others.
    fn each(&self, operands: &[OsString]) -> Result<()> {
        let mut worst = Ok(());
        let mut one = |name: &OsStr| {
            let kind = if self.set.command == "verify" { 1 } else { 3 };
            let safe = percent(name.as_encoded_bytes(), "+");
            let tell = |word: &str| {
                let word = format!("{word} {kind} ").into_bytes();
                self.con.status([&word[..], &safe].concat());
            };
            tell("FILE_START");
            let done = files::input(name, self.set.special);
            let done = done.inspect_err(|e| {
                let name = shown(name.as_encoded_bytes());
                self.con
                    .error(format_args!("can't open '{name}': {}", e.text));
                tell("FILE_ERROR");
            });
            let opened = done.is_ok();
            let done = done.and_then(|from| self.message(&mut Packets::new(from, true), name));
            if done.is_err() {
                self.con.set_failed();
            }
            if opened {
                self.con.status("FILE_DONE");
            }
            if worst.is_ok() {
                worst = done;
            }
        };
        operands.iter().for_each(|own| one(own));
        if operands.is_empty() {
            let mut names = Vec::new();
            bu_sys::stdin_file()?.read_to_end(&mut names)?;
            let names = names.split(|b| *b == b'\n').filter(|own| !own.is_empty());
            names.for_each(|own| one(OsStr::from_bytes(own)));
        }
        worst
    }
    fn message(&self, packets: &mut Packets, name: &OsStr) -> Result<()> {
        let verifies = self.set.command == "verify";
        let detached = std::cell::Cell::new(false);
        let mut open = || {
            detached.set(true);
            let beside = plain(name)
                .filter(|own| !self.con.batch.get() && std::path::Path::new(own).exists());
            let own = match beside {
                Some(own) => {
                    let name = shown(own.as_encoded_bytes());
                    self.con
                        .info(format_args!("assuming signed data in '{name}'"));
                    vec![own]
                }
                None if verifies => Vec::new(),
                None if self.con.batch.get() && self.set.commands.is_none() => vec!["-".into()],
                None => {
                    let text =
                        "The signature stands beside its data.\nName of the file with the data: ";
                    let own = self.ask("GET_LINE", "detached_signature.filename", text)?;
                    own.filter(|own| !own.is_empty()).into_iter().collect()
                }
            };
            self.checker().data(&own, self.set.special)
        };
        // Whoever only wants to know whether a text is signed gets it into a file at the most.
        let named = self.set.command.is_empty() || self.set.many;
        let mut out = |_: &Literal| -> Result<Option<Box<dyn Target>>> {
            let usual = match () {
                () if verifies && self.set.output.is_none() => return Ok(None),
                () if !named || name == "-" || self.set.output.is_some() => None,
                () => Some(match plain(name) {
                    Some(own) => own,
                    None => {
                        let shown = shown(name.as_encoded_bytes());
                        self.con.log(format_args!("{shown}: unknown suffix"));
                        let own =
                            self.ask("GET_LINE", "openfile.askoutname", "Enter new filename: ")?;
                        let own = own.filter(|own| !own.is_empty());
                        own.ok_or_else(Failure::general)?
                    }
                }),
            };
            let own = self.place(usual).and_then(|own| self.target(&own));
            let own = own.map_err(|e| match e.code {
                crate::STOPPED => e,
                _ => Failure::general(),
            });
            let own = own?;
            let armored = self.set.unwraps && self.set.armor == Some(true);
            Ok(Some(match armored {
                true => Box::new(Armored::new("MESSAGE", &self.headers(), own)),
                false => own,
            }))
        };
        let task = match verifies {
            true => Task::Verify(&mut out),
            false if self.set.unwraps => Task::Unwrap(&mut out),
            false => Task::Read(&mut out),
        };
        self.checker().message(packets, task, &mut open)?;
        // t.asc beside t looks like a signature of t, but the text that it signs is its own.
        let beside = plain(name).filter(|own| {
            let ends = [&b".gpg"[..], b".pgp"];
            let signs = !ends.iter().any(|end| name.as_bytes().ends_with(end));
            // Unlike the original, this says nothing of the file that --output just made of it.
            let file = |name: &OsStr| std::fs::metadata(name).ok().map(|own| (own.dev(), own.ino()));
            let made = self.set.output.as_deref().and_then(file);
            let there = file(own);
            verifies && !detached.get() && signs && there.is_some() && there != made
        });
        if let Some(own) = beside {
            let own = shown(own.as_encoded_bytes());
            let text = "WARNING: not a detached signature; file";
            self.con
                .log(format_args!("{text} '{own}' was NOT verified!"));
        }
        Ok(())
    }
}
