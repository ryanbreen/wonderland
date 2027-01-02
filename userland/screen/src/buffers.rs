//! The paste buffer of each user, the registers, and the files that they and pictures of windows go to.
use crate::{
    encoding::Encoding,
    model::{Action, Context, Id, Session},
    prompt::Ask,
};
use bu_mux::text;
use bu_sys::OpenFlags;
use std::{
    fs::OpenOptions,
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

/// A file this big is no text to paste.
const MOST: u64 = 64 << 20;

fn wrong_file() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "Not a regular file")
}

/// What is in a file. A pipe would keep all windows waiting, and so it has to be a regular one.
fn read_file(path: &Path, shared: bool) -> io::Result<Vec<u8>> {
    let flags = OpenFlags::NONBLOCK | if shared { OpenFlags::NOFOLLOW } else { 0 };
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags as i32)
        .open(path)?;
    check(&file, shared)?;
    let mut out = Vec::new();
    if file.take(MOST + 1).read_to_end(&mut out)? as u64 > MOST {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(out)
}

/// A file in a folder for all, such as `/tmp`, has to be the user's own: anyone could have put it there.
fn check(file: &std::fs::File, shared: bool) -> io::Result<()> {
    let about = file.metadata()?;
    if !about.is_file() {
        return Err(wrong_file());
    }
    if shared && about.uid() != bu_sys::user_ids().0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

/// Write a file. A `shared` one is in a folder for all: no link there is followed, and nobody else can read it.
pub fn write_file(path: &Path, appends: bool, shared: bool, bytes: &[u8]) -> io::Result<()> {
    let flags = OpenFlags::NONBLOCK | if shared { OpenFlags::NOFOLLOW } else { 0 };
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create(true)
        .append(appends)
        .custom_flags(flags as i32);
    if shared {
        options.mode(0o600);
    } else {
        options.truncate(!appends);
    }
    let mut file = options.open(path)?;
    // It loses what was in it only once it is known whose it is.
    if shared {
        check(&file, true)?;
        file.set_len(0)?;
    }
    file.write_all(bytes)
}

/// Split `-e ENCODING` or `-eENCODING` off.
fn encoded(words: &[String]) -> Result<(Option<Encoding>, &[String]), String> {
    let (name, rest) = match words {
        [first, name, rest @ ..] if first == "-e" => (name.as_str(), rest),
        [first, rest @ ..] if first.len() > 2 && first.starts_with("-e") => (&first[2..], rest),
        _ => return Ok((None, words)),
    };
    Encoding::named(name)
        .map(|encoding| (Some(encoding), rest))
        .ok_or_else(|| format!("unknown encoding '{name}'"))
}

impl Session {
    /// A file of someone who is in a window: relative to the folder of that.
    pub fn file_at(&self, context: &Context, name: &str) -> PathBuf {
        let folder = self
            .window(context.window)
            .map_or(&self.folder, |window| &window.folder);
        Path::new(&bu_sys::os_string(text::to_bytes(folder)))
            .join(bu_sys::os_string(text::to_bytes(name)))
    }

    /// The name of a register: one character.
    fn register_named(&mut self, context: &Context, command: &str, word: &str) -> Option<u8> {
        let key = crate::parse::one_key(word);
        if key.is_none() {
            self.complain(
                context,
                &format!("{command}: character, ^x, or (octal) \\032 expected."),
            );
        }
        key
    }

    /// What `paste` reads and writes as the register `.` is the paste buffer. The table has a place for a `.` too, which only
    /// `readreg .` fills and only `process .` reads, as in the original.
    fn register(&self, user: usize, key: u8) -> &[u8] {
        if key == b'.' {
            &self.users[user].buffer
        } else {
            self.registers.get(&key).map_or(&[], Vec::as_slice)
        }
    }

    fn fill_register(&mut self, user: usize, key: u8, bytes: Vec<u8>) {
        if key == b'.' {
            self.users[user].buffer = bytes;
        } else {
            self.registers.insert(key, bytes);
        }
    }

    pub fn paste_registers(&mut self, context: &Context, words: &[String]) {
        let Some(first) = words.first() else {
            if let Some(id) = context.display {
                self.ask(
                    id,
                    "Paste from register:",
                    Ask::Key(Action {
                        name: "paste",
                        words: Vec::new(),
                    }),
                    "",
                );
            }
            return;
        };
        let bytes: Vec<u8> = text::to_bytes(first)
            .iter()
            .flat_map(|&key| self.register(context.user, key).to_vec())
            .collect();
        if bytes.is_empty() {
            return self.say(context, "empty buffer");
        }
        if let Some(to) = words.get(1) {
            let Some(key) = self.register_named(context, "paste", to) else {
                return;
            };
            return self.fill_register(context.user, key, bytes);
        }
        let Some(window) = context.window else {
            return self.complain(context, "paste: window required");
        };
        if !self.may_write(context) {
            return;
        }
        // A line is ended by the key for that. Scripts send commands like this, and so they are typed and not marked as a paste.
        self.paste(
            window,
            &bytes
                .iter()
                .map(|&byte| if byte == b'\n' { b'\r' } else { byte })
                .collect::<Vec<u8>>(),
        );
    }

    pub fn read_register(&mut self, context: &Context, words: &[String]) {
        let (encoding, words) = match encoded(words) {
            Ok(found) => found,
            Err(message) => return self.complain(context, &format!("readreg: {message}")),
        };
        match words {
            [] => {
                if let Some(id) = context.display {
                    self.ask(
                        id,
                        "Copy to register:",
                        Ask::Key(Action {
                            name: "readreg",
                            words: Vec::new(),
                        }),
                        "",
                    );
                }
            }
            [key] => {
                let Some(key) = self.register_named(context, "readreg", key) else {
                    return;
                };
                let bytes = self.users[context.user].buffer.clone();
                let count = bytes.len();
                self.registers.insert(key, bytes);
                self.say(
                    context,
                    &format!(
                        "Copied {count} characters into register {}",
                        crate::parse::name(key)
                    ),
                );
            }
            [key, file] => {
                let Some(key) = self.register_named(context, "readreg", key) else {
                    return;
                };
                if let Some(bytes) = self.slurp(context, file, false, encoding) {
                    self.registers.insert(key, bytes);
                }
            }
            _ => self.complain(context, "readreg: too many arguments"),
        }
    }

    pub fn set_register(&mut self, context: &Context, words: &[String]) {
        let (encoding, words) = match encoded(words) {
            Ok(found) => found,
            Err(message) => return self.complain(context, &format!("register: {message}")),
        };
        let [key, value] = words else {
            return self.complain(context, "register: two or four arguments required");
        };
        let Some(key) = self.register_named(context, "register", key) else {
            return;
        };
        let bytes = text::to_bytes(value);
        let bytes = encoding.map_or_else(|| bytes.clone(), |encoding| encoding.read(&bytes));
        self.fill_register(context.user, key, bytes);
    }

    fn slurp(
        &mut self,
        context: &Context,
        name: &str,
        shared: bool,
        encoding: Option<Encoding>,
    ) -> Option<Vec<u8>> {
        let path = self.file_at(context, name);
        match read_file(&path, shared) {
            Ok(bytes) => {
                let bytes =
                    encoding.map_or_else(|| bytes.clone(), |encoding| encoding.read(&bytes));
                self.say(
                    context,
                    &format!("Slurped {} characters into buffer", bytes.len()),
                );
                Some(bytes)
            }
            Err(error) => {
                self.say(
                    context,
                    &format!("no {name} -- no slurp: {}", bu_diag::file_error(&error)),
                );
                None
            }
        }
    }

    pub fn read_buffer(&mut self, context: &Context, words: &[String]) {
        let (encoding, words) = match encoded(words) {
            Ok(found) => found,
            Err(message) => return self.complain(context, &format!("readbuf: {message}")),
        };
        let name = words
            .first()
            .cloned()
            .unwrap_or_else(|| self.settings.buffer_file.clone());
        if let Some(bytes) = self.slurp(context, &name, words.is_empty(), encoding) {
            self.users[context.user].buffer = bytes;
        }
    }

    pub fn write_buffer(&mut self, context: &Context, words: &[String]) {
        let (encoding, words) = match encoded(words) {
            Ok(found) => found,
            Err(message) => return self.complain(context, &format!("writebuf: {message}")),
        };
        let shared = words.is_empty();
        let name = words
            .first()
            .cloned()
            .unwrap_or_else(|| self.settings.buffer_file.clone());
        let bytes = &self.users[context.user].buffer;
        if bytes.is_empty() {
            return self.say(context, "empty buffer");
        }
        let bytes = encoding.map_or_else(
            || bytes.clone(),
            |encoding| encoding.write(bytes).into_owned(),
        );
        let path = self.file_at(context, &name);
        let message = match write_file(&path, false, shared, &bytes) {
            Ok(()) => format!("Copybuffer written to \"{name}\"."),
            Err(error) => format!("Cannot open \"{name}\": {}", bu_diag::file_error(&error)),
        };
        self.note(context, &message);
    }

    pub fn remove_buffer(&mut self, context: &Context) {
        let name = self.settings.buffer_file.clone();
        let message = match std::fs::remove_file(self.file_at(context, &name)) {
            Ok(()) => format!("{name} removed"),
            Err(error) => format!("{name} not removed: {}", bu_diag::file_error(&error)),
        };
        self.say(context, &message);
    }

    /// Write what a window shows to a file.
    pub fn hard_copy(&mut self, context: &Context, words: &[String]) {
        let (all, words) = match words {
            [first, rest @ ..] if first == "-h" => (true, rest),
            words => (false, words),
        };
        if words.len() > 1 {
            return self.complain(context, "hardcopy: -h or a file expected");
        }
        if context
            .window
            .is_some_and(|window| self.is_hidden_from(context, window))
        {
            return;
        }
        let Some(window) = self.window(context.window) else {
            return;
        };
        let mut bytes = text::to_bytes(&self.window_text(window, all));
        let line = format!(">{}<\n", "=".repeat(window.vt.size().0.saturating_sub(2)));
        let name = match (words.first(), &self.settings.hardcopy_folder) {
            (Some(name), _) => name.clone(),
            (None, Some(folder)) => format!("{folder}/hardcopy.{}", window.number),
            (None, None) => format!("hardcopy.{}", window.number),
        };
        let path = self.file_at(context, &name);
        let appends = self.settings.hardcopy_append
            && std::fs::metadata(&path).is_ok_and(|file| file.len() > 0);
        if appends {
            bytes.splice(..0, line.into_bytes());
        }
        let message = match write_file(&path, appends, false, &bytes) {
            Ok(()) => format!(
                "Screen image {} \"{name}\".",
                if appends { "appended to" } else { "written to" }
            ),
            Err(_) => format!("Cannot open \"{name}\""),
        };
        self.note(context, &message);
    }

    /// Characters that are typed by two others.
    pub fn enter_digraph(&mut self, id: Id, typed: &str) {
        let mut chars = typed.chars();
        let number = |digits: &str, radix| {
            u32::from_str_radix(digits, radix)
                .ok()
                .and_then(char::from_u32)
        };
        let found = if let Some(digits) = typed
            .strip_prefix("U+")
            .or_else(|| typed.strip_prefix("0x"))
        {
            number(digits, 16)
        } else if typed.starts_with('0') && typed.len() > 1 {
            number(typed, 8)
        } else {
            match (chars.next(), chars.next()) {
                (Some(a), Some(b)) => self
                    .digraphs
                    .get(&(a, b))
                    .copied()
                    .or_else(|| digraph(a, b))
                    .or_else(|| digraph(b, a)),
                _ => None,
            }
        };
        match found {
            Some(c) => self.feed(id, c.encode_utf8(&mut [0; 4]).as_bytes()),
            None => self.tell(id, "Unknown digraph"),
        }
    }
}

/// The characters that RFC 1345 has a pair for, as far as one meets them in Latin letters, in Greek, and among signs.
#[rustfmt::skip]
const PAIRS: &[(&str, &str)] = &[
    ("!", "ÀÈÌÒÙàèìòùǸǹ=AEIOUaeiouNn"), ("'", "ÁÉÍÓÚÝáéíóúýĆćĹĺŃńŔŕŚśŹź=AEIOUYaeiouyCcLlNnRrSsZz"), (">", "ÂÊÎÔÛâêîôûĈĉĜĝĤĥĴĵŜŝŴŵŶŷ=AEIOUaeiouCcGgHhJjSsWwYy"), ("?", "ÃÑÕãñõĨĩŨũ=ANOanoIiUu"),
    ("\"", "ÄËÏÖÜäëïöüÿŸ=AEIOUaeiouyY"), (":", "ÄËÏÖÜäëïöüÿŸ=AEIOUaeiouyY"), (",", "ÇçĢģĶķĻļŅņŖŗŞşŢţ=CcGgKkLlNnRrSsTt"), ("-", "ĀāĒēĪīŌōŪū=AaEeIiOoUu"), ("(", "ĂăĔĕĞğĬĭŎŏŬŭ=AaEeGgIiOoUu"),
    (".", "ĊċĖėĠġİŻż=CcEeGgIZz"), (";", "ĄąĘęĮįŲų=AaEeIiUu"), ("<", "ČčĎďĚěŇňŘřŠšŤťŽž=CcDdEeNnRrSsTtZz"), ("/", "ØøĐđĦħŁłŦŧ=OoDdHhLlTt"), ("0", "Ůů=Uu"),
    ("*", "ΑΒΓΔΕΖΗΘΙΚΛΜΝΞΟΠΡΣΤΥΦΧΨΩαβγδεζηθικλμνξοπρστυφχψω=ABGDEZYHIKLMNCOPRSTUFXQWabgdezyhiklmncoprstufxqw"),
];
const SINGLE: &str = "AAÅ aaå AEÆ aeæ D-Ð d-ð THÞ thþ ssß OEŒ oeœ i.ı NGŊ ngŋ Eu€ Ct¢ Pd£ Cu¤ Ye¥ BB¦ SE§ Co© Rg® <<« >>» NO¬ DG° +-± 1S¹ 2S² 3S³ Myµ PI¶ .M· -aª -oº 14¼ 12½ 34¾ *X× -:÷ !I¡ ?I¿ TM™ -N– -M— '6‘ '9’ \"6“ \"9” /-† /=‡ ,.… OK✓ XX✗ <-← ->→ -!↑ -v↓ !=≠ =<≤ >=≥ 00∞ RT√ sB■ Sb∙";

fn digraph(a: char, b: char) -> Option<char> {
    // Pairs that are no letter with a mark come first.
    SINGLE
        .split(' ')
        .find_map(|entry| {
            let mut chars = entry.chars();
            (chars.next() == Some(a) && chars.next() == Some(b)).then(|| chars.next())?
        })
        .or_else(|| {
            let (made, plain) = PAIRS
                .iter()
                .find(|(mark, _)| mark.starts_with(b))?
                .1
                .split_once('=')?;
            made.chars().nth(plain.chars().position(|c| c == a)?)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_have_their_characters() {
        for (marks, both) in PAIRS {
            let (made, plain) = both.split_once('=').unwrap();
            assert_eq!(made.chars().count(), plain.chars().count(), "{marks}");
        }
        assert!(SINGLE.split(' ').all(|entry| entry.chars().count() == 3));
        assert_eq!(
            (
                digraph('a', '"'),
                digraph('s', 's'),
                digraph('W', '*'),
                digraph('E', 'u'),
                digraph('q', 'q')
            ),
            (Some('ä'), Some('ß'), Some('Ω'), Some('€'), None)
        );
    }

    #[test]
    fn an_encoding_comes_first() {
        let words: Vec<String> = ["-e", "latin1", "file"].map(str::to_owned).to_vec();
        assert_eq!(
            encoded(&words).unwrap(),
            (Some(Encoding::LATIN1), &words[2..])
        );
        assert_eq!(encoded(&words[2..]).unwrap(), (None, &words[2..]));
        assert!(encoded(&["-enothing".to_owned()]).is_err());
    }
}
