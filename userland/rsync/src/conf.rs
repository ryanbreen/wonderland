//! The configuration of a daemon: rsyncd.conf(5). What is wrong in it is an error with the line and the name, so that
//! nobody believes in a protection that is not there.
use crate::{access, guest, modes::Modes, rules::{Rules, Way}, say::Shown};
use std::{collections::BTreeMap, rc::Rc};

/// What a value can be.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    Yes,
    /// Yes, no, or neither.
    Maybe,
    Number,
    Port,
    Facility,
    Digest,
    Hosts,
    Modes,
    /// Rules, and patterns to take in or to leave out.
    Rules(Way),
    Users,
    Refusals,
}
/// Whether a parameter is one of the daemon, or of each module.
const ALL: bool = true;
const ONE: bool = false;
/// Every parameter, with what it is if nobody sets it.
const KNOWN: &[(&str, bool, Kind, &str)] = &[
    ("motd file", ALL, Kind::Text, ""),
    ("pid file", ALL, Kind::Text, ""),
    ("port", ALL, Kind::Port, "873"),
    ("address", ALL, Kind::Text, ""),
    ("socket options", ALL, Kind::Text, ""),
    // rsyncd.conf(5) has 5. Of 20 clients that come at once, most would wait a second then.
    ("listen backlog", ALL, Kind::Number, "128"),
    // Of those that have not yet said what they want: in all, and from one address.
    ("max new connections", ALL, Kind::Number, "256"),
    ("max new connections per host", ALL, Kind::Number, "64"),
    ("daemon chroot", ALL, Kind::Text, ""),
    ("daemon uid", ALL, Kind::Text, ""),
    ("daemon gid", ALL, Kind::Text, ""),
    ("proxy protocol", ALL, Kind::Yes, "no"),
    ("proxy protocol hosts", ALL, Kind::Hosts, ""),
    ("comment", ONE, Kind::Text, ""),
    ("path", ONE, Kind::Text, ""),
    ("use chroot", ONE, Kind::Maybe, "unset"),
    ("name converter", ONE, Kind::Text, ""),
    ("numeric ids", ONE, Kind::Maybe, "unset"),
    ("munge symlinks", ONE, Kind::Maybe, "unset"),
    ("insecure links", ONE, Kind::Yes, "no"),
    ("charset", ONE, Kind::Text, ""),
    ("max connections", ONE, Kind::Number, "0"),
    ("log file", ONE, Kind::Text, ""),
    ("syslog facility", ONE, Kind::Facility, "daemon"),
    ("syslog tag", ONE, Kind::Text, "rsyncd"),
    ("max verbosity", ONE, Kind::Number, "1"),
    ("lock file", ONE, Kind::Text, "/var/run/rsyncd.lock"),
    ("read only", ONE, Kind::Yes, "yes"),
    ("write only", ONE, Kind::Yes, "no"),
    ("open noatime", ONE, Kind::Maybe, "unset"),
    ("list", ONE, Kind::Yes, "yes"),
    ("uid", ONE, Kind::Text, ""),
    ("gid", ONE, Kind::Text, ""),
    ("fake super", ONE, Kind::Yes, "no"),
    ("filter", ONE, Kind::Rules(Way::Filter), ""),
    ("include from", ONE, Kind::Text, ""),
    ("include", ONE, Kind::Rules(Way::Include), ""),
    ("exclude from", ONE, Kind::Text, ""),
    ("exclude", ONE, Kind::Rules(Way::Exclude), ""),
    ("incoming chmod", ONE, Kind::Modes, ""),
    ("outgoing chmod", ONE, Kind::Modes, ""),
    ("auth users", ONE, Kind::Users, ""),
    ("secrets file", ONE, Kind::Text, ""),
    ("auth digest", ONE, Kind::Digest, ""),
    ("strict modes", ONE, Kind::Yes, "yes"),
    ("hosts allow", ONE, Kind::Hosts, ""),
    ("hosts deny", ONE, Kind::Hosts, ""),
    ("reverse lookup", ONE, Kind::Yes, "yes"),
    ("forward lookup", ONE, Kind::Yes, "yes"),
    ("ignore errors", ONE, Kind::Yes, "no"),
    ("ignore nonreadable", ONE, Kind::Yes, "no"),
    ("transfer logging", ONE, Kind::Yes, "no"),
    ("log format", ONE, Kind::Text, "%o %h [%a] %m (%u) %f %l"),
    ("timeout", ONE, Kind::Number, "0"),
    ("refuse options", ONE, Kind::Refusals, ""),
    ("dont compress", ONE, Kind::Text, ""),
    ("early exec", ONE, Kind::Text, ""),
    ("pre-xfer exec", ONE, Kind::Text, ""),
    ("post-xfer exec", ONE, Kind::Text, ""),
    ("temp dir", ONE, Kind::Text, ""),
];

/// The values that somebody has set, by the names of `KNOWN`.
#[derive(Clone, Default, Debug)]
pub struct Values(Rc<BTreeMap<&'static str, Vec<u8>>>);
impl Values {
    fn raw(&self, name: &str) -> &[u8] {
        debug_assert!(KNOWN.iter().any(|known| known.0 == name), "{name}");
        let usual = || KNOWN.iter().find(|known| known.0 == name).map_or("", |known| known.3);
        self.0.get(name).map_or_else(|| usual().as_bytes(), |value| value)
    }
    /// A text, with what its variables are now.
    pub fn text(&self, name: &str) -> Vec<u8> {
        filled(self.raw(name), &variable)
    }
    /// The same if it is not empty.
    pub fn some(&self, name: &str) -> Option<Vec<u8>> {
        Some(self.text(name)).filter(|text| !text.is_empty())
    }
    /// The text as it stands in the file.
    pub fn written(&self, name: &str) -> &[u8] {
        self.raw(name)
    }
    pub fn maybe(&self, name: &str) -> Option<bool> {
        switch(self.raw(name)).flatten()
    }
    pub fn yes(&self, name: &str) -> bool {
        self.maybe(name) == Some(true)
    }
    pub fn modes(&self, name: &str) -> Modes {
        let mut modes = Modes::default();
        modes.add(&self.text(name));
        modes
    }
    /// Whether the values are right that have a variable in them.
    pub fn check(&self) -> Result<(), String> {
        for (name, of_all, kind, _) in KNOWN {
            if !of_all && self.raw(name).contains(&b'%') {
                fits(*kind, &self.text(name)).map_err(|what| format!("{name}: {what}"))?;
            }
        }
        Ok(())
    }
    pub fn number(&self, name: &str) -> i64 {
        number(self.raw(name)).unwrap_or(0)
    }
}
#[derive(Clone, Debug)]
pub struct Module {
    pub name: Vec<u8>,
    pub values: Values,
}
/// A whole configuration.
#[derive(Clone, Default, Debug)]
pub struct Conf {
    pub all: Values,
    pub modules: Vec<Module>,
}

/// A variable of the environment.
pub fn variable(name: &str) -> Option<Vec<u8>> {
    std::env::var_os(name).map(std::os::unix::ffi::OsStringExt::into_vec)
}
/// TEXT with the values of the variables in it. What is no reference to one that is there stays as it is.
pub fn filled(text: &[u8], value: &dyn Fn(&str) -> Option<Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((b, next)) = rest.split_first() {
        rest = next;
        if *b != b'%' {
            out.push(*b);
            continue;
        }
        let name = rest.iter().take_while(|b| b.is_ascii_alphanumeric() || **b == b'_').count();
        let ends = rest.get(name) == Some(&b'%');
        match std::str::from_utf8(&rest[..name]).ok().filter(|_| ends) {
            Some("") => {
                out.push(b'%');
                rest = &rest[1..];
            }
            Some(known) if value(known).is_some() => {
                out.extend(value(known).unwrap_or_default());
                rest = &rest[name + 1..];
            }
            _ => out.push(b'%'),
        }
    }
    out
}
/// What a yes or no is, `Some(None)` for neither, and nothing for another word.
fn switch(value: &[u8]) -> Option<Option<bool>> {
    Some(match &value.to_ascii_lowercase()[..] {
        b"yes" | b"true" | b"1" => Some(true),
        b"no" | b"false" | b"0" => Some(false),
        b"unset" => None,
        _ => return None,
    })
}
fn number(value: &[u8]) -> Option<i64> {
    std::str::from_utf8(value).ok()?.parse::<i32>().ok().map(i64::from)
}
/// The names of a list, which has commas alone between them if it begins with one.
pub fn list(text: &[u8]) -> Vec<&[u8]> {
    let commas = text.trim_ascii_start().first() == Some(&b',');
    let parts = text.split(move |b| *b == b',' || !commas && b.is_ascii_whitespace());
    parts.map(<[u8]>::trim_ascii).filter(|part| !part.is_empty()).collect()
}

/// So many files can be in each other.
const DEEP: usize = 16;
/// Reads one file, and those in it.
struct Reader<'a> {
    conf: Conf,
    /// What a new module begins with.
    usual: Values,
    /// The module that parameters are for now.
    now: Option<usize>,
    /// Names that the command line has set.
    fixed: &'a [&'static str],
    deep: usize,
}
fn set(values: &mut Values, name: &'static str, value: Vec<u8>) {
    Rc::make_mut(&mut values.0).insert(name, value);
}
/// The parameter that is called NAME, whatever blanks are in it.
fn known(name: &[u8]) -> Option<&'static (&'static str, bool, Kind, &'static str)> {
    let bare = |name: &[u8]| -> Vec<u8> { name.iter().filter(|b| !b.is_ascii_whitespace()).map(u8::to_ascii_lowercase).collect() };
    let name = bare(name);
    KNOWN.iter().find(|known| bare(known.0.as_bytes()) == name)
}
/// Whether VALUE can be one for a parameter of this KIND. Gives it as it is kept, or what is wrong.
fn fit(kind: Kind, value: &[u8]) -> Result<Vec<u8>, String> {
    let late = matches!(kind, Kind::Text | Kind::Hosts | Kind::Modes | Kind::Rules(_) | Kind::Users | Kind::Refusals);
    let value = if late { value.to_vec() } else { filled(value, &variable) };
    // What has a variable in it is looked at when it is used.
    if late && value.contains(&b'%') {
        return Ok(value);
    }
    fits(kind, &value).map(|()| value)
}
fn fits(kind: Kind, value: &[u8]) -> Result<(), String> {
    let wrong = |what: &str| Err(format!("{} is no {what}", Shown(value)));
    match kind {
        Kind::Text => {}
        Kind::Yes if switch(value).flatten().is_none() => return wrong("yes or no"),
        Kind::Maybe if switch(value).is_none() => return wrong("yes or no"),
        Kind::Number if number(value).is_none() => return wrong("number"),
        Kind::Port if !number(value).is_some_and(|n| (1..1 << 16).contains(&n)) => return wrong("port"),
        Kind::Facility if access::facility(value).is_none() => return wrong("facility of syslog"),
        Kind::Digest if !value.is_empty() && !access::SUMS.split(' ').any(|sum| value.eq_ignore_ascii_case(sum.as_bytes())) => return wrong("digest that rsync has"),
        Kind::Hosts => drop(access::hosts(value)?),
        Kind::Modes if !value.is_empty() && !Modes::default().add(value) => return wrong("mode for files"),
        Kind::Rules(way) => drop(Rules::default().add_all(value, way).map_err(|quit| quit.said)?),
        Kind::Users => access::users(value)?,
        Kind::Refusals => drop(guest::refusals(value)?),
        _ => {}
    }
    Ok(())
}
impl Reader<'_> {
    fn file(&mut self, path: &[u8]) -> Result<(), String> {
        let named = |line: usize, what: String| format!("{}, line {line}: {what}", Shown(path));
        if self.deep > DEEP {
            return Err(format!("{}: too many files are in each other", Shown(path)));
        }
        let text = std::fs::read(bu_sys::os_str(path)).map_err(|e| format!("{}: {}", Shown(path), bu_sys::errno::reason(&e)))?;
        let mut lines = text.split(|b| *b == b'\n').enumerate();
        while let Some((at, line)) = lines.next() {
            let mut line = line.strip_suffix(b"\r").unwrap_or(line).to_vec();
            let is_note = matches!(line.trim_ascii_start().first(), None | Some(b'#' | b';'));
            while !is_note && line.ends_with(b"\\") {
                line.pop();
                let Some((_, next)) = lines.next() else { break };
                line.extend_from_slice(next.strip_suffix(b"\r").unwrap_or(next));
            }
            let line = line.trim_ascii();
            if !is_note && !line.is_empty() {
                self.line(line).map_err(|what| if what.contains(", line ") { what } else { named(at + 1, what) })?;
            }
        }
        Ok(())
    }
    fn line(&mut self, line: &[u8]) -> Result<(), String> {
        if line.contains(&0) {
            return Err("there is a byte that is no text".into());
        }
        if let Some(rest) = line.strip_prefix(b"[") {
            let name = rest.strip_suffix(b"]").ok_or_else(|| format!("{}: a module is a name in brackets", Shown(line)))?;
            return self.section(name);
        }
        if let Some(rest) = line.strip_prefix(b"&") {
            let end = rest.iter().position(|b| b.is_ascii_whitespace() || *b == b'=').unwrap_or(rest.len());
            let path = rest[end..].trim_ascii_start();
            let path = filled(path.strip_prefix(b"=").unwrap_or(path).trim_ascii(), &variable);
            return match &rest[..end] {
                b"include" => self.others(&path, true),
                b"merge" => self.others(&path, false),
                other => Err(format!("unknown directive \"&{}\"", Shown(other))),
            };
        }
        let at = line.iter().position(|b| *b == b'=').ok_or_else(|| format!("{}: there is no =", Shown(line)))?;
        self.put(line[..at].trim_ascii(), line[at + 1..].trim_ascii())
    }
    fn put(&mut self, name: &[u8], value: &[u8]) -> Result<(), String> {
        let Some((name, of_all, kind, _)) = known(name) else {
            return Err(format!("unknown parameter \"{}\"", Shown(name)));
        };
        let value = fit(*kind, value).map_err(|what| format!("{name}: {what}"))?;
        match self.now {
            Some(_) if *of_all => return Err(format!("{name}: this is a parameter of the daemon, and not of a module")),
            Some(at) => set(&mut self.conf.modules[at].values, name, value),
            None if self.fixed.contains(name) => {}
            None => set(if *of_all { &mut self.conf.all } else { &mut self.usual }, name, value),
        }
        Ok(())
    }
    fn section(&mut self, name: &[u8]) -> Result<(), String> {
        let name = filled(name, &variable);
        let name = name.split(u8::is_ascii_whitespace).filter(|part| !part.is_empty()).collect::<Vec<_>>().join(&b' ');
        if name.is_empty() || name.iter().any(|b| b"/]".contains(b)) {
            return Err(format!("\"{}\" is no name for a module", Shown(&name)));
        }
        if name == b"global" {
            self.now = None;
            return Ok(());
        }
        let old = self.conf.modules.iter().position(|module| module.name == name);
        self.now = Some(old.unwrap_or_else(|| {
            self.conf.modules.push(Module { name, values: self.usual.clone() });
            self.conf.modules.len() - 1
        }));
        Ok(())
    }
    /// Read a file, or those of a folder. One that is INCLUDED changes nothing for what comes behind it.
    fn others(&mut self, path: &[u8], included: bool) -> Result<(), String> {
        let failed = |e: std::io::Error| format!("{}: {}", Shown(path), bu_sys::errno::reason(&e));
        let mut files = vec![path.to_vec()];
        if std::fs::metadata(bu_sys::os_str(path)).map_err(failed)?.is_dir() {
            let end: &[u8] = if included { b".conf" } else { b".inc" };
            let names = std::fs::read_dir(bu_sys::os_str(path)).map_err(failed)?;
            let names = names.map(|entry| entry.map(|entry| entry.file_name().into_encoded_bytes())).collect::<Result<Vec<_>, _>>();
            files = names.map_err(failed)?.into_iter().filter(|name| name.ends_with(end)).map(|name| [path, b"/", &name].concat()).collect();
            files.sort();
        }
        self.deep += 1;
        for file in files {
            let kept = (self.usual.clone(), self.now, self.conf.all.clone());
            if included {
                self.now = None;
            }
            self.file(&file)?;
            if included {
                (self.usual, self.now, self.conf.all) = kept;
            }
        }
        self.deep -= 1;
        Ok(())
    }
}
impl Conf {
    /// Read the file PATH. GIVEN are the parameters of the command line, which the file does not change.
    pub fn read(path: &[u8], given: &[Vec<u8>]) -> Result<Self, String> {
        let mut reader = Reader { conf: Self::default(), usual: Values::default(), now: None, fixed: &[], deep: 0 };
        let mut fixed = Vec::new();
        for one in given {
            let at = one.iter().position(|b| *b == b'=').unwrap_or(one.len());
            reader.put(one[..at].trim_ascii(), one.get(at + 1..).unwrap_or_default().trim_ascii())?;
            fixed.extend(known(&one[..at]).map(|known| known.0));
        }
        reader.fixed = &fixed;
        reader.file(path)?;
        let mut conf = reader.conf;
        // What is no parameter of a module holds for what the daemon says itself.
        for (name, value) in reader.usual.0.iter() {
            set(&mut conf.all, name, value.clone());
        }
        Ok(conf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn read(text: &str) -> Result<Conf, String> {
        let mut reader = Reader { conf: Conf::default(), usual: Values::default(), now: None, fixed: &[], deep: 0 };
        for line in text.lines() {
            reader.line(line.trim().as_bytes())?;
        }
        Ok(reader.conf)
    }
    #[test]
    fn each_module_has_what_was_set_ahead_of_it() {
        let conf = read("readonly = no\n[ a  b ]\npath=/x = y\n[global]\nuid = 7\n[c]\n[a b]\nRead Only = 1").unwrap();
        let [first, second] = &conf.modules[..] else { panic!("{conf:?}") };
        assert_eq!((&first.name[..], &first.values.text("path")[..]), (&b"a b"[..], &b"/x = y"[..]));
        assert!(first.values.yes("read only") && !second.values.yes("read only"));
        assert_eq!((first.values.some("uid"), second.values.some("uid")), (None, Some(b"7".to_vec())));
    }
    #[test]
    fn what_is_wrong_is_named() {
        for (text, wanted) in [
            ("bogus = 1", "unknown parameter \"bogus\""), ("list = maybe", "list: maybe is no yes or no"),
            ("[m]\nport = 1", "port: this is a parameter of the daemon, and not of a module"), ("port = 0", "port: 0 is no port"),
            ("[a/b]", "\"a/b\" is no name for a module"), ("[m] x", "[m] x: a module is a name in brackets"), ("path", "path: there is no ="),
            ("max connections = many", "max connections: many is no number"), ("incoming chmod = zz", "incoming chmod: zz is no mode for files"),
        ] {
            assert_eq!(read(text).unwrap_err(), wanted, "{text}");
        }
    }
    #[test]
    fn variables() {
        let value = |name: &str| (name == "A_1").then(|| b"%x%".to_vec());
        for (text, wanted) in [("%A_1%", "%x%"), ("%%A_1%", "%A_1%"), ("%o %h [%a]", "%o %h [%a]"), ("%B%A_1%", "%B%x%"), ("5%", "5%")] {
            assert_eq!(filled(text.as_bytes(), &value), wanted.as_bytes(), "{text}");
        }
        assert_eq!(list(b" ,a b, c ,"), [&b"a b"[..], b"c"]);
        assert_eq!(list(b"a, b  c"), [b"a", b"b", b"c"]);
    }
}
