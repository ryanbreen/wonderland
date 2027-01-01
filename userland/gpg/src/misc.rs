//! Armor for any file, digests, random bytes, and what the program can do.
use crate::{stop, Gpg};
use bu_pgp::{
    algorithm::{Curve, Hash},
    cipher::Cipher,
    armor::{Armor, Note, Notes, Writer},
    files::{self, Target},
    say::{hex, percent, shown, Failure, Result},
};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Read},
};

/// Take all pieces of an input.
fn pieces(from: &mut dyn Read, mut to: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let mut piece = vec![0; 1 << 16];
    loop {
        match from.read(&mut piece) {
            Ok(0) => return Ok(()),
            Ok(size) => to(&piece[..size])?,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
}
impl Gpg {
    pub fn usage(&self, text: &str) -> Failure {
        self.con.plain(format_args!("usage: gpg [options] {text}"));
        self.con.status("FAILURE gpg-exit 33554433");
        Failure::new("", crate::STOPPED)
    }
    /// The one file of a command, and the name of the result with this at its end.
    fn one(
        &self,
        operands: &[OsString],
        end: &str,
    ) -> Result<(Box<dyn Read + Send>, String, Option<OsString>)> {
        let command = self.set.command;
        let [name] = operands else {
            if operands.is_empty() {
                return Ok((
                    files::input(OsStr::new("-"), false)?,
                    "[stdin]".into(),
                    None,
                ));
            }
            return Err(self.usage(&format!("--{command} [file]")));
        };
        let from = files::input(name, self.set.special);
        let from = from.inspect_err(|e| {
            let name = shown(name.as_encoded_bytes());
            self.con
                .log(format_args!("can't open '{name}': {}", e.text));
        })?;
        let usual = (name != "-").then(|| [name, OsStr::new(end)].into_iter().collect());
        let shown = if name == "-" {
            "[stdin]".into()
        } else {
            shown(name.as_encoded_bytes())
        };
        Ok((from, shown, usual))
    }
    pub fn dearmor(&self, operands: &[OsString]) -> Result<()> {
        let (from, name, usual) = self.one(operands, ".gpg")?;
        let place = self.place(usual)?;
        let notes = Notes::default();
        let mut armor = Armor::new(from, notes.clone(), true);
        armor.gives = true;
        let mut nothing = false;
        let mut told = || {
            for note in notes.take() {
                match note {
                    Note::Log(own) => self.con.log(own),
                    Note::Error(own) => self.con.error(own),
                    Note::Status(own) => {
                        nothing = true;
                        self.con.status(own);
                    }
                }
            }
        };
        let mut to: Option<Box<dyn Target>> = None;
        let done = pieces(&mut armor, |raw| {
            told();
            // A file that has no such data leaves nothing behind.
            if to.is_none() {
                to = Some(self.target(&place)?);
            }
            Ok(to.iter_mut().try_for_each(|own| own.write_all(raw))?)
        });
        told();
        done.inspect_err(|e| {
            self.con
                .log(format_args!("error reading '{name}': {}", e.text))
        })?;
        if armor.signed().is_some() {
            return Err(Failure::new(
                "a text that is signed as it stands has no such form",
                58,
            ));
        }
        if to.is_none() {
            if !nothing {
                self.con.log("no valid OpenPGP data found.");
            }
            self.con.set_failed();
        }
        if notes.is_cut() {
            let text = "the input ends before its data does";
            self.con.log(format_args!("error reading '{name}': {text}"));
            self.con.set_failed();
            return Ok(());
        }
        Ok(to.iter_mut().try_for_each(|own| own.finish())?)
    }
    /// The lines between the beginning of an armor and its data.
    pub fn headers(&self) -> Vec<String> {
        let version = (self.set.version > 0).then(|| {
            let own = env!("CARGO_PKG_VERSION");
            format!("Version: gpg (Wonderland) {own}")
        });
        let comments = self
            .set
            .comments
            .iter()
            .map(|own| format!("Comment: {own}"));
        version.into_iter().chain(comments).collect()
    }
    pub fn enarmor(&self, operands: &[OsString]) -> Result<()> {
        let (mut from, _, usual) = self.one(operands, ".asc")?;
        let mut to = self.output(usual)?;
        let mut headers = self.headers();
        headers.push("Comment: Use \"gpg --dearmor\" for unpacking".into());
        let mut out = Vec::new();
        let mut armor = Writer::new("ARMORED FILE", &headers, &mut out);
        pieces(&mut *from, |raw| {
            armor.add(raw, &mut out);
            to.write_all(&out)?;
            out.clear();
            Ok(())
        })?;
        armor.finish(&mut out);
        to.write_all(&out)?;
        Ok(to.finish()?)
    }
    pub fn print_digest(&self, operands: &[OsString]) -> Result<()> {
        let Some((name, names)) = operands.split_first() else {
            return Err(self.usage("--print-md algo [files]"));
        };
        if name == "*" {
            return self.print_digests(names);
        }
        match Hash::named(name.as_encoded_bytes()) {
            Some(own) => self.digests(&[own], names, false),
            None => {
                let name = shown(name.as_encoded_bytes());
                self.con
                    .error(format_args!("invalid hash algorithm '{name}'"));
                Ok(())
            }
        }
    }
    pub fn print_digests(&self, names: &[OsString]) -> Result<()> {
        let mut all: Vec<Hash> = Hash::all().collect();
        all.sort_by_key(|own| (own.size(), own.0));
        self.digests(&all, names, true)
    }
    fn digests(&self, hashes: &[Hash], names: &[OsString], labels: bool) -> Result<()> {
        let hyphen = [OsString::from("-")];
        let (names, bare) = match names {
            [] => (&hyphen[..], true),
            own => (own, false),
        };
        for name in names {
            let mut digests: Vec<_> = hashes.iter().filter_map(|own| own.start()).collect();
            let done = files::input(name, self.set.special).and_then(|mut from| {
                pieces(&mut *from, |raw| {
                    digests.iter_mut().for_each(|own| own.update(raw));
                    Ok(())
                })
            });
            if let Err(e) = done {
                let name = if bare {
                    "[stdin]".into()
                } else {
                    shown(name.as_encoded_bytes())
                };
                self.con.error(format_args!("{name}: {}", e.text));
                continue;
            }
            for (hash, digest) in hashes.iter().zip(digests) {
                let digest = digest.finish();
                if self.set.colons {
                    let name = percent(name.as_encoded_bytes(), " ");
                    let name = String::from_utf8_lossy(&name).replace(':', "%3A");
                    let name = if bare { "" } else { &name };
                    self.con
                        .line(format!("{name}:{}:{}:", hash.0, hex(&digest)));
                    continue;
                }
                let mut line = match bare {
                    true => String::new(),
                    false => format!("{}: ", shown(name.as_encoded_bytes())),
                };
                if line.chars().count() > 40 {
                    self.con.line(line);
                    line = String::new();
                }
                if labels {
                    let name = hash.name().replace("RIPEMD", "RMD");
                    line.push_str(&format!("{name:>6} = "));
                }
                self.con.line(spread(line, &digest));
            }
        }
        Ok(())
    }
    pub fn random(&self, operands: &[OsString]) -> Result<()> {
        let bad = || Err(self.usage("--gen-random 0|1|2|16|30 [count]"));
        let (level, count) = match operands {
            [level] => (level, 0),
            [level, count] => (level, bu_pgp::options::number(count)),
            _ => return bad(),
        };
        let level = level.to_str().and_then(|own| own.parse().ok());
        let (Some(level @ (0 | 1 | 2 | 16 | 30)), Ok(mut left)) = (level, usize::try_from(count))
        else {
            return bad();
        };
        let mut to = self.output(None)?;
        if level == 30 {
            // Digits that are hard to mistake for each other, five bits in each.
            let digits = b"ybndrfg8ejkmcpqxot1uwisza345h769";
            let own: Vec<u8> = random(30)?
                .iter()
                .map(|b| digits[usize::from(b & 31)])
                .collect();
            to.write_all(&own)?;
            to.write_all(b"\n")?;
            return Ok(to.finish()?);
        }
        let endless = left == 0;
        let armor = self.set.armor == Some(true);
        while left > 0 || endless {
            // Whole groups of digits.
            let size = if endless { 3 << 10 } else { left.min(3 << 10) };
            let raw = random(size)?;
            let mut out = Vec::new();
            match (level, armor) {
                (16, _) => out.extend(hex(&raw).to_lowercase().bytes()),
                (_, true) => bu_pgp::armor::encode(&raw, &mut out),
                _ => out = raw,
            }
            to.write_all(&out)?;
            left = left.saturating_sub(size);
        }
        if armor || level == 16 {
            to.write_all(b"\n")?;
        }
        Ok(to.finish()?)
    }
    /// What the program can do, for another program.
    pub fn config(&self, operands: &[OsString]) -> Result<()> {
        if !self.set.colons {
            return Ok(());
        }
        let hashes: Vec<Hash> = Hash::all().filter(|own| *own != Hash::MD5).collect();
        let kinds = [
            (1, "RSA"),
            (16, "ELG"),
            (17, "DSA"),
            (18, "ECDH"),
            (19, "ECDSA"),
            (22, "EDDSA"),
        ];
        let numbers = |own: &mut dyn Iterator<Item = u8>| {
            own.map(|own| own.to_string()).collect::<Vec<_>>().join(";")
        };
        let rows = [
            ("version", env!("CARGO_PKG_VERSION").to_owned()),
            ("pubkey", numbers(&mut kinds.iter().map(|own| own.0))),
            ("pubkeyname", kinds.map(|own| own.1).join(";")),
            ("digest", numbers(&mut hashes.iter().map(|own| own.0))),
            (
                "digestname",
                hashes
                    .iter()
                    .map(|own| own.name())
                    .collect::<Vec<_>>()
                    .join(";"),
            ),
            ("compress", "0;1;2;3".into()),
            ("compressname", "Uncompressed;ZIP;ZLIB;BZIP2".into()),
            ("curve", Curve::names().collect::<Vec<_>>().join(";")),
        ];
        for (name, own) in rows {
            if operands.is_empty() || operands.iter().any(|one| one == name) {
                self.con.line(format!("cfg:{name}:{own}"));
            }
        }
        Ok(())
    }
    /// What the code for ciphers and digests has, as the library of others tells it of itself.
    pub fn algorithms(&self) -> Result<()> {
        let list = |own: &mut dyn Iterator<Item = &'static str>| {
            own.fold(String::new(), |all, own| all + &own.to_ascii_lowercase() + ":")
        };
        let ciphers = (1..=13).map(Cipher).filter(|own| own.key().is_some());
        let ciphers = list(&mut ciphers.map(|own| own.name()));
        let hashes = list(&mut Hash::all().map(|own| own.name()));
        let version = env!("CARGO_PKG_VERSION");
        // The names that the library of others has for the two processors.
        let processor = match std::env::consts::ARCH {
            "aarch64" => "arm",
            "x86_64" => "x86:amd64",
            other => other,
        };
        for own in [
            format!("version:{version}:"),
            format!("ciphers:{ciphers}"),
            "pubkeys:dsa:elgamal:rsa:ecc:".to_owned(),
            format!("digests:{hashes}"),
            format!("cpu-arch:{processor}:"),
            "fips-mode:n:::".to_owned(),
        ] {
            self.con.line(own);
        }
        Ok(())
    }
    /// The end of a command that needs one operand at least.
    pub fn needs(&self, operands: &[OsString], text: &str) -> Result<()> {
        match operands.is_empty() {
            true => Err(self.usage(text)),
            false => Ok(()),
        }
    }
    pub fn dies(&self, text: impl std::fmt::Display) -> Failure {
        stop(&self.con, text)
    }
}
pub fn random(count: usize) -> Result<Vec<u8>> {
    let mut own = vec![0; count];
    let mut at = 0;
    while at < count {
        match bu_sys::random_bytes(&mut own[at..])? {
            0 => return Err(Failure::general()),
            size => at += size,
        }
    }
    Ok(own)
}
/// A digest in groups, as far as they fit into a line, behind what is in the line already.
fn spread(mut line: String, digest: &[u8]) -> String {
    let front = line.chars().count();
    let (size, half) = match digest.len() {
        16 => (1, 8),
        20 => (2, 5),
        _ => (4, usize::MAX),
    };
    let mut at = front;
    for (n, group) in digest.chunks(size).enumerate() {
        let space = match n {
            0 => 0,
            n if n == half => 2,
            _ => 1,
        };
        if at + space + 2 * size > 80 && n > 0 {
            line.push_str(&format!("\n{:front$}", ""));
            at = front;
        } else {
            line.push_str(&" "[..space.min(1)]);
            line.push_str(&" "[..space.saturating_sub(1)]);
            at += space;
        }
        line.push_str(&hex(group));
        at += 2 * size;
    }
    line
}
