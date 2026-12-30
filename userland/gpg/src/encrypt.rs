//! Messages: --symmetric.
use crate::Gpg;
use bu_pgp::{
    algorithm::Hash,
    cipher::{Cipher, Stretch},
    decrypt::{Locked, SessionKey},
    encrypt::{encrypted, Armored, Data, Form, Packed},
    files::{self, Target},
    packet::Literal,
    say::{now, shown, Failure, Result},
};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Read},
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
struct Source {
    from: Box<dyn Read + Send>,
    /// How it is called in what is said, and in the message.
    shown: String,
    name: Vec<u8>,
    /// How many bytes there are, where this is known.
    size: Option<u64>,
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
    fn source(&self, name: Option<&OsString>) -> Result<Source> {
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
        let own = own.unwrap_or(if old { Cipher::DES3 } else { Cipher::AES256 });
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
    fn packing(&self, usual: u8, source: &Source) -> (u8, u8) {
        let own = self.set.packing.or(self.set.packings.first().copied());
        let own = own.unwrap_or(usual);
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
    /// The output of a command that reads one file.
    fn wrapped(
        &self,
        name: Option<&OsString>,
        end: [&str; 2],
        kind: &'static str,
    ) -> Result<Box<dyn Target>> {
        let armor = self.set.armor == Some(true);
        let end = end[usize::from(armor)];
        let usual = name.filter(|own| *own != "-");
        let usual = usual.map(|own| [own, OsStr::new(end)].into_iter().collect());
        let place = self.place(usual)?;
        match place == "-" {
            true => self.con.verbose("writing to stdout"),
            false => {
                let name = shown(place.as_encoded_bytes());
                self.con.verbose(format_args!("writing to '{name}'"));
            }
        }
        let to = self.target(&place)?;
        Ok(match armor {
            true => Box::new(Armored::new(kind, &self.headers(), to)),
            false => to,
        })
    }
    fn literal(&self, source: &Source) -> Literal {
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
    fn pour(&self, source: &mut Source, to: &mut Data) -> Result<()> {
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
                to.write_all(&piece[..size])?;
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
            to.write_all(&lines)?;
        }
    }
    pub fn symmetric(&self, operands: &[OsString]) -> Result<()> {
        if operands.len() > 1 {
            return Err(self.usage("--symmetric [filename]"));
        }
        let mut source = self.source(operands.first())?;
        let cipher = self.free_cipher()?;
        let stretch = Stretch::new(self.set.s2k_mode, self.stretch_hash(), self.set.s2k_count)?;
        self.con.status(format!(
            "NEED_PASSPHRASE_SYM {} {} {}",
            cipher.0, stretch.mode, stretch.hash.0
        ));
        let word = self.new_word()?;
        let form = self.form(cipher);
        let packing = self.packing(1, &source);
        let mut head = Vec::new();
        let parts = matches!(form, Form::Parts(_));
        let key = Locked::write(cipher, &stretch, &word, None, parts, &mut head)?;
        self.con.verbose(format_args!(
            "using cipher {}.{}",
            cipher.name(),
            if parts { "OCB" } else { "CFB" }
        ));
        let to = self.wrapped(operands.first(), [".gpg", ".asc"], "MESSAGE")?;
        self.sealed(&mut source, (&key, form), &head, packing, to)
    }
    pub fn form(&self, cipher: Cipher) -> Form {
        match self.set.parts && !cipher.is_old() {
            true => Form::Parts(self.set.part_size),
            false => Form::Digest,
        }
    }
    /// Write a message for a key that the packets in `head` give away.
    fn sealed(
        &self,
        source: &mut Source,
        (key, form): (&SessionKey, Form),
        head: &[u8],
        (algorithm, level): (u8, u8),
        mut to: Box<dyn Target>,
    ) -> Result<()> {
        let (digest, parts) = match form {
            Form::Digest => ("2", ""),
            Form::Parts(_) => ("0", " 2"),
        };
        self.con
            .status(format!("BEGIN_ENCRYPTION {digest} {}{parts}", key.cipher.0));
        to.write_all(head)?;
        let to = encrypted(key, form, to)?;
        let to = Box::new(Packed::new(algorithm, level, to)?);
        let size = source.size.filter(|_| !self.set.text);
        let mut data = Data::new(&self.literal(source), size, to)?;
        self.pour(source, &mut data)?;
        data.end()?.finish()?;
        self.con.status("END_ENCRYPTION");
        Ok(())
    }
}
