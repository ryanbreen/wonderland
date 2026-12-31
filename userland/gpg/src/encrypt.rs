//! Messages: --symmetric and --encrypt.
use crate::Gpg;
use bu_pgp::{
    algorithm::{self, Hash},
    cipher::{Cipher, Stretch},
    decrypt::{Locked, SessionKey},
    encrypt::{encrypted, Armored, Form},
    files::{self, Target},
    packet::Literal,
    say::{now, percent, shown, Failure, Result},
    sealed::Sealed,
};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Read},
    os::unix::ffi::OsStringExt,
};

/// The standard or the program that a message is for, where it is not the usual one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum For {
    #[default]
    All,
    Rfc4880,
    Rfc2440,
    Pgp7,
    Pgp8,
}
/// What the data of a message come from.
pub struct Source {
    pub from: Box<dyn Read + Send>,
    /// How it is called in what is said, and in the message.
    shown: String,
    name: Vec<u8>,
    /// How many bytes there are, where this is known.
    pub size: Option<u64>,
    /// They are compressed already.
    packed: bool,
}
/// The first bytes of files that are compressed by themselves.
const PACKED: [&[u8]; 5] = [
    b"\x1f\x8b\x08",
    b"BZh",
    b"PK\x03\x04",
    b"\x89PNG\r\n\x1a\n",
    b"%PDF",
];

impl Gpg {
    pub fn source(&self, name: Option<&OsString>) -> Result<Source> {
        let stdin = OsString::from("-");
        let name = name.unwrap_or(&stdin);
        let raw = name.as_encoded_bytes();
        let shown = if name == "-" {
            "[stdin]".into()
        } else {
            shown(raw)
        };
        let mut from = files::input(name, self.set.special).inspect_err(|e| {
            self.con
                .log(format_args!("can't open '{shown}': {}", e.text));
        })?;
        let file = std::fs::metadata(name).ok();
        let size = file.filter(|own| own.is_file() && name != "-");
        let mut first = Vec::new();
        (&mut from).take(16).read_to_end(&mut first)?;
        let packed = PACKED.iter().any(|own| first.starts_with(own));
        let base = raw.rsplit(|b| *b == b'/').next().unwrap_or(raw);
        Ok(Source {
            from: Box::new(io::Cursor::new(first).chain(from)),
            shown,
            name: if name == "-" {
                Vec::new()
            } else {
                base.to_vec()
            },
            size: size.map(|own| own.len()),
            packed,
        })
    }
    /// The hash that makes a key of a passphrase.
    fn stretch_hash(&self) -> Hash {
        self.set.s2k_hash.unwrap_or(match self.set.standard {
            For::Rfc4880 | For::Rfc2440 | For::Pgp7 => Hash::SHA1,
            For::Pgp8 => Hash::SHA256,
            For::All => Hash(10),
        })
    }
    /// The cipher for a message that nobody's key has a say in.
    fn free_cipher(&self) -> Result<Cipher> {
        let old = matches!(self.set.standard, For::Rfc4880 | For::Rfc2440);
        let own = self.set.cipher.or(self.set.s2k_cipher);
        let own = own.or(self.set.ciphers.first().copied());
        self.allowed(own.unwrap_or(if old { Cipher::DES3 } else { Cipher::AES256 }))
    }
    /// A cipher that somebody wants. An error is one that is not here, or too old.
    pub fn allowed(&self, own: Cipher) -> Result<Cipher> {
        let old = matches!(self.set.standard, For::Rfc4880 | For::Rfc2440);
        let name = own.name();
        if own.key().is_none() {
            let text = format!("the cipher {name} is not here");
            self.con.log(text);
            return Err(Failure::new("Invalid cipher algorithm", (2 << 24) + 12));
        }
        if own.is_old() && !old && !self.set.allows_old {
            self.con.log(format_args!(
                "the cipher {name} is too old: its blocks have 8 bytes"
            ));
            self.con
                .log("(--allow-old-cipher-algos takes it nevertheless)");
            return Err(Failure::new("Invalid cipher algorithm", (2 << 24) + 12));
        }
        Ok(own)
    }
    /// How the data are compressed: the algorithm, and the level.
    pub fn packing(&self, own: u8, source: &Source) -> (u8, u8) {
        let level = match own {
            3 => self.set.bzip2_level.or(self.set.level),
            _ => self.set.level,
        };
        if source.packed && own > 0 && level != Some(0) {
            self.con
                .verbose(format_args!("'{}' already compressed", source.shown));
            return (0, 0);
        }
        match level.unwrap_or(6) {
            0 => (0, 0),
            level => (own, level.min(9)),
        }
    }
    /// The algorithm where nobody else has a say in it.
    pub fn own_packing(&self) -> u8 {
        let own = self.set.packing.or(self.set.packings.first().copied());
        own.unwrap_or(1)
    }
    /// The output of a command that reads one file.
    pub fn wrapped(
        &self,
        name: Option<&OsString>,
        end: [&str; 2],
        kind: &'static str,
    ) -> Result<Box<dyn Target>> {
        let armor = self.set.armor == Some(true);
        let end = end[usize::from(armor)];
        let usual = name.filter(|own| *own != "-");
        let usual = usual.map(|own| [own, OsStr::new(end)].into_iter().collect());
        let to = self.told_target(usual)?;
        Ok(match armor {
            true => Box::new(Armored::new(kind, &self.headers(), to)),
            false => to,
        })
    }
    /// The output, which -v tells about.
    pub fn told_target(&self, usual: Option<OsString>) -> Result<Box<dyn Target>> {
        let place = self.place(usual)?;
        match place == "-" {
            true => self.con.verbose("writing to stdout"),
            false => {
                let name = shown(place.as_encoded_bytes());
                self.con.verbose(format_args!("writing to '{name}'"));
            }
        }
        self.target(&place)
    }
    pub fn literal(&self, source: &Source) -> Literal {
        let name = match &self.set.set_name {
            _ if self.set.eyes_only => b"_CONSOLE".to_vec(),
            Some(own) => {
                let own = own.as_encoded_bytes();
                own.rsplit(|b| *b == b'/').next().unwrap_or(own).to_vec()
            }
            None => source.name.clone(),
        };
        Literal {
            mode: if self.set.text { b't' } else { b'b' },
            name: name[..name.len().min(255)].to_vec(),
            time: now().try_into().unwrap_or(u32::MAX),
            head: Vec::new(),
        }
    }
    /// Give all data to a message, with the ends of lines as a text has them.
    pub fn pour(
        &self,
        source: &mut Source,
        mut to: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        let mut piece = vec![0; 1 << 17];
        let mut returned = false;
        let mut lines = Vec::new();
        loop {
            let size = match source.from.read(&mut piece) {
                Ok(0) => return Ok(()),
                Ok(size) => size,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            };
            if !self.set.text {
                to(&piece[..size])?;
                continue;
            }
            lines.clear();
            for b in &piece[..size] {
                if *b == b'\n' && !returned {
                    lines.push(b'\r');
                }
                returned = *b == b'\r';
                lines.push(*b);
            }
            to(&lines)?;
        }
    }
    pub fn symmetric(&self, operands: &[OsString]) -> Result<()> {
        if operands.len() > 1 {
            return Err(self.usage("--symmetric [filename]"));
        }
        let signs = self.set.command == "sign-symmetric";
        let (mut signers, end) = self.data_signers(signs)?;
        self.choose_hashes(&mut signers, None);
        let mut source = self.source(operands.first())?;
        let cipher = self.free_cipher()?;
        let stretch = Stretch::new(self.set.s2k_mode, self.stretch_hash(), self.set.s2k_count)?;
        self.con.status(format!(
            "NEED_PASSPHRASE_SYM {} {} {}",
            cipher.0, stretch.mode, stretch.hash.0
        ));
        let word = self.new_word(stretch.salt)?;
        let form = self.form(cipher);
        let mut head = Vec::new();
        let parts = matches!(form, Form::Parts(_));
        let key = Locked::write(cipher, &stretch, &word, None, parts, &mut head)?;
        let mode = if parts { "OCB" } else { "CFB" };
        let name = format!("{}.{mode}", cipher.name());
        match signs {
            true => self
                .con
                .info(format_args!("{name} encryption will be used")),
            false => self.con.verbose(format_args!("using cipher {name}")),
        }
        let to = self.wrapped(operands.first(), [".gpg", ".asc"], "MESSAGE")?;
        let to = self.sealed((&key, form), &head, to)?;
        let packing = self.packing(self.own_packing(), &source);
        self.packed(&mut source, packing, &signers, end, to)?;
        self.con.status("END_ENCRYPTION");
        Ok(())
    }
    pub fn encrypt(&self, operands: &[OsString]) -> Result<()> {
        if self.set.many {
            return self.encrypt_each(operands);
        }
        if operands.len() > 1 {
            return Err(self.usage("--encrypt [filename]"));
        }
        self.encrypt_one(operands.first())
    }
    /// Several files, where one that is no good does not stand in the way of the others.
    fn encrypt_each(&self, operands: &[OsString]) -> Result<()> {
        let mut names = operands.to_vec();
        if names.is_empty() {
            let mut all = Vec::new();
            bu_sys::stdin_file()?.read_to_end(&mut all)?;
            let all = all.split(|b| *b == b'\n').filter(|own| !own.is_empty());
            names.extend(all.map(|own| OsString::from_vec(own.to_vec())));
        }
        for name in &names {
            let raw = name.as_encoded_bytes();
            self.con
                .status([b"FILE_START 2 ", &percent(raw, "+")[..]].concat());
            match self.encrypt_one(Some(name)) {
                Err(e) if e.code == crate::STOPPED => return Err(e),
                Err(e) => self.con.error(format_args!(
                    "encryption of '{}' failed: {}",
                    shown(raw),
                    e.text
                )),
                Ok(()) => {}
            }
            self.con.status("FILE_DONE");
        }
        Ok(())
    }
    /// A message for the owners of keys, and for whoever knows a passphrase if there is one.
    fn encrypt_one(&self, name: Option<&OsString>) -> Result<()> {
        let word = match self.set.command.ends_with("symmetric") {
            true => {
                let cipher = self.free_cipher()?;
                let (mode, count) = (self.set.s2k_mode, self.set.s2k_count);
                let stretch = Stretch::new(mode, self.stretch_hash(), count)?;
                self.con.status(format!(
                    "NEED_PASSPHRASE_SYM {} {} {}",
                    cipher.0, stretch.mode, stretch.hash.0
                ));
                let word = self.new_word(stretch.salt)?;
                Some((cipher, stretch, word))
            }
            false => None,
        };
        let signs = self.set.command.starts_with("sign");
        let (mut signers, end) = self.data_signers(signs)?;
        let people = self.people()?;
        let mut source = self.source(name)?;
        self.con
            .verbose(format_args!("reading from '{}'", source.shown));
        // Some of this may be a warning, and each has its place among the others.
        self.choose_hashes(&mut signers, Some(&people));
        let packing = signs.then(|| self.shared_packing(&people));
        let cipher = self.shared_cipher(&people)?;
        let form = self.form(cipher);
        let parts = matches!(form, Form::Parts(_));
        let key = SessionKey::random(cipher)?;
        let mut head = Vec::new();
        for own in &people {
            Sealed::write(&own.key, own.hidden, &key, &mut head)?;
        }
        if let Some((cipher, stretch, word)) = &word {
            Locked::write(*cipher, stretch, word, Some(&key), parts, &mut head)?;
        }
        let to = self.wrapped(name, [".gpg", ".asc"], "MESSAGE")?;
        for own in &people {
            self.con.verbose(format_args!(
                "{}/{}.{} encrypted for: \"{} {}\"",
                algorithm::name(own.key.algorithm),
                cipher.name(),
                if parts { "OCB" } else { "CFB" },
                own.key.long_id(),
                shown(&own.name)
            ));
        }
        let to = self.sealed((&key, form), &head, to)?;
        let packing = packing.unwrap_or_else(|| self.shared_packing(&people));
        let packing = self.packing(packing, &source);
        self.packed(&mut source, packing, &signers, end, to)?;
        self.con.status("END_ENCRYPTION");
        Ok(())
    }
    pub fn form(&self, cipher: Cipher) -> Form {
        match self.set.parts && !cipher.is_old() {
            true => Form::Parts(self.set.part_size),
            false => Form::Digest,
        }
    }
    /// Begin a message for a key that the packets in `head` give away. What goes to the result is
    /// encrypted.
    fn sealed(
        &self,
        (key, form): (&SessionKey, Form),
        head: &[u8],
        mut to: Box<dyn Target>,
    ) -> Result<Box<dyn Target>> {
        let (digest, parts) = match form {
            Form::Digest => ("2", ""),
            Form::Parts(_) => ("0", " 2"),
        };
        self.con
            .status(format!("BEGIN_ENCRYPTION {digest} {}{parts}", key.cipher.0));
        to.write_all(head)?;
        Ok(encrypted(key, form, to)?)
    }
}
