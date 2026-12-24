//! The log file that `logfile` in sudoers(5) names, for people to read. The
//! record that has to be there before a command runs is that of the auth log.
use super::*;
use bu_sys::OpenFlags;
use bu_time::{Timestamp, Zone};
use std::os::unix::fs::OpenOptionsExt;

/// What a record says about the command, as far as it is known.
#[derive(Default)]
pub struct Event {
    pub dir: Vec<u8>,
    pub target: Vec<u8>,
    pub group: Option<Vec<u8>>,
    pub set: Vec<(Vec<u8>, Vec<u8>)>,
    pub command: Vec<OsString>,
}

/// One word. Control characters become `#` and three octal digits. One with
/// white space gets quotes, so that it cannot look like two, or like the next
/// field.
fn word(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for &byte in text {
        match byte {
            b'\'' | b'\\' => out.extend([b'\\', byte]),
            _ if byte.is_ascii_control() => out.extend(format!("#{byte:03o}").bytes()),
            _ => out.push(byte),
        }
    }
    if text.contains(&b' ') {
        out.insert(0, b'\'');
        out.push(b'\'');
    }
    out
}

impl Event {
    /// The fields after the time and the caller.
    fn text(&self, why: Option<&[u8]>, host: Option<&[u8]>, tty: Option<&str>) -> Vec<u8> {
        let mut fields: Vec<Vec<u8>> = Vec::new();
        let mut field = |name: &str, value: Vec<u8>| {
            fields.push([name.as_bytes(), b"=", &value].concat());
        };
        if let Some(host) = host {
            field("HOST", word(host));
        }
        if let Some(tty) = tty {
            field("TTY", word(tty.as_bytes()));
        }
        field("PWD", word(&self.dir));
        field("USER", word(&self.target));
        if let Some(group) = &self.group {
            field("GROUP", word(group));
        }
        if !self.set.is_empty() {
            let set = self.set.iter();
            let set: Vec<_> = set
                .map(|(k, v)| word(&[k, &b"="[..], v].concat()))
                .collect();
            field("ENV", set.join(&b' '));
        }
        let words: Vec<_> = self.command.iter().map(|w| word(w.as_bytes())).collect();
        field("COMMAND", words.join(&b' '));
        if let Some(why) = why {
            fields.insert(0, why.to_vec());
        }
        fields.join(&b" ; "[..])
    }
}

/// Break lines at spaces before they pass the width. Later lines are indented.
fn wrap(text: &[u8], width: usize) -> Vec<u8> {
    const INDENT: &[u8] = b"    ";
    let mut out: Vec<u8> = Vec::new();
    let mut line = 0;
    for (i, word) in text.split(|&b| b == b' ').enumerate() {
        if i > 0 && width > 0 && line + 1 + word.len() > width {
            out.push(b'\n');
            out.extend(INDENT);
            line = INDENT.len();
        } else if i > 0 {
            out.push(b' ');
            line += 1;
        }
        out.extend(word);
        line += word.len();
    }
    out.push(b'\n');
    out
}

fn time(year: bool) -> Option<String> {
    let now = std::time::SystemTime::now();
    let now = now.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    let now = Timestamp::new(i64::try_from(now).ok()?, 0).ok()?;
    // The caller's TZ has no say in a record.
    let zone = Zone::load(None).unwrap_or_else(|_| Zone::utc());
    let form = if year {
        "%b %e %H:%M:%S %Y"
    } else {
        "%b %e %H:%M:%S"
    };
    zone.format(now, form).ok()
}

impl Call<'_> {
    /// Add a record to the log file, if there is one. A file that cannot be
    /// written is reported, and stops nothing.
    pub fn note(&self, why: Option<&[u8]>) {
        let (Some(event), Some(path)) = (&self.event, &self.defaults.logfile) else {
            return;
        };
        let host = self.defaults.log_host.then(|| self.short());
        let mut text = time(self.defaults.log_year)
            .unwrap_or_default()
            .into_bytes();
        text.extend(b" : ");
        text.extend(&self.caller.person.name);
        text.extend(b" : ");
        text.extend(event.text(why, host, self.tty.as_deref()));
        let path = OsStr::from_bytes(path);
        let open = |new: bool| {
            let mut options = File::options();
            options.append(true).create_new(new).mode(0o600);
            options.custom_flags(OpenFlags::NONBLOCK as i32).open(path)
        };
        let file = match open(false) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => open(true).and_then(|file| {
                // Not of the caller's group, which sudo still has.
                std::os::unix::fs::fchown(&file, Some(0), Some(0))?;
                Ok(file)
            }),
            file => file,
        };
        let text = wrap(&text, self.defaults.loglinelen);
        let written = file.and_then(|mut file| file.write_all(&text));
        if let Err(e) = written {
            let why = bu_diag::file_error(&e);
            say(&[
                b"unable to open log file ",
                path.as_bytes(),
                b": ",
                why.as_bytes(),
            ]);
        }
    }
}

#[test]
fn records_stay_one_record() {
    let event = Event {
        dir: b"/tmp/a ; USER=x".to_vec(),
        target: b"root".to_vec(),
        group: None,
        set: vec![(b"A".to_vec(), b"q\nr".to_vec())],
        command: ["/bin/true", "it's", "", "b c"]
            .map(OsString::from)
            .to_vec(),
    };
    let text = event.text(Some(b"command not allowed"), Some(b"box"), Some("pts/1"));
    assert_eq!(
        String::from_utf8(text).unwrap(),
        "command not allowed ; HOST=box ; TTY=pts/1 ; PWD='/tmp/a ; USER=x' ; USER=root ; \
         ENV=A=q#012r ; COMMAND=/bin/true it\\'s  'b c'"
    );
    assert_eq!(wrap(b"aa bb cc", 5), b"aa bb\n    cc\n");
    assert_eq!(wrap(b"a bbbbbbbbb c", 6), b"a\n    bbbbbbbbb\n    c\n");
    assert_eq!(wrap(b"aa bb cc", 0), b"aa bb cc\n");
}
