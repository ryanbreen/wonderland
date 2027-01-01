//! The locale of messages, characters, times, and the order of texts: Vim's reference manual,
//! mlang.txt.
use super::{Editor, Result, WRITE};
use bu_collate::Collation;
use bu_nls::{find, Reader, Times};
use std::{
    ffi::{OsStr, OsString},
    io::Write,
    os::unix::ffi::{OsStrExt, OsStringExt},
};

const CANNOT_SET: &str = "E197: Cannot set language to";
/// The kinds of a locale, in the order of `Editor::tongues`, and the variables that name them in
/// the environment.
const KINDS: [(&str, &str); 4] = [
    ("messages", "LC_MESSAGES"),
    ("ctype", "LC_CTYPE"),
    ("time", "LC_TIME"),
    ("collate", "LC_COLLATE"),
];
const TIME: usize = 2;
const COLLATE: usize = 3;

/// The locale of each kind that :language set, and nothing for one that is that of the
/// environment.
pub(crate) type Tongues = [Option<Vec<u8>>; KINDS.len()];

/// Whether the system has a locale.
fn is_there(name: &[u8]) -> bool {
    let name = OsStr::from_bytes(name);
    let all = |key: &str| match key {
        "LC_ALL" => Some(name.to_owned()),
        key => std::env::var_os(key),
    };
    find::is_builtin(name) || bu_nls::is_plain(name) || bu_nls::is_installed_in(&all)
}

/// The kind that a word names, which can be short.
fn kind_named(args: &[u8]) -> Option<(usize, &[u8])> {
    let end = args.iter().position(u8::is_ascii_whitespace);
    let (word, rest) = args.split_at(end.unwrap_or(args.len()));
    let fits = |name: &str| word.len() >= 3 && name.as_bytes().starts_with(word);
    let kind = KINDS.iter().position(|(name, _)| fits(name))?;
    Some((kind, rest.trim_ascii_start()))
}

impl Editor {
    /// The name of the locale of a kind, by the variable of the environment that names it.
    fn tongue(&self, kind: usize) -> Vec<u8> {
        if let Some(name) = &self.tongues[kind] {
            return name.clone();
        }
        let (name, _) = bu_nls::current(KINDS[kind].1);
        match find::is_builtin(&name) || !is_there(name.as_bytes()) {
            true => b"C".to_vec(),
            false => name.into_vec(),
        }
    }

    /// The value of `v:lang` and its relatives.
    pub(crate) fn tongue_named(&self, name: &[u8]) -> Vec<u8> {
        let all: [&[u8]; KINDS.len()] = [b"lang", b"ctype", b"lc_time", b"collate"];
        self.tongue(all.iter().position(|own| *own == name).unwrap_or(0))
    }

    /// The variables of the environment, with the locale of a kind as it is here.
    fn tongue_variables(&self, kind: usize) -> impl Fn(&str) -> Option<OsString> + '_ {
        move |key| match (&self.tongues[kind], key) {
            (Some(name), "LC_ALL") => Some(OsStr::from_bytes(name).to_owned()),
            _ => std::env::var_os(key),
        }
    }

    /// How the locale orders texts.
    pub(crate) fn collation(&self) -> Collation {
        Collation::of(&self.tongue_variables(COLLATE), Reader::Program)
    }

    /// The names of days and months in the locale.
    pub(crate) fn times(&self) -> Times {
        Times::of(&self.tongue_variables(TIME), Reader::Program)
    }

    /// :language, which shows or sets the locale of one kind or of all.
    pub(crate) fn language_command(&mut self, args: &[u8], out: &mut dyn Write) -> Result<()> {
        let (kind, name) = match kind_named(args) {
            Some((kind, name)) => (Some(kind), name),
            None => (None, args),
        };
        if name.is_empty() {
            let of = kind.map_or(String::new(), |kind| format!("{} ", KINDS[kind].0));
            let all: Vec<_> = (0..KINDS.len()).map(|kind| self.tongue(kind)).collect();
            let name = match kind {
                Some(kind) => all[kind].clone(),
                None if all.iter().all(|name| *name == all[0]) => all[0].clone(),
                None => {
                    let named = KINDS.iter().zip(&all);
                    let named = named.map(|((_, key), name)| [key.as_bytes(), b"=", name].concat());
                    named.collect::<Vec<_>>().join(&b';')
                }
            };
            let line = [
                format!("Current {of}language: \"").as_bytes(),
                &name,
                b"\"\n",
            ]
            .concat();
            return out.write_all(&line).map_err(|_| WRITE);
        }
        if name.contains(&0) || !is_there(name) {
            let name = [b"\"", name, b"\""].concat();
            return Err(self.blame(&name, CANNOT_SET));
        }
        // The other kinds stay what they are without LC_ALL.
        for at in 0..KINDS.len() {
            self.tongues[at] = Some(self.tongue(at));
        }
        // Measured: what programs get that run from here.
        std::env::set_var("LC_ALL", "");
        if matches!(kind, None | Some(0)) {
            let value = OsStr::from_bytes(name);
            if kind.is_none() {
                std::env::set_var("LANGUAGE", "");
                std::env::set_var("LANG", value);
            }
            std::env::set_var(KINDS[0].1, value);
        }
        let own = match name {
            b"POSIX" => b"C",
            name => name,
        };
        for (at, tongue) in self.tongues.iter_mut().enumerate() {
            if kind.is_none_or(|kind| kind == at) {
                *tongue = Some(own.to_vec());
            }
        }
        Ok(())
    }
}

/// The names of the locales of the system, as locale(1) lists them.
pub(crate) fn names() -> Vec<Vec<u8>> {
    let made = std::process::Command::new("locale")
        .arg("-a")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    let text = made.map_or(Vec::new(), |made| made.stdout);
    let lines = text.split(|&b| b == b'\n').filter(|line| !line.is_empty());
    lines.map(<[u8]>::to_vec).collect()
}
