//! A file of the names that may log in by a password over TLS (RFC 5054), with a verifier for each
//! in the place of its password. Six fields with tabs between them make a line: V for one that
//! counts or R for one that was taken back, the verifier, the salt, the name, the group, and a note.
use super::{
    args::{Any, Args, Asked, Flag, Rest, Row, SOURCES},
    ca, fail, fault,
    files::{self, Outs},
    keys::Secret,
    Result,
};
use bu_tls::srp;
use std::{
    ffi::OsString,
    fmt::Write,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

const SRP: &[Row] = &[
    ("add", Flag, "add names, or let those count again"),
    ("modify", Flag, "give names another password"),
    ("delete", Flag, "let names count no more"),
    ("list", Flag, "show the names"),
    ("srpvfile", Any("FILE"), "the file of the names"),
    ("config", Any("FILE"), "settings that say which file it is"),
    ("name", Any("SECTION"), "their section"),
    (
        "gn",
        Any("BITS"),
        "the group of a new name: 1024, 1536, 2048, 3072, 4096, 6144, or 8192, which it is else",
    ),
    ("userinfo", Any("TEXT"), "a note about the name"),
    ("passin", Any("SOURCE"), "the password up to now"),
    ("passout", Any("SOURCE"), "the new password"),
    ("verbose", Flag, "say what is done"),
];
/// The digits of the numbers in the file, from 0 to 63.
const DIGITS: &[u8; 64] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz./";
/// A number in digits of six bits, the last of which ends with its last bit.
fn digits(raw: &[u8]) -> Vec<u8> {
    let count = (8 * raw.len()).div_ceil(6);
    let mut out: Vec<u8> = (0..count)
        .map(|at| {
            let bit = |i| match raw.len().checked_sub(1 + i / 8) {
                Some(at) => raw[at] >> (i % 8) & 1,
                None => 0,
            };
            let value = (0..6).fold(0, |own, i| own | bit(6 * at + i) << i);
            DIGITS[usize::from(value)]
        })
        .collect();
    out.reverse();
    out
}
/// The bytes of such a number, without zeros ahead of it. A salt counts like this too.
fn number(text: &[u8]) -> Option<Vec<u8>> {
    let mut out = vec![0; (text.len() * 6).div_ceil(8)];
    let size = out.len();
    for (at, digit) in text.iter().rev().enumerate() {
        let value = DIGITS.iter().position(|own| own == digit)?;
        for i in (0..6).filter(|i| value >> i & 1 == 1) {
            let bit = 6 * at + i;
            out[size - 1 - bit / 8] |= 1 << (bit % 8);
        }
    }
    Some(without_zeros(&out).to_vec())
}

fn without_zeros(raw: &[u8]) -> &[u8] {
    let zeros = raw.iter().take_while(|b| **b == 0).count();
    &raw[zeros..]
}

type Entry = [Vec<u8>; 6];
/// The parts of a line.
const KIND: usize = 0;
const VERIFIER: usize = 1;
const SALT: usize = 2;
const NAME: usize = 3;
const GROUP: usize = 4;
const NOTE: usize = 5;

/// The lines of the file. A backslash goes ahead of a tab in a field, and so no field can end with
/// one, but for the last.
fn parse(raw: &[u8]) -> Option<Vec<Entry>> {
    let mut out = Vec::new();
    for line in raw.split(|b| *b == b'\n') {
        if line.is_empty() || line[0] == b'#' {
            continue;
        }
        let mut fields = vec![Vec::new()];
        for byte in line {
            let own = fields.last_mut()?;
            match byte {
                b'\t' if own.last() == Some(&b'\\') => own[..].last_mut().map(|b| *b = b'\t')?,
                b'\t' => fields.push(Vec::new()),
                own_byte => own.push(*own_byte),
            }
        }
        out.push(fields.try_into().ok()?);
    }
    Some(out)
}
fn text(all: &[Entry]) -> Vec<u8> {
    let mut out = Vec::new();
    for own in all {
        for (at, field) in own.iter().enumerate() {
            if at > 0 {
                out.push(b'\t');
            }
            for byte in field {
                if *byte == b'\t' {
                    out.push(b'\\');
                }
                out.push(*byte);
            }
        }
        out.push(b'\n');
    }
    out
}
/// Whether a line with these comes back from the file as it is.
fn holds(own: &Entry) -> bool {
    parse(&text(std::slice::from_ref(own))).is_some_and(|all| all == [own.clone()])
}

fn shown(name: &[u8]) -> String {
    String::from_utf8_lossy(&bu_tls::printable(name)).into_owned()
}
/// A password that is long enough. `given` is what an option told.
fn password(given: Option<&Secret>, name: &str, twice: bool) -> Result<Secret> {
    let own = match given {
        Some(own) => Secret(own.0.clone()),
        None => files::ask(&format!("Enter pass phrase for {name}:"), twice)?,
    };
    match own.0.len() {
        files::FEWEST..=1023 => Ok(own),
        _ => fail("The password needs 4 to 1023 characters"),
    }
}

struct Work<'a> {
    own: &'a Args,
    all: Vec<Entry>,
    passwords: [Option<Secret>; 2],
}
impl Work<'_> {
    fn find(&self, name: &[u8]) -> Option<usize> {
        let mut all = self.all.iter();
        all.position(|own| own[KIND] != b"I" && own[NAME] == name)
    }
    /// The fields of a name with a password: the verifier, the salt, and the group.
    fn verified(&self, name: &[u8], password: &Secret) -> Result<[Vec<u8>; 3]> {
        let group = self.own.text("gn").unwrap_or("8192".into());
        let salt = bu_cipher::random::<20>().map_err(|e| fault(bu_diag::file_error(&e)))?;
        let bits = group.parse().ok();
        let salt = without_zeros(&salt);
        let Some(own) = bits.and_then(|bits| srp::verifier(bits, salt, (name, &password.0))) else {
            return fail(format!(
                "There is no group {}: it is 1024, 1536, 2048, 3072, 4096, 6144, or 8192",
                shown(group.as_bytes())
            ));
        };
        Ok([
            digits(without_zeros(&own)),
            digits(salt),
            group.as_bytes().to_vec(),
        ])
    }
    /// Show a line, which goes where the messages go.
    fn show(&self, at: usize) {
        let own = &self.all[at];
        let field = |own: &[u8]| String::from_utf8_lossy(&files::visible(own)).into_owned();
        let mut out = format!("User entry \"{}\"", field(&own[NAME]));
        for (at, own) in own.iter().enumerate() {
            let _ = write!(out, "\n  {at} = \"{}\"", field(own));
        }
        bu_sys::eprintln!("{out}");
    }
    fn add(&mut self, name: &[u8]) -> Result<()> {
        let told = shown(name);
        if let Some(at) = self.find(name) {
            self.all[at][KIND] = b"V".to_vec();
            bu_sys::eprintln!("user \"{told}\" reactivated.");
            return Ok(());
        }
        let note = self.note(name)?.unwrap_or_default();
        let stuck = |own: super::Fault| {
            let end =
                format!("Cannot create srp verifier for user \"{told}\", operation abandoned .");
            fault([own.text, end].join("\n"))
        };
        let own = password(self.passwords[1].as_ref(), &told, true).map_err(stuck)?;
        let [verifier, salt, group] = self.verified(name, &own).map_err(stuck)?;
        self.all
            .push([b"V".to_vec(), verifier, salt, name.to_vec(), group, note]);
        Ok(())
    }
    /// The note for a name, if there is one. The file has to hold both.
    fn note(&self, name: &[u8]) -> Result<Option<Vec<u8>>> {
        let note = self
            .own
            .value("userinfo")
            .map(|own| own.as_bytes().to_vec());
        let held = |note: &[u8]| {
            let mut own = Entry::default();
            (own[NAME], own[NOTE]) = (name.to_vec(), note.to_vec());
            own[KIND] = b"V".to_vec();
            holds(&own)
        };
        let told = shown(name);
        if !held(b"") {
            return fail(format!(
                "A name cannot have the end of a line, or a backslash at its end: \"{told}\""
            ));
        }
        if !note.as_deref().is_none_or(held) {
            return fail(format!(
                "A note cannot have the end of a line: user \"{told}\", operation abandoned."
            ));
        }
        Ok(note)
    }
    fn modify(&mut self, name: &[u8]) -> Result<()> {
        let told = shown(name);
        let Some(at) = self.find(name) else {
            return fail(format!(
                "user \"{told}\" does not exist, operation ignored."
            ));
        };
        let note = self.note(name)?;
        let old = password(self.passwords[0].as_ref(), &told, false);
        let right = old.is_ok_and(|old| self.is_right(at, &old));
        if !right {
            return fail(format!(
                "Invalid password for user \"{told}\", operation abandoned."
            ));
        }
        let stuck = |own: super::Fault| {
            let end =
                format!("Cannot create srp verifier for user \"{told}\", operation abandoned.");
            fault([own.text, end].join("\n"))
        };
        let own = password(self.passwords[1].as_ref(), &told, true).map_err(stuck)?;
        let [verifier, salt, group] = self.verified(name, &own).map_err(stuck)?;
        let own = &mut self.all[at];
        own[KIND] = b"V".to_vec();
        own[VERIFIER] = verifier;
        own[SALT] = salt;
        own[GROUP] = group;
        if let Some(note) = note {
            own[NOTE] = note;
        }
        Ok(())
    }
    /// Whether this is the password of a line.
    fn is_right(&self, at: usize, password: &Secret) -> bool {
        let own = &self.all[at];
        let bits = std::str::from_utf8(&own[GROUP]).ok();
        let Some((bits, salt)) = bits
            .and_then(|own| own.parse().ok())
            .zip(number(&own[SALT]))
        else {
            return false;
        };
        let Some(verifier) = srp::verifier(bits, &salt, (&own[NAME], &password.0)) else {
            return false;
        };
        let told = number(&own[VERIFIER]).unwrap_or_default();
        let padded = [vec![0; verifier.len().saturating_sub(told.len())], told].concat();
        bu_tls::quic::same(&padded, &verifier)
    }
    fn delete(&mut self, name: &[u8]) -> Result<()> {
        let told = shown(name);
        let Some(at) = self.find(name) else {
            return fail(format!(
                "user \"{told}\" does not exist, operation ignored. t"
            ));
        };
        self.all[at][KIND] = b"R".to_vec();
        bu_sys::eprintln!("user \"{told}\" revoked. t");
        Ok(())
    }
}

/// The file that the options or the settings name.
fn place(own: &Args) -> Result<PathBuf> {
    if let Some(path) = own.value("srpvfile") {
        if own.has("config") {
            return fail("-srpvfile and -configfile cannot be specified together.");
        }
        return Ok(path.into());
    }
    let (settings, shown) = super::req::settings(own.value("config"))?;
    if own.has("verbose") {
        bu_sys::eprintln!("Using configuration from {shown}");
    }
    let find = |section: &str, name: &str| {
        let missing = || fault(format!("variable lookup failed for {section}::{name}"));
        settings.get(section, name).ok_or_else(missing)
    };
    let section = match own.text("name") {
        Some(own) => own.into_owned(),
        None => find("srp", "default_srp")?,
    };
    find(&section, "srpvfile").map(Into::into)
}
pub fn main(args: &[OsString]) -> Result<()> {
    let tables = &[SRP, SOURCES];
    let own = match Args::read("srp", tables, Rest::None, usize::MAX, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Keep the file of the names that may log in by a password over TLS \
                         (RFC 5054). It has a number for each password, and no password.";
            return super::help("srp [OPTION]... [NAME]...", about, tables);
        }
    };
    let what = ["add", "delete", "modify", "list"];
    let mut asked = own.given.iter().filter(|own| what.contains(&own.0));
    let Some((what, _)) = asked.next() else {
        return fail(
            "Exactly one of the options -add, -delete, -modify -list must be specified.\n\
             srp: Use -help for summary.",
        );
    };
    if asked.next().is_some() {
        return Err(own.wrong("Only one of -add/-delete/-modify/-list"));
    }
    if own.rest.is_empty() && *what != "list" {
        return Err(own.wrong("Need at least one user."));
    }
    if own.rest.len() > 1 && (own.has("passin") || own.has("passout")) {
        return fail(
            "-passin, -passout arguments only valid with one user.\n\
             srp: Use -help for summary.",
        );
    }
    let (passin, passout) = (own.text("passin"), own.text("passout"));
    let passwords = files::passwords(passin.as_deref(), passout.as_deref())?;
    let path = place(&own)?;
    let says = |text: &str| {
        if own.has("verbose") {
            bu_sys::eprintln!("{text}");
        }
    };
    says(&format!(
        "Trying to read SRP verifier file \"{}\"",
        path.display()
    ));
    // One run at a time reads the file and writes a new one.
    let _turn = match *what {
        "list" => None,
        _ => Some(files::Turn::take("srp", std::slice::from_ref(&path))?),
    };
    let all = read(&path)?;
    let mut work = Work {
        own: &own,
        all,
        passwords,
    };
    if *what == "list" {
        bu_sys::eprintln!("List all users");
        for at in (0..work.all.len()).filter(|at| work.all[*at][KIND] != b"I") {
            work.show(at);
        }
    }
    let (mut wrong, mut changes) = (0, false);
    for name in &own.rest {
        let name = name.as_bytes();
        let done = match (*what, work.find(name)) {
            ("add", _) => work.add(name),
            ("modify", _) => work.modify(name),
            ("delete", _) => work.delete(name),
            (_, Some(at)) => {
                work.show(at);
                Ok(())
            }
            (_, None) => fail(format!(
                "user \"{}\" does not exist, ignored. t",
                shown(name)
            )),
        };
        match done {
            Ok(()) => changes |= *what != "list",
            Err(own) => {
                wrong += 1;
                bu_sys::eprintln!("{}", own.text.trim_start_matches('\n'));
            }
        }
    }
    says("User procession done.");
    if changes {
        let mut outs = Outs::default();
        ca::replaced(&mut outs, &path, &text(&work.all), true)?;
        outs.close()?;
        says("srpvfile updated.");
    }
    if wrong > 0 {
        says(&format!("User errors {wrong}."));
        return fail("");
    }
    Ok(())
}
fn read(path: &Path) -> Result<Vec<Entry>> {
    let end = format!(
        "Problem with index file: {} (could not load/parse file)",
        path.display()
    );
    let raw = files::read(Some(path.as_os_str())).map_err(|e| {
        fault(format!(
            "{}: {}\n{end}",
            path.display(),
            bu_diag::file_error(&e)
        ))
    })?;
    parse(&raw).ok_or_else(|| fault(end))
}

#[test]
fn lines_and_their_numbers() {
    let raw = b"V\t1b/\t0k.\tann\\\tb\t1024\t\nR\t1\t2\tbob\t8192\ta note\n";
    let own = parse(raw).unwrap();
    assert_eq!(
        (&own[0][NAME][..], &own[1][NOTE][..]),
        (&b"ann\tb"[..], &b"a note"[..])
    );
    assert_eq!(text(&own), raw);
    assert_eq!(parse(b"# a note\n\n"), Some(Vec::new()));
    assert_eq!(
        (parse(b"V\ta\tb\n"), parse(b"V\t\t\t\t\t\t\n")),
        (None, None)
    );
    assert_eq!(digits(&[0, 1, 0xff]), b"007/");
    assert_eq!(number(b"007/"), Some(vec![1, 0xff]));
    assert_eq!((number(b"/0"), number(b"0-")), (Some(vec![15, 192]), None));
    // A number of 20 bytes is 160 bits in 27 digits.
    let salt: [u8; 20] = std::array::from_fn(|i| 255 - i as u8);
    assert_eq!(digits(&salt).len(), 27);
    assert_eq!(number(&digits(&salt)), Some(salt.to_vec()));
    bu_damage::run("srp", 5000, 1 << 20, &[raw.to_vec()], |raw| {
        if let Some(own) = parse(raw) {
            assert_eq!(parse(&text(&own)), Some(own));
        }
    });
}

/// Whatever the file takes comes back as it was, next to other lines too, and it takes all but the
/// end of a line and a backslash at the end of a name.
#[test]
fn fields_there_and_back() {
    let mut random = bu_damage::Random(7);
    let mut held = Vec::new();
    for _ in 0..20_000 {
        let mut own = Entry::default();
        own[KIND] = b"V".to_vec();
        for at in [NAME, NOTE] {
            let size = random.below(5);
            own[at] = (0..size).map(|_| b"\\\t\n\r#V"[random.below(6)]).collect();
        }
        let ends = own.iter().any(|field| field.contains(&b'\n'));
        assert_eq!(holds(&own), !ends && !own[NAME].ends_with(b"\\"), "{own:?}");
        if holds(&own) {
            held.push(own);
        }
    }
    assert!(held.len() > 5000);
    assert_eq!(parse(&text(&held)), Some(held));
}
