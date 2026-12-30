//! `openssl enc` (openssl-enc(1ssl)), and the ciphers and base64 as commands of their own: files
//! encrypted with a password or a key.
use super::{
    args::{Any, Args, Asked, Count, Flag, Missing, Rest, Row, SOURCES},
    base64::{Decoder, Encoder},
    ciphers, digests, fail, fault,
    files::{self, Out},
    keys::{Secret, Shown},
    text::capitals,
    Result,
};
use bu_cipher::modes::{Run, Suite};
use std::ffi::OsString;

const OPTIONS: &[Row] = &[
    ("in", Any("FILE"), "read this file, and not standard input"),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    ("e", Flag, "encrypt, as it is done without this"),
    ("d", Flag, "decrypt"),
    ("a", Flag, "the encrypted side is Base64"),
    ("base64", Flag, "the same"),
    ("A", Flag, "Base64 in a single line"),
    ("pass", Any("SOURCE"), "where the password comes from"),
    (
        "k",
        Any("PASSWORD"),
        "the password, for everyone on the machine to see",
    ),
    (
        "kfile",
        Any("FILE"),
        "the password is the first line of this file",
    ),
    (
        "pbkdf2",
        Flag,
        "make the key with PBKDF2, in 10000 rounds without -iter",
    ),
    ("iter", Count, "so many rounds of PBKDF2"),
    (
        "md",
        Any("DIGEST"),
        "the digest that makes the key, which is SHA-256 without this",
    ),
    (
        "salt",
        Flag,
        "mix a random salt into the key, as it is done without this",
    ),
    ("nosalt", Flag, "use no salt"),
    (
        "S",
        Any("HEX"),
        "the salt, which the output then does not have",
    ),
    (
        "saltlen",
        Count,
        "the bytes of the salt for PBKDF2, up to 16",
    ),
    ("K", Any("HEX"), "the key"),
    ("iv", Any("HEX"), "the initial vector"),
    ("nopad", Flag, "do not fill up the last block"),
    ("p", Flag, "show the salt, the key, and the vector"),
    ("P", Flag, "show them, and do nothing else"),
    (
        "bufsize",
        Any("NUMBER[k]"),
        "how many bytes to read at once",
    ),
    ("v", Flag, "tell how many bytes were read and written"),
    ("list", Flag, "list the ciphers"),
    ("ciphers", Flag, "the same"),
    ("none", Flag, "copy the input as it is"),
    ("z", Missing, ""),
    ("debug", Missing, ""),
    ("skeymgmt", Missing, ""),
    ("skeyopt", Missing, ""),
];
/// What a file begins with that has its salt in front.
const MAGIC: &[u8; 8] = b"Salted__";

pub fn main(args: &[OsString]) -> Result<()> {
    run("enc", None, args)
}
/// A cipher or base64 as the name of the command.
pub fn named(name: &str, args: &[OsString]) -> Result<()> {
    let known: &'static str = match ciphers::all().into_iter().find(|own| own == name) {
        Some(own) => own.leak(),
        None if name == "base64" => "base64",
        None => return ciphers::chosen(&[name.into()]).map(|_| ()),
    };
    run(known, Some(known), args)
}

fn run(command: &'static str, name: Option<&str>, args: &[OsString]) -> Result<()> {
    let tables = &[OPTIONS, SOURCES];
    let own = match Args::read(command, tables, Rest::Cipher, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Encrypt or decrypt a file. The name of a cipher, such as -aes-256-cbc, \
                         chooses it.";
            return super::help(&format!("{command} [OPTION]..."), about, tables);
        }
    };
    if own.has("list") || own.has("ciphers") {
        let mut out = Out::standard();
        out.line("Supported ciphers:");
        out.add(columns(&ciphers::all()));
        return out.close();
    }
    if own.others.last().is_some_and(|own| is_sealed(own)) {
        return Err(own.wrong("AEAD ciphers not supported"));
    }
    let mut cipher = ciphers::chosen(&own.others)?;
    if cipher.is_none() && name != Some("base64") {
        cipher = name.and_then(ciphers::named);
    }
    if own.has("none") {
        cipher = None;
    }
    let size = match own.text("bufsize") {
        None => 1 << 16,
        Some(text) => {
            let (own_, factor) = match text.strip_suffix('k') {
                Some(own) => (own, 1024),
                None => (&text[..], 1),
            };
            let size = own_
                .parse::<usize>()
                .ok()
                .and_then(|n| n.checked_mul(factor));
            let size = size.filter(|n| *n <= i32::MAX as usize);
            size.ok_or_else(|| own.wrong(&format!("Bad size \"{text}\"")))?
        }
    };
    let decrypts = own.has("d");
    let wide = own.has("a") || own.has("base64") || name == Some("base64");
    let mut job = Job {
        base64: wide.then_some(!own.has("A")),
        decrypts,
        read: 0,
        wrote: 0,
        size: size.clamp(1 << 13, 1 << 20),
    };
    let from = own.value("in").filter(|own| *own != "-");
    let mut input = files::source(from).or_else(|e| {
        let (name, why) = (super::keys::shown(from), bu_diag::file_error(&e));
        fail(format!("Can't open \"{name}\" for reading, {why}"))
    })?;
    let given = password(&own, cipher.as_ref().map(|own| &own.1[..]), decrypts)?;
    if own.has("v") {
        let size = if own.has("bufsize") { size } else { 8192 };
        bu_sys::eprintln!("bufsize={size}");
    }
    let mut whole = Input::new(&mut *input, &mut job);
    let mut header = Vec::new();
    let mut engine = None;
    let mut told = Shown(String::new());
    if let Some((suite, _)) = &cipher {
        let made = secrets(&own, *suite, given.as_ref(), decrypts, &mut whole)?;
        header = made.header;
        told = made.told;
        engine = Run::new(*suite, &made.key.0, &made.iv, !decrypts);
        if engine.is_none() {
            return fail("The key does not fit the cipher");
        }
    }
    let mut out = Out::open("", own.value("out"), false)?;
    if own.has("p") || own.has("P") {
        let mut shown = Out::standard();
        shown.add(&told.0);
        shown.close()?;
        if own.has("P") {
            return Ok(());
        }
    }
    drop(told);
    let block = cipher.as_ref().map_or(1, |own| own.0.block());
    let pads = block > 1 && !own.has("nopad");
    let (read, wrote) = whole.pass(engine, header, block, pads, &mut out)?;
    out.close()?;
    if own.has("v") {
        bu_sys::eprintln!("bytes read   : {read:8}\nbytes written: {wrote:8}");
    }
    Ok(())
}
/// Whether a cipher makes a tag, which a stream of a file has no place for.
fn is_sealed(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["-gcm", "-ccm", "-ocb", "-siv", "-poly1305"]
        .iter()
        .any(|own| name.ends_with(own))
}
/// Names in three columns, each with a hyphen.
pub fn columns(names: &[String]) -> String {
    let mut out = String::new();
    for row in names.chunks(3) {
        let row: Vec<String> = row.iter().map(|own| format!("-{own:<25}")).collect();
        out += &row.join(" ");
        out += if row.len() < 3 { " \n" } else { "\n" };
    }
    out
}

/// The password that the options give, or that someone types. None when there is a key.
fn password(own: &Args, cipher: Option<&str>, decrypts: bool) -> Result<Option<Secret>> {
    let mut found = None;
    if let Some(source) = own.text("pass") {
        let given = files::passwords(Some(&source), None);
        let [first, _] = given
            .map_err(|own| fault(own.text.replace("getting passwords", "getting password")))?;
        found = first;
    }
    if let Some(path) = own.value("kfile") {
        let raw = files::read(Some(path)).map_err(|e| {
            let (name, why) = (path.to_string_lossy(), bu_diag::file_error(&e));
            fault(format!(
                "Can't open \"{name}\" for reading, {why}\nenc: Use -help for summary."
            ))
        })?;
        let raw = Secret(raw);
        let line = raw.0.split(|b| *b == b'\n').next().unwrap_or_default();
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() {
            return fail("The file for the password has none in its first line");
        }
        found = Some(Secret(line.to_vec()));
    }
    if let Some(text) = own.value("k") {
        found = Some(Secret(
            std::os::unix::ffi::OsStrExt::as_bytes(text).to_vec(),
        ));
    }
    let Some(cipher) = cipher else {
        return Ok(None);
    };
    if found.is_none() && !own.has("K") {
        let what = if decrypts { "decryption" } else { "encryption" };
        let asked = files::ask(&format!("enter {cipher} {what} password:"), !decrypts);
        found = Some(asked.map_err(|own| match &own.text[..] {
            "" => fault("bad password read"),
            text => fault(format!("{text}\nbad password read")),
        })?);
    }
    Ok(found)
}
/// Hexadecimal digits as so many bytes, with zeros behind too few of them.
fn hex(text: &str, size: usize, what: &str) -> Result<Vec<u8>> {
    let digits = text.as_bytes();
    if digits.len() > 2 * size {
        bu_sys::eprintln!("hex string is too long, ignoring excess");
    } else if digits.len() < 2 * size {
        bu_sys::eprintln!("hex string is too short, padding with zero bytes to length");
    }
    let mut out = vec![0; size];
    for (at, digit) in digits.iter().take(2 * size).enumerate() {
        let Some(value) = char::from(*digit).to_digit(16) else {
            return fail(format!("non-hex digit\ninvalid hex {what} value"));
        };
        out[at / 2] |= (value as u8) << (4 * (1 - at % 2));
    }
    Ok(out)
}

struct Made {
    key: Secret,
    iv: Vec<u8>,
    /// What a new file begins with.
    header: Vec<u8>,
    /// What -p shows.
    told: Shown,
}
fn secrets(
    own: &Args,
    suite: Suite,
    password: Option<&Secret>,
    decrypts: bool,
    input: &mut Input,
) -> Result<Made> {
    let digest = match own.text("md") {
        None => digests::SHA256,
        Some(name) => match digests::named(&name).filter(|own| !own.is_long()) {
            Some(own) => own,
            None if digests::is(&name) => {
                return fail(format!("The digest {name} is not built for this"))
            }
            None => return Err(own.wrong(&format!("Unknown option or message digest: {name}"))),
        },
    };
    let stretches = own.has("pbkdf2") || own.has("iter");
    let (mut key, mut iv, mut salt) = (Secret(Vec::new()), Vec::new(), Vec::new());
    let mut header = Vec::new();
    if let Some(password) = password {
        let size = match own.number("saltlen") {
            Some(size) if stretches => size.min(16) as usize,
            _ => 8,
        };
        if let Some(text) = own.text("S").filter(|_| !own.has("nosalt")) {
            salt = hex(&text, size, "salt")?;
        } else if !own.has("nosalt") {
            if decrypts {
                let raw = input.first(MAGIC.len() + size)?;
                let Some(own) = raw.strip_prefix(MAGIC) else {
                    return fail("bad magic number");
                };
                salt = own.to_vec();
            } else {
                let fresh: [u8; 16] = bu_cipher::random().map_err(|_| super::make::no_random())?;
                salt = fresh[..size].to_vec();
                header = [MAGIC, &salt[..]].concat();
            }
        }
        let both = suite.key() + suite.iv();
        let mut raw = if stretches {
            let Some(hash) = digest.hash() else {
                return fail(format!(
                    "PBKDF2 with the digest {} is not built",
                    digest.name
                ));
            };
            let rounds = own.number("iter").unwrap_or(10000).min(i64::from(u32::MAX));
            hash.stretch(&password.0, &salt, rounds as u32, both)
        } else {
            bu_sys::eprintln!(
                "*** WARNING : deprecated key derivation used.\n\
                 Using -iter or -pbkdf2 would be better."
            );
            let (mut key, mut last) = (Vec::with_capacity(both + 64), Vec::new());
            while key.len() < both {
                last = digest.of(&[&last, &password.0, &salt]);
                key.extend(&last);
            }
            bu_sys::wipe(&mut last);
            key
        };
        key = Secret(raw[..suite.key()].to_vec());
        iv = raw[suite.key()..both].to_vec();
        bu_sys::wipe(&mut raw);
    }
    if let Some(text) = own.text("iv") {
        iv = hex(&text, suite.iv(), "iv")?;
    } else if password.is_none() && suite.iv() > 0 {
        // The original looks at the key later than at this, and tells of the vector alone.
        if let Some(text) = own.text("K") {
            hex(&text, suite.key(), "key")?;
        }
        return fail("iv undefined");
    }
    if let Some(text) = own.text("K") {
        key = Secret(hex(&text, suite.key(), "key")?);
    }
    // Enough room at first, so that no key stays behind in a smaller piece of memory.
    let mut told = Shown(String::with_capacity(256));
    if own.has("p") || own.has("P") {
        if !salt.is_empty() {
            told.0 += &format!("salt={}\n", capitals(&salt, ""));
        }
        let digits = Shown(capitals(&key.0, ""));
        told.0 += "key=";
        told.0 += &digits.0;
        told.0 += "\n";
        if !iv.is_empty() {
            told.0 += &format!("iv ={}\n", capitals(&iv, ""));
        }
    }
    Ok(Made {
        key,
        iv,
        header,
        told,
    })
}

struct Job {
    /// Whether Base64 has lines, if there is any.
    base64: Option<bool>,
    decrypts: bool,
    read: u64,
    wrote: u64,
    size: usize,
}
/// The input behind its Base64.
struct Input<'a> {
    from: &'a mut dyn std::io::Read,
    job: &'a mut Job,
    decoder: Option<Decoder>,
    /// What was read ahead.
    ahead: Vec<u8>,
    ended: bool,
    broken: bool,
}
impl<'a> Input<'a> {
    fn new(from: &'a mut dyn std::io::Read, job: &'a mut Job) -> Self {
        let decoder = (job.decrypts && job.base64.is_some()).then(Decoder::default);
        Self {
            from,
            job,
            decoder,
            ahead: Vec::new(),
            ended: false,
            broken: false,
        }
    }
    /// Add the next piece to `ahead`.
    fn more(&mut self) -> Result<()> {
        if self.ended {
            return Ok(());
        }
        let start = self.ahead.len();
        let mut text = Vec::new();
        let taken = {
            let to = if self.decoder.is_some() {
                &mut text
            } else {
                &mut self.ahead
            };
            let start = to.len();
            to.resize(start + self.job.size, 0);
            let taken = loop {
                match self.from.read(&mut to[start..]) {
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    own => break own,
                }
            };
            let taken = taken.or_else(|_| fail("error reading input file"))?;
            to.truncate(start + taken);
            taken
        };
        self.job.read += taken as u64;
        self.ended = taken == 0;
        if let Some(decoder) = &mut self.decoder {
            let good = match self.ended {
                true => decoder.end(),
                false => decoder.add(&text, &mut self.ahead),
            };
            if good.is_none() {
                (self.ended, self.broken) = (true, true);
            }
        }
        debug_assert!(self.ahead.len() >= start);
        Ok(())
    }
    /// Take so many bytes from the beginning.
    fn first(&mut self, size: usize) -> Result<Vec<u8>> {
        while self.ahead.len() < size && !self.ended {
            self.more()?;
        }
        if self.ahead.len() < size {
            return fail("error reading input file");
        }
        let rest = self.ahead.split_off(size);
        Ok(std::mem::replace(&mut self.ahead, rest))
    }
    /// All of it through the cipher. The numbers of bytes that came and went are the answer.
    fn pass(
        mut self,
        mut engine: Option<Run>,
        header: Vec<u8>,
        block: usize,
        pads: bool,
        out: &mut Out,
    ) -> Result<(u64, u64)> {
        let lines = self.job.base64.filter(|_| !self.job.decrypts);
        let mut encoder = lines.map(Encoder::new);
        let mut text = Vec::new();
        let mut write = |job: &mut Job, raw: &[u8], end: bool| match &mut encoder {
            Some(own) => {
                text.clear();
                own.add(raw, &mut text);
                if end {
                    own.end(&mut text);
                }
                job.wrote += text.len() as u64;
                out.direct(&text)
            }
            None => {
                job.wrote += raw.len() as u64;
                out.direct(raw)
            }
        };
        write(self.job, &header, false)?;
        // The pieces of a cipher are multiples of 64 bytes, and one block waits for the end.
        let held = if pads && self.job.decrypts { 1 } else { 0 };
        loop {
            self.more()?;
            if self.ended {
                break;
            }
            let whole = match engine {
                Some(_) => self.ahead.len().saturating_sub(held) / 64 * 64,
                None => self.ahead.len(),
            };
            if whole > 0 {
                if let Some(own) = &mut engine {
                    own.run(&mut self.ahead[..whole]);
                }
                write(self.job, &self.ahead[..whole], false)?;
                self.ahead.drain(..whole);
            }
        }
        let decrypts = self.job.decrypts;
        let bad = if decrypts {
            "bad decrypt"
        } else {
            "bad encrypt"
        };
        let mut last = std::mem::take(&mut self.ahead);
        if pads && !decrypts {
            let more = block - last.len() % block;
            last.resize(last.len() + more, more as u8);
        }
        if !last.len().is_multiple_of(block) || pads && decrypts && last.is_empty() {
            let whole = last.len() / block * block;
            if let Some(own) = &mut engine {
                own.run(&mut last[..whole]);
            }
            write(self.job, &last[..whole], true)?;
            return fail(bad);
        }
        if let Some(own) = &mut engine {
            own.run(&mut last);
        }
        let mut good = true;
        if pads && decrypts {
            // The last block is written only once its end has the right form.
            let more = usize::from(last[last.len() - 1]);
            let end = last.len().saturating_sub(more);
            good =
                (1..=block).contains(&more) && last[end..].iter().all(|b| usize::from(*b) == more);
            last.truncate(if good { end } else { last.len() - block });
        }
        write(self.job, &last, true)?;
        match (good, self.broken) {
            (false, _) => fail(bad),
            (_, true) => fail("The Base64 text is broken or ends too early"),
            _ => Ok((self.job.read, self.job.wrote)),
        }
    }
}
