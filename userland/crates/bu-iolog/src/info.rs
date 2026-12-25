//! What `log` and `log.json` say about a session.
use crate::json::{self, quoted, Value};

/// Who ran which command, where, and when.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Info {
    /// Seconds since 1970, and nanoseconds.
    pub time: (i64, u32),
    pub user: Vec<u8>,
    pub target: Vec<u8>,
    /// The group that the caller asked for.
    pub group: Option<Vec<u8>>,
    /// The terminal's path, if there is one.
    pub tty: Option<Vec<u8>>,
    pub lines: u16,
    pub columns: u16,
    /// The root directory of the command, if it was another one.
    pub root: Option<Vec<u8>>,
    pub dir: Option<Vec<u8>>,
    pub command: Vec<u8>,
    /// Its words, the first of them its own name for itself. `log` alone does not
    /// tell them apart, and then there are none.
    pub words: Vec<Vec<u8>>,
    pub host: Option<Vec<u8>>,
    pub target_id: Option<u32>,
    pub group_id: Option<u32>,
    /// The environments of the command and of the caller, as `NAME=VALUE`.
    pub env: Vec<Vec<u8>>,
    pub callers_env: Vec<Vec<u8>>,
}

impl Info {
    /// The command and its arguments.
    pub fn line(&self) -> Vec<u8> {
        let words = self.words.iter().skip(1).map(Vec::as_slice);
        let words: Vec<_> = [&self.command[..]].into_iter().chain(words).collect();
        words.join(&b' ')
    }

    /// The text of `log`.
    pub(crate) fn plain(&self) -> Vec<u8> {
        let mut out = format!("{}:", self.time.0).into_bytes();
        out.extend(&self.user);
        out.push(b':');
        out.extend(&self.target);
        out.push(b':');
        out.extend(self.group.as_deref().unwrap_or_default());
        out.push(b':');
        out.extend(self.tty.as_deref().unwrap_or(b"unknown"));
        out.extend(format!(":{}:{}\n", self.lines, self.columns).bytes());
        // A line break here would make another command of the rest.
        let dir = self.dir.as_deref().unwrap_or(b"unknown");
        let safe = |b: &u8| if b.is_ascii_control() { b'?' } else { *b };
        out.extend(dir.iter().map(safe));
        out.push(b'\n');
        out.extend(self.line());
        out.push(b'\n');
        out
    }
    /// The text of `log.json`. The original reads no other layout than its own.
    pub(crate) fn json(&self) -> Vec<u8> {
        let mut members = Vec::new();
        let mut put = |name: &str, value: Vec<u8>| {
            members.push([format!("    \"{name}\": ").as_bytes(), &value].concat());
        };
        let number = |n: i64| n.to_string().into_bytes();
        let list = |texts: &[Vec<u8>]| {
            if texts.is_empty() {
                return b"[]".to_vec();
            }
            let texts: Vec<_> = texts
                .iter()
                .map(|text| [b"        ", &quoted(text)[..]].concat())
                .collect();
            [b"[\n", &texts.join(&b",\n"[..])[..], b"\n    ]"].concat()
        };
        let (seconds, nanos) = self.time;
        let time = format!(
            "{{\n        \"seconds\": {seconds},\n        \"nanoseconds\": {nanos}\n    }}"
        );
        put("timestamp", time.into_bytes());
        put("submituser", quoted(&self.user));
        put("command", quoted(&self.command));
        put("runuser", quoted(&self.target));
        if let Some(group) = &self.group {
            put("rungroup", quoted(group));
        }
        if let Some(root) = &self.root {
            put("runchroot", quoted(root));
        }
        if let Some(tty) = &self.tty {
            put("ttyname", quoted(tty));
        }
        if let Some(host) = &self.host {
            put("submithost", quoted(host));
        }
        if let Some(dir) = &self.dir {
            put("submitcwd", quoted(dir));
        }
        if let Some(id) = self.group_id {
            put("rungid", number(id.into()));
        }
        if let Some(id) = self.target_id {
            put("runuid", number(id.into()));
        }
        put("columns", number(self.columns.into()));
        put("lines", number(self.lines.into()));
        put("runargv", list(&self.words));
        put("runenv", list(&self.env));
        put("submitenv", list(&self.callers_env));
        [b"{\n", &members.join(&b",\n"[..])[..], b"\n}\n"].concat()
    }

    /// Read the text of `log.json`. The error says what is wrong with it.
    pub(crate) fn from_json(text: &[u8]) -> Result<Self, String> {
        let value = json::parse(text).map_err(|line| format!("log.json:{line}: syntax error"))?;
        let text = |name| value.get(name).and_then(Value::text).map(<[u8]>::to_vec);
        let list = |name| value.get(name).and_then(Value::texts);
        let id = |name| {
            let number = value.get(name).and_then(Value::number);
            number.and_then(|id| u32::try_from(id).ok())
        };
        // As in the original, a session without a size has that of an old terminal.
        let size = |name, usual| {
            let number = value.get(name).and_then(Value::number);
            number.and_then(|n| u16::try_from(n).ok()).unwrap_or(usual)
        };
        let need = |name| text(name).ok_or_else(|| format!("log.json: no {name}"));
        let time = value.get("timestamp");
        let time = |part| time.and_then(|time| time.get(part)?.number());
        Ok(Self {
            time: (
                time("seconds").ok_or("log.json: no timestamp")?,
                time("nanoseconds").map_or(0, |n| n.clamp(0, 999_999_999) as u32),
            ),
            user: need("submituser")?,
            target: need("runuser")?,
            group: text("rungroup"),
            tty: text("ttyname"),
            lines: size("lines", 24),
            columns: size("columns", 80),
            root: text("runchroot"),
            dir: text("submitcwd"),
            command: need("command")?,
            words: list("runargv").unwrap_or_default(),
            host: text("submithost"),
            target_id: id("runuid"),
            group_id: id("rungid"),
            env: list("runenv").unwrap_or_default(),
            callers_env: list("submitenv").unwrap_or_default(),
        })
    }
    /// Read the text of `log`.
    pub(crate) fn from_plain(text: &[u8]) -> Option<Self> {
        let mut lines = text.splitn(3, |&b| b == b'\n');
        let (head, dir, command) = (lines.next()?, lines.next()?, lines.next()?);
        let fields: Vec<_> = head.split(|&b| b == b':').collect();
        let named = |text: &[u8]| Some(text.to_vec()).filter(|text| !text.is_empty());
        let number = |at: usize| {
            let text = std::str::from_utf8(fields.get(at)?).ok()?;
            text.parse::<u16>().ok()
        };
        let command = command.strip_suffix(b"\n").unwrap_or(command);
        Some(Self {
            time: (std::str::from_utf8(fields[0]).ok()?.parse().ok()?, 0),
            user: named(fields.get(1)?)?,
            target: named(fields.get(2)?)?,
            group: named(fields.get(3)?),
            // As in the original, one that is not known has that as its name.
            tty: named(fields.get(4)?),
            // Old logs have no size.
            lines: number(5).unwrap_or(24),
            columns: number(6).unwrap_or(80),
            dir: named(dir),
            command: named(command)?,
            ..Self::default()
        })
    }
}

#[test]
fn both_files_say_the_same() {
    let info = Info {
        time: (1_798_145_719, 725_530_802),
        user: b"al".to_vec(),
        target: b"root".to_vec(),
        group: None,
        tty: Some(b"/dev/pts/0".to_vec()),
        lines: 30,
        columns: 100,
        root: Some(b"/jail".to_vec()),
        dir: Some(b"/work".to_vec()),
        command: b"/usr/bin/printf".to_vec(),
        words: [&b"printf"[..], b"a b", b"i\x1bj"].map(<[u8]>::to_vec).to_vec(),
        host: Some(b"box".to_vec()),
        target_id: Some(0),
        group_id: None,
        env: vec![b"A=1".to_vec()],
        callers_env: vec![],
    };
    assert_eq!(Info::from_json(&info.json()), Ok(info.clone()));
    let text = info.plain();
    let head = b"1798145719:al:root::/dev/pts/0:30:100\n/work\n/usr/bin/printf a b i\x1bj\n";
    assert_eq!(text, head);
    let plain = Info::from_plain(&text).unwrap();
    assert_eq!((plain.line(), plain.tty, plain.columns), (info.line(), info.tty.clone(), 100));
    // The first lines are the layout of the original.
    let json = String::from_utf8(info.json()).unwrap();
    assert!(json.starts_with(
        "{\n    \"timestamp\": {\n        \"seconds\": 1798145719,\n        \"nanoseconds\": 725530802\n    },\n    \"submituser\": \"al\",\n"
    ));
    assert!(json.ends_with(
        "    \"runenv\": [\n        \"A=1\"\n    ],\n    \"submitenv\": []\n}\n"
    ));
    assert_eq!(Info::from_plain(b"bad"), None);
    assert!(Info::from_json(b"{}").is_err());
}
