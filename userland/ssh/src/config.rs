//! ssh_config(5): the lines of the command line and of the files, and what they come to for one
//! host.
use crate::{
    canonical,
    keywords::{self, own_words, row_of, value, Form, Found, Row, TABLE},
    log,
    place::{target, Forward, Target, Way},
    tokens::{at_home, Tokens},
};
use bu_krb5::Name;
use bu_ssh::{
    config::{keyword, shown, words},
    own::Who,
    patterns,
};
use std::{
    borrow::Cow,
    collections::BTreeMap,
    env, fs,
    io::{self, Read},
    net::SocketAddr,
    os::unix::{ffi::OsStringExt, fs::MetadataExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// What the lines can ask about, beside the values that are set.
#[derive(Clone)]
pub struct Facts {
    /// The host as the command line has it.
    pub host: Vec<u8>,
    pub who: Who,
    /// The command for the other side, from the command line.
    pub command: Vec<u8>,
}

/// The values of all keywords that are set.
#[derive(Clone, Default)]
pub struct Settings {
    found: BTreeMap<&'static str, Vec<Vec<u8>>>,
    pub forwards: Vec<Forward>,
    /// The name of the host, once it is settled.
    pub server: Option<Name>,
    /// The addresses of the host, when CanonicalizeHostname has found them already.
    pub addresses: Option<Vec<SocketAddr>>,
}
impl Settings {
    /// All that is set for a keyword.
    pub fn all(&self, name: &str) -> &[Vec<u8>] {
        debug_assert!(TABLE.iter().any(|row| row.name == name), "{name}");
        self.found.get(name).map_or(&[], |all| all)
    }
    pub fn has(&self, name: &str) -> bool {
        self.found.contains_key(name)
    }
    /// The only value of a keyword, or its usual one. A keyword without one has no text.
    pub fn word(&self, name: &str) -> &[u8] {
        match self.found.get(name).and_then(|all| all.first()) {
            Some(own) => own,
            None => row_of(name).usual.as_bytes(),
        }
    }
    /// The same for a keyword that "none" unsets.
    pub fn some(&self, name: &str) -> Option<&[u8]> {
        Some(self.word(name)).filter(|word| !word.is_empty() && *word != b"none")
    }
    pub fn text(&self, name: &str) -> Cow<'_, str> {
        String::from_utf8_lossy(self.word(name))
    }
    pub fn yes(&self, name: &str) -> bool {
        matches!(self.word(name), b"yes" | b"true")
    }
    pub fn number(&self, name: &str) -> u32 {
        self.text(name).parse().unwrap_or(0)
    }
    /// The names of a list of algorithms.
    pub fn list(&self, name: &str) -> Vec<&'static str> {
        let Form::List(family, _) = row_of(name).form else {
            return Vec::new();
        };
        let usual;
        let list = match self.found.get(name).and_then(|all| all.first()) {
            Some(own) => own,
            None => {
                usual = keywords::usual_list(family);
                &usual
            }
        };
        let own = |name: &[u8]| {
            family
                .ours
                .iter()
                .copied()
                .find(|own| own.as_bytes() == name)
        };
        bu_ssh::wire::names(list).filter_map(own).collect()
    }
    pub fn put(&mut self, name: &'static str, values: Vec<Vec<u8>>) {
        self.found.insert(name, values);
    }
    pub fn set(&mut self, name: &'static str, value: impl Into<Vec<u8>>) {
        self.put(name, vec![value.into()]);
    }
    /// Set what nobody has set yet.
    pub fn fill(&mut self, name: &'static str, value: impl Into<Vec<u8>>) {
        if !self.has(name) {
            self.set(name, value);
        }
    }
    pub fn unset(&mut self, name: &str) {
        self.found.remove(name);
    }
    /// The name of the host to connect to, as far as it is known.
    pub fn host(&self, facts: &Facts) -> Vec<u8> {
        let Some(own) = self.found.get("hostname").and_then(|all| all.first()) else {
            return facts.host.clone();
        };
        let mut tokens = Tokens::default();
        tokens.set(b'h', &facts.host[..]);
        tokens.expand(own, false).unwrap_or_else(|_| own.clone())
    }
    /// The same name with where it is from.
    pub fn server(&self, facts: &Facts) -> Name {
        self.server
            .clone()
            .unwrap_or_else(|| Name::given(self.host(facts)))
    }
    pub fn user(&self, facts: &Facts) -> Vec<u8> {
        let own = self.found.get("user").and_then(|all| all.first());
        own.unwrap_or(&facts.who.user).clone()
    }
}

/// How often a file can include others.
const DEEP: u32 = 16;

pub struct Reader<'a> {
    pub facts: &'a Facts,
    pub settings: Settings,
    /// This is the second look at the files, and one is asked for.
    last: bool,
    again: bool,
}
/// Where a line is from.
struct At<'a> {
    name: &'a str,
    line: usize,
    whose: Whose,
}
/// Where the files that a line includes are.
#[derive(Clone, Copy, PartialEq)]
enum Whose {
    User,
    System,
}
impl<'a> Reader<'a> {
    pub fn new(facts: &'a Facts) -> Self {
        Self {
            facts,
            settings: Settings::default(),
            last: false,
            again: false,
        }
    }
    /// A line of -o. The answer is whether it is right.
    pub fn option(&mut self, text: &[u8]) -> bool {
        let at = At {
            name: "command-line",
            line: 0,
            whose: Whose::User,
        };
        matches!(self.line(&at, text, &mut true, true, 0), Ok(true))
    }
    /// Read the files: the one of -F, or that of the user and that of the system.
    pub fn files(&mut self, own: Option<&Path>) -> Result<(), String> {
        self.pass(own)?;
        let whole = !matches!(self.settings.word("canonicalizehostname"), b"no" | b"false");
        if whole || self.again {
            // Host and Match look at the name that the first look led to.
            self.last = true;
            let mut host = self.settings.server(self.facts);
            if whole {
                let found = canonical::find(&self.settings, &host.text().to_ascii_lowercase());
                (host, self.settings.addresses) = found.map_err(|why| {
                    log::fatal(&why);
                    String::new()
                })?;
                log::debug("hostname canonicalisation enabled, will re-parse configuration");
            }
            // From here on it has no letters after a %.
            let mut kept = Vec::with_capacity(host.text().len());
            for byte in host.text() {
                kept.extend([*byte; 2].iter().take(1 + usize::from(*byte == b'%')));
            }
            self.settings.set("hostname", kept);
            self.settings.server = Some(host);
            log::debug("re-parsing configuration");
            self.pass(own)?;
        }
        Ok(())
    }
    fn pass(&mut self, own: Option<&Path>) -> Result<(), String> {
        let system = Path::new("/etc/ssh/ssh_config");
        match own {
            Some(path) if path.as_os_str() == "none" => Ok(()),
            Some(path) => match self.file(path, Whose::User, false, true, 0) {
                Err(Trouble::Io(error)) => {
                    let why = bu_diag::file_error(&error);
                    Err(format!(
                        "Can't open user config file {}: {why}",
                        path.display()
                    ))
                }
                done => done.map_err(|_| String::new()),
            },
            None => {
                let user = Path::new(bu_sys::os_str(&self.facts.who.home)).join(".ssh/config");
                for (path, whose, checked) in
                    [(&*user, Whose::User, true), (system, Whose::System, false)]
                {
                    match self.file(path, whose, checked, true, 0) {
                        Err(Trouble::Over) => return Err(String::new()),
                        Err(Trouble::Io(error)) if !absent(&error) => {
                            let why = bu_diag::file_error(&error);
                            return Err(format!("Can't read {}: {why}", path.display()));
                        }
                        _ => {}
                    }
                }
                Ok(())
            }
        }
    }

    /// Read a file. `active` is whether its lines count, which a block that includes it decides.
    fn file(
        &mut self,
        path: &Path,
        whose: Whose,
        checked: bool,
        active: bool,
        deep: u32,
    ) -> Result<(), Trouble> {
        let name = path.to_string_lossy();
        if deep > DEEP {
            log("Too many recursive configuration includes");
            return Err(Trouble::Over);
        }
        let mut file = fs::File::open(path)?;
        if checked {
            let status = file.metadata()?;
            let own = [0, bu_sys::user_ids().0].contains(&status.uid());
            if !own || !bu_sys::tight_open(&file, &status) {
                log(&format!("Bad owner or permissions on {name}"));
                return Err(Trouble::Over);
            }
        }
        let mut text = Vec::new();
        file.read_to_end(&mut text)?;
        log::debug(&format!("Reading configuration data {name}"));
        let mut on = active;
        let mut wrong = 0;
        for (at, line) in text.split(|b| *b == b'\n').enumerate() {
            let at = At {
                name: &name,
                line: at + 1,
                whose,
            };
            if !self.line(&at, line, &mut on, active, deep)? {
                wrong += 1;
            }
        }
        if wrong > 0 {
            log(&format!(
                "{name}: terminating, {wrong} bad configuration options"
            ));
            return Err(Trouble::Over);
        }
        Ok(())
    }

    /// Take a line. `on` is whether the block that it is in counts, and `limit` the same for the
    /// file. The answer is whether the line is right.
    fn line(
        &mut self,
        at: &At,
        text: &[u8],
        on: &mut bool,
        limit: bool,
        deep: u32,
    ) -> Result<bool, Trouble> {
        let text = text.trim_ascii();
        if text.is_empty() || text.starts_with(b"#") {
            return Ok(true);
        }
        let (name, rest) = keyword(text);
        let name = shown(&name).to_ascii_lowercase();
        match self.act(at, &name, rest, on, limit, deep) {
            Ok(()) => return Ok(true),
            Err(Trouble::Over) => return Err(Trouble::Over),
            Err(Trouble::Io(error)) => {
                log(&format!("{} line {}: {error}", at.name, at.line));
            }
            Err(Trouble::Wrong) => {}
            Err(Trouble::Said(why)) => {
                let mut lines: Vec<_> = why.split('\n').collect();
                let last = lines.pop().unwrap_or_default();
                lines.into_iter().for_each(log);
                log(&format!("{} line {}: {last}", at.name, at.line));
            }
        }
        Ok(false)
    }
    fn act(
        &mut self,
        at: &At,
        name: &str,
        rest: &[u8],
        on: &mut bool,
        limit: bool,
        deep: u32,
    ) -> Result<(), Trouble> {
        let ignored = |settings: &Settings| {
            let list = settings.word("ignoreunknown");
            !list.is_empty() && patterns::list(&list.to_ascii_lowercase(), name.as_bytes())
        };
        let block = matches!(name, "host" | "match" | "include");
        let found = match block {
            true => None,
            false => Some(keywords::find(name)),
        };
        let row = match found {
            Some(Found::Known(row)) => Some(row),
            _ => None,
        };
        let raw = row.is_some_and(|row| matches!(row.form, Form::Rest));
        let list = match (&found, raw) {
            (Some(Found::Known(_)) | None, _) => words(rest).ok_or("invalid quotes")?,
            _ => vec![rest.to_vec()],
        };
        if rest.is_empty() || (!raw && list.is_empty()) {
            return Err(format!("no argument after keyword \"{name}\"").into());
        }
        if block && at.line == 0 {
            // The original calls a Match by the name of Host too.
            let name = ["Host", "Include"][usize::from(name == "include")];
            log(&format!(
                "{name} directive not supported as a command-line option"
            ));
            return Err(Trouble::Wrong);
        }
        match found {
            Some(Found::Known(row)) => return self.take(row, name, rest, list, *on),
            Some(Found::Past) => return Ok(()),
            Some(Found::Gone) => {
                log(&format!(
                    "{} line {}: Unsupported option \"{name}\"",
                    at.name, at.line
                ));
                return Ok(());
            }
            Some(Found::Unknown) if ignored(&self.settings) => return Ok(()),
            // Many files on a Mac have this keyword of macOS, which only its own ssh can follow.
            Some(Found::Unknown) if cfg!(target_os = "macos") && name == "usekeychain" => {
                return Ok(())
            }
            Some(Found::Unknown) => {
                log(&format!(
                    "{}: line {}: Bad configuration option: {name}",
                    at.name, at.line
                ));
                return Err(Trouble::Wrong);
            }
            None => {}
        }
        match name {
            "host" => {
                let mut fits = false;
                for pattern in &list {
                    let (pattern, out) = match pattern.strip_prefix(b"!") {
                        Some(pattern) => (pattern, true),
                        None => (&pattern[..], false),
                    };
                    if patterns::matches(pattern, &self.subject()) {
                        fits = !out;
                        if out {
                            break;
                        }
                        if limit {
                            log::debug(&format!(
                                "{} line {}: Applying options for {}",
                                at.name,
                                at.line,
                                shown(pattern)
                            ));
                        }
                    }
                }
                *on = limit && fits;
            }
            "match" => *on = self.matches(at, &list, limit)? && limit,
            _ => {
                for word in &list {
                    self.include(at, word, *on, deep)?;
                }
            }
        }
        Ok(())
    }
    /// The name that Host looks at.
    fn subject(&self) -> Vec<u8> {
        match self.last {
            true => self.settings.host(self.facts),
            false => self.facts.host.clone(),
        }
    }
    fn include(&mut self, at: &At, word: &[u8], on: bool, deep: u32) -> Result<(), Trouble> {
        let word = match self.tokens().expand(word, true) {
            Ok(word) => word,
            Err(why) => {
                let shown = shown(word);
                log(&format!(
                    "{} line {}: Unable to expand user config file '{shown}': {why}",
                    at.name, at.line
                ));
                return Ok(());
            }
        };
        let (word, folder) = match at.whose {
            Whose::System if word.starts_with(b"~") => {
                // The settings of all users do not depend on who asks.
                return Err(format!("bad include path {}.", shown(&word)).into());
            }
            Whose::System => (word, PathBuf::from("/etc/ssh")),
            Whose::User => {
                let home = env::var_os("HOME").map(OsStringExt::into_vec);
                let home = home.unwrap_or_else(|| self.facts.who.home.clone());
                let word = at_home(&word, &home)?;
                (word, PathBuf::from(bu_sys::os_string(home)).join(".ssh"))
            }
        };
        // A path that starts with / stands for itself.
        let path = folder.join(bu_sys::os_str(&word));
        for path in patterns::files(&path) {
            // Whoever can write to it can have commands run by ProxyCommand.
            match self.file(&path, at.whose, true, on, deep + 1) {
                Err(Trouble::Io(error))
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::IsADirectory
                    ) => {}
                Err(Trouble::Io(error)) => {
                    let why = bu_diag::file_error(&error);
                    return Err(
                        format!("Can't open user config file {}: {why}", path.display()).into(),
                    );
                }
                done => done?,
            }
        }
        Ok(())
    }

    /// Whether what Match asks for is so.
    fn matches(&mut self, at: &At, list: &[Vec<u8>], limit: bool) -> Result<bool, Trouble> {
        let bad = |why: Option<String>| -> Trouble {
            if let Some(why) = why {
                log(&format!("{} line {}: {why}", at.name, at.line));
            }
            Trouble::Said("Bad Match condition".into())
        };
        let mut fits = limit;
        let mut at_word = 0;
        let mut conditions = 0;
        while let Some(word) = list.get(at_word) {
            at_word += 1;
            conditions += 1;
            let (word, out) = match word.strip_prefix(b"!") {
                Some(word) => (word, true),
                None => (&word[..], false),
            };
            let (name, joined) = match word.iter().position(|b| *b == b'=') {
                Some(end) => (&word[..end], Some(word[end + 1..].to_vec())),
                None => (word, None),
            };
            let name = shown(name).to_ascii_lowercase();
            let is = match &*name {
                "all" => {
                    // It stands alone, or after one other.
                    if at_word != list.len() || conditions > 2 {
                        return Err(bad(Some(
                            "'all' cannot be combined with other Match attributes".into(),
                        )));
                    }
                    true
                }
                "canonical" => self.last,
                "final" => {
                    self.again = true;
                    self.last
                }
                _ => {
                    let value = match joined {
                        Some(value) => value,
                        None => {
                            let value = list.get(at_word).cloned();
                            at_word += 1;
                            let wants = format!("missing argument for Match '{name}'");
                            value
                                .filter(|v| !v.is_empty() || matches!(&*name, "tagged" | "command"))
                                .ok_or_else(|| bad(Some(wants)))?
                        }
                    };
                    match self.one(&name, &value, fits) {
                        Some(is) => is,
                        None => {
                            return Err(bad(Some(format!("Unsupported Match attribute {name}"))));
                        }
                    }
                }
            };
            fits &= is != out;
        }
        Ok(fits)
    }
    /// Whether one condition is so, or None for one that is not known. A command only runs when
    /// all before it are.
    fn one(&self, name: &str, value: &[u8], fits: bool) -> Option<bool> {
        let (settings, facts) = (&self.settings, self.facts);
        Some(match name {
            "host" => patterns::host(value, &settings.host(facts)),
            "originalhost" => patterns::host(value, &facts.host),
            "user" => patterns::list(value, &settings.user(facts)),
            "localuser" => patterns::list(value, &facts.who.user),
            "localnetwork" if !patterns::are_networks(value) => return None,
            "localnetwork" => {
                let all = bu_sys::network_interfaces().unwrap_or_default();
                all.iter().any(|one| patterns::networks(value, one.address))
            }
            "tagged" => same(value, settings.word("tag")),
            "command" => same(value, &facts.command),
            "sessiontype" => {
                let kind = match settings.word("sessiontype") {
                    b"default" if facts.command.is_empty() => b"shell",
                    b"default" => &b"exec"[..],
                    kind => kind,
                };
                patterns::list(value, kind)
            }
            "version" => patterns::list(value, crate::VERSION.as_bytes()),
            "exec" if !fits => false,
            "exec" => match self.tokens().expand(value, false) {
                Ok(command) => {
                    let mut shell = shell(&command);
                    shell.stdin(Stdio::null()).stdout(Stdio::null());
                    shell.status().is_ok_and(|status| status.success())
                }
                Err(why) => {
                    log(&format!("Match exec: {why}"));
                    false
                }
            },
            _ => return None,
        })
    }
    /// The letters of values as the settings are now.
    fn tokens(&self) -> Tokens {
        tokens(&self.settings, self.facts)
    }

    /// Take the values of a keyword, if they are right and it has none yet.
    fn take(
        &mut self,
        row: &'static Row,
        name: &str,
        rest: &[u8],
        list: Vec<Vec<u8>>,
        on: bool,
    ) -> Result<(), Trouble> {
        let extra = || Trouble::from(format!("keyword {name} extra arguments at end of line"));
        let none = |word: &Vec<u8>| word.eq_ignore_ascii_case(b"none");
        let single = |most: usize| match list.len() > most {
            true => Err(extra()),
            false => Ok(()),
        };
        let values = match row.form {
            Form::Rest => vec![rest.to_vec()],
            Form::Files | Form::Words if list.len() > 1 && list.iter().any(none) => {
                return Err(format!("keyword {name} \"none\" argument must appear alone.").into());
            }
            Form::Files => {
                single(32)?;
                list.clone()
            }
            Form::Words => {
                keywords::check_words(row.name, &list)?;
                match (row.name, &list[..]) {
                    // `none` for ChannelTimeout and the like is the usual value.
                    (_, [one]) if none(one) => vec![b"none".to_vec()],
                    ("canonicaldomains", _) => {
                        let bare = |word: &Vec<u8>| {
                            word.strip_suffix(b".").unwrap_or(word).to_ascii_lowercase()
                        };
                        list.iter().map(bare).collect()
                    }
                    ("canonicalizePermittedcnames", _) => {
                        let whole = |word: &Vec<u8>| match &word[..] {
                            b"*" => b"*:*".to_vec(),
                            _ => word.clone(),
                        };
                        list.iter().map(whole).collect()
                    }
                    _ => list.clone(),
                }
            }
            Form::Send => {
                if list.iter().any(|word| word.contains(&b'=')) {
                    return Err("Invalid environment name.".into());
                }
                if on {
                    self.send(&list);
                }
                return Ok(());
            }
            Form::Set => {
                let pairs = list
                    .iter()
                    .all(|word| word.contains(&b'=') && !word.starts_with(b"="));
                if !pairs {
                    return Err("Invalid SetEnv.".into());
                }
                let mut kept: Vec<Vec<u8>> = Vec::new();
                for word in &list {
                    let end = word.iter().position(|b| *b == b'=').unwrap_or(0);
                    if !kept.iter().any(|own| own.starts_with(&word[..=end])) {
                        kept.push(word.clone());
                    }
                }
                kept
            }
            Form::Many => {
                single(1)?;
                if on {
                    self.add(row.name, &list[0]);
                }
                return Ok(());
            }
            Form::Forward => return self.forward(row.name, &list, extra, on),
            Form::Own if row.name == "proxyjump" => {
                let jumps = jumps(rest)?;
                if self.settings.has("proxycommand") {
                    return Ok(());
                }
                vec![jumps.unwrap_or_else(|| b"none".to_vec())]
            }
            Form::Own if matches!(row.name, "ipqos" | "rekeylimit" | "addkeystoagent") => {
                let one = own_words(row.name, &list)?;
                single(2)?;
                vec![one]
            }
            _ => {
                let one = value(row, &list[0])?;
                single(1)?;
                vec![one]
            }
        };
        if row.name == "proxycommand" && self.settings.some("proxyjump").is_some() {
            return Ok(());
        }
        if on && !self.settings.has(row.name) {
            self.settings.put(row.name, values);
        }
        Ok(())
    }
    /// Add a file that is not there yet.
    pub fn add(&mut self, name: &'static str, value: &[u8]) {
        let all = self.settings.found.entry(name).or_default();
        if !all.iter().any(|own| own == value) {
            all.push(value.to_vec());
        }
    }
    /// The patterns of SendEnv, of which one with a - takes others out again.
    fn send(&mut self, list: &[Vec<u8>]) {
        for word in list {
            let all = self.settings.found.entry("sendenv").or_default();
            match word.strip_prefix(b"-") {
                Some(pattern) => all.retain(|own| !patterns::matches(pattern, own)),
                None => all.push(word.clone()),
            }
        }
        if self.settings.all("sendenv").is_empty() {
            self.settings.unset("sendenv");
        }
    }
    fn forward(
        &mut self,
        name: &str,
        list: &[Vec<u8>],
        extra: impl Fn() -> Trouble,
        on: bool,
    ) -> Result<(), Trouble> {
        let way = match name {
            "localforward" => Way::Local,
            "remoteforward" => Way::Remote,
            _ => Way::Dynamic,
        };
        let (text, most) = match (way, list) {
            (Way::Remote, [from, to, ..])
                if Forward::read(way, from).is_none_or(|own| own.to.is_some())
                    || target(to).is_none() && !to.contains(&b'/') =>
            {
                return Err("Bad forwarding specification.".into());
            }
            (Way::Local, [_]) => return Err("Missing target argument.".into()),
            (Way::Dynamic, _) | (_, [_]) => (list[0].clone(), 1),
            (_, [from, to, ..]) => ([from, &b":"[..], to].concat(), 2),
            _ => return Err(extra()),
        };
        let forward = Forward::read(way, &text).ok_or("Bad forwarding specification.")?;
        if list.len() > most {
            return Err(extra());
        }
        if on {
            self.settings.add_forward(forward);
        }
        Ok(())
    }
}
impl Settings {
    pub fn add_forward(&mut self, forward: Forward) {
        if !self.forwards.contains(&forward) {
            self.forwards.push(forward);
        }
    }
}
/// A name by patterns, where nothing fits nothing alone.
fn same(value: &[u8], own: &[u8]) -> bool {
    match value.is_empty() || own.is_empty() {
        true => value.is_empty() && own.is_empty(),
        false => patterns::list(value, own),
    }
}
/// The hosts of ProxyJump in their short form, or None for "none".
pub fn jumps(text: &[u8]) -> Result<Option<Vec<u8>>, Trouble> {
    if text.eq_ignore_ascii_case(b"none") {
        return Ok(None);
    }
    let bad = || Trouble::from(format!("Invalid ProxyJump \"{}\"", shown(text)));
    let mut all = Vec::new();
    for one in text.split(|b| *b == b',') {
        let target = Target::read(one, true).ok_or_else(bad)?;
        let odd = match &target.user {
            Some(user) if !user_is_plain(user) => Some(("username", user)),
            _ if !host_is_plain(&target.host) => Some(("hostname", &target.host)),
            _ => None,
        };
        if let Some((what, odd)) = odd {
            log(&format!("ProxyJump: invalid {what} \"{}\"", shown(odd)));
            return Err(bad());
        }
        all.push(target);
    }
    // One that is alone can be a URL, and is shown without that.
    let shown = match &all[..] {
        [one] if text.starts_with(b"ssh://") => one.shown(),
        _ => text.to_vec(),
    };
    Ok(Some(shown))
}
impl Target {
    pub fn shown(&self) -> Vec<u8> {
        let mut out = Vec::new();
        if let Some(user) = &self.user {
            out.extend([user, &b"@"[..]].concat());
        }
        match self.host.contains(&b':') {
            true => out.extend([b"[", &self.host[..], b"]"].concat()),
            false => out.extend(&self.host),
        }
        if let Some(port) = self.port {
            out.extend(format!(":{port}").into_bytes());
        }
        out
    }
}
/// Whether a name of a host can go into a command of a shell without a meaning of its own there.
pub fn host_is_plain(host: &[u8]) -> bool {
    let odd = |b: &u8| b.is_ascii_control() || b" \"$&'(),;<>\\`{|}".contains(b);
    !host.starts_with(b"-") && !host.iter().any(odd)
}
pub fn user_is_plain(user: &[u8]) -> bool {
    // A shell without quotes around %r would make several words of a $IFS in it.
    let odd = |b: &u8| b.is_ascii_control() || b"\"$&'();<>`{|}".contains(b);
    !user.starts_with(b"-")
        && !user.ends_with(b"\\")
        && !user.windows(2).any(|two| two == b" -")
        && !user.iter().any(odd)
}

/// The letters that values can have, but those that only the host key gives.
pub fn tokens(settings: &Settings, facts: &Facts) -> Tokens {
    let host = settings.host(facts);
    let port = settings.word("port").to_vec();
    let user = settings.user(facts);
    // The last host in between, without a user and a port.
    let jumps = settings.some("proxyjump").unwrap_or_default();
    let last = jumps.rsplit(|b| *b == b',').next();
    let last = last.and_then(|last| Target::read(last, true));
    let jump = last.map_or(Vec::new(), |last| last.host);
    let short = facts.who.machine.split(|b| *b == b'.').next();
    let mut tokens = Tokens::default();
    let sum = [&facts.who.machine[..], &host, &port, &user, &jump].concat();
    let sum = bu_cipher::hash(160, &sum);
    let sum: String = sum.iter().map(|byte| format!("{byte:02x}")).collect();
    let alias = settings
        .some("hostkeyalias")
        .unwrap_or(&facts.host)
        .to_vec();
    tokens.set(b'C', sum);
    tokens.set(b'L', short.unwrap_or_default());
    tokens.set(b'd', &facts.who.home[..]);
    tokens.set(b'h', host);
    tokens.set(b'i', bu_sys::user_ids().0.to_string());
    tokens.set(b'j', jump);
    tokens.set(b'k', alias);
    tokens.set(b'l', &facts.who.machine[..]);
    tokens.set(b'n', &facts.host[..]);
    tokens.set(b'p', port);
    tokens.set(b'r', user);
    tokens.set(b'u', &facts.who.user[..]);
    tokens
}
/// The user's shell with a command for it.
pub fn shell(command: &[u8]) -> Command {
    let shell = env::var_os("SHELL").filter(|shell| !shell.is_empty());
    let shell = shell.unwrap_or_else(|| "/bin/sh".into());
    let mut made = Command::new(shell);
    made.arg("-c").arg(bu_sys::os_str(command));
    made
}
/// Whether a file that cannot be read stands for one that is not there. A read that fails is no
/// such thing: what the file says would be left out without a word.
pub fn absent(error: &io::Error) -> bool {
    use io::ErrorKind::{IsADirectory, NotADirectory, NotFound, PermissionDenied};
    matches!(
        error.kind(),
        NotFound | PermissionDenied | NotADirectory | IsADirectory
    )
}
fn log(line: &str) {
    log::say(line);
}

/// Why a line or a file does not count.
#[derive(Debug)]
pub enum Trouble {
    Io(io::Error),
    Said(String),
    /// The user knows already.
    Wrong,
    /// The same, and nothing is read any more.
    Over,
}
impl From<io::Error> for Trouble {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
impl From<String> for Trouble {
    fn from(why: String) -> Self {
        Self::Said(why)
    }
}
impl From<&str> for Trouble {
    fn from(why: &str) -> Self {
        Self::Said(why.into())
    }
}
