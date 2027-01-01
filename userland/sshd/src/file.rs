//! The lines of sshd_config(5) files, among them Include and Match, and which
//! of them count for a connection.
use crate::{
    journal::note,
    keywords::{self, governs, Fault, Found, Keyword, Values, Verdict, Words},
    patterns, steps,
};
use bu_ssh::{
    config::{keyword, port_number, shown, words},
    log::{self, Level},
};
use bu_sys::accounts;
use std::{
    cell::OnceCell,
    ffi::OsStr,
    fs, io,
    net::{IpAddr, SocketAddr},
    os::unix::ffi::OsStrExt,
    path::Path,
    rc::Rc,
    time::Duration,
};

/// How deep Include lines go before the files must include each other.
const DEPTH: usize = 16;

/// A connection, as far as Match lines ask about it.
#[derive(Default)]
pub struct Connection {
    pub user: Option<Vec<u8>>,
    /// The user has no account.
    pub invalid: bool,
    pub groups: Vec<Vec<u8>>,
    /// The name of the client, once something asks for it, or as -C gives it.
    pub name: OnceCell<Vec<u8>>,
    /// Whether the name of a client that is there can come from DNS. None without a client.
    pub asks: Option<bool>,
    pub address: Option<IpAddr>,
    pub local: Option<IpAddr>,
    pub port: Option<u16>,
}

impl Connection {
    /// The name of the client, or its address when it has none.
    pub fn host(&self) -> Option<&[u8]> {
        if let (None, Some(asks), Some(ip)) = (self.name.get(), self.asks, self.address) {
            let name = asks.then(|| name_of(ip)).flatten();
            let _ = self
                .name
                .set(name.unwrap_or_else(|| ip.to_string().into_bytes()));
        }
        self.name.get().map(Vec::as_slice)
    }
}
/// An address for the log and the session. A client that did not come over TCP has none.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn address(ip: IpAddr) -> String {
    match ip.is_unspecified() {
        true => "UNKNOWN".into(),
        false => ip.to_string(),
    }
}
/// The name that DNS or /etc/hosts has for an address, if the name leads back to it: whoever has
/// the address also has the say about its name.
fn name_of(ip: IpAddr) -> Option<Vec<u8>> {
    const PATIENCE: Duration = Duration::from_secs(5);
    let name = bu_dns::name_of(ip, PATIENCE)?;
    let text = shown(&name);
    if bu_inet::parse_ip(&name).is_some() {
        note!("Nasty PTR record \"{text}\" is set up for {ip}, ignoring");
        return None;
    }
    let mut back = bu_inet::endpoints(&name, 0).into_iter().flatten();
    let found = back.any(|there| there.ip().to_canonical() == ip.to_canonical());
    if !found {
        note!("sshd: {ip} has the name {text}, which does not lead back to it");
    }
    found.then(|| name.to_ascii_lowercase())
}

/// The names of these groups. Two groups can share an ID, and then DenyGroups
/// and Match Group hold for each of their names.
pub fn group_names(ids: &[u32]) -> Vec<Vec<u8>> {
    let groups = accounts::groups().into_iter();
    groups
        .filter(|group| ids.contains(&group.gid))
        .map(|group| group.name)
        .collect()
}
/// The groups of a user that -C names, and none for one without an account.
pub fn groups_of(user: &[u8]) -> Vec<Vec<u8>> {
    accounts::user(user).map_or_else(Vec::new, |user| group_names(&user.group_ids()))
}

#[derive(PartialEq)]
enum Test {
    All,
    InvalidUser,
    User(Vec<u8>),
    Group(Vec<u8>),
    Host(Vec<u8>),
    Address(Vec<u8>),
    LocalAddress(Vec<u8>),
    LocalPort(u16),
}
impl Test {
    fn holds(&self, to: Option<&Connection>) -> bool {
        if matches!(self, Self::All) {
            return true;
        }
        let Some(to) = to else { return false };
        let address = |list, address: Option<IpAddr>| {
            address.is_some_and(|address| patterns::address(list, address))
        };
        match self {
            Self::All => true,
            Self::InvalidUser => to.invalid,
            Self::User(list) => {
                let user = to.user.as_ref();
                user.is_some_and(|user| patterns::list(list, user))
            }
            Self::Group(list) => patterns::any(list, &to.groups),
            Self::Host(list) => to.host().is_some_and(|host| patterns::host(list, host)),
            Self::Address(list) => address(list, to.address),
            Self::LocalAddress(list) => address(list, to.local),
            Self::LocalPort(port) => to.port == Some(*port),
        }
    }
}
/// The conditions of a Match line.
struct Block(Vec<Test>);
impl Block {
    /// `Match all` is no condition: any keyword may follow it.
    fn everyone(&self) -> bool {
        matches!(self.0[..], [Test::All])
    }
}
type Blocks = Vec<Rc<Block>>;

/// The blocks around the line that is read.
#[derive(Default)]
struct Scope {
    blocks: Blocks,
    /// How many of them came with the Include line of this file. A Match line
    /// adds to those, and ends the one before it in its own file.
    outer: usize,
    depth: usize,
}

struct Line {
    keyword: &'static Keyword,
    values: Values,
    blocks: Blocks,
    /// Whether the server does what the line asks.
    able: bool,
    /// What to say when the line counts, but no server can start with it.
    stop: Option<Vec<u8>>,
    /// Where `said` has a warning about the line.
    warning: Option<usize>,
}

/// Where a line is, as the diagnostics name it.
struct Place<'a> {
    file: &'a [u8],
    line: usize,
}
impl Place<'_> {
    fn says(&self, text: &str) -> Vec<u8> {
        let line = format!(" line {}: {text}", self.line);
        [self.file, line.as_bytes()].concat()
    }
}

/// All lines that count, and what there is to say about the others.
#[derive(Default)]
pub struct Config {
    lines: Vec<Line>,
    pub said: Vec<Vec<u8>>,

    /// Whether a Match line asks for the local port.
    pub port_asked: bool,
}
/// The status of a server that does not start.
type Step = Result<(), u8>;

impl Config {
    fn stop(&mut self, line: Vec<u8>) -> Step {
        self.said.push(line);
        Err(255)
    }

    /// Read a line from the command line, which counts before the files.
    pub fn option(&mut self, text: &[u8]) -> Step {
        let place = Place {
            file: b"command-line",
            line: 0,
        };
        match self.line(&place, text, &mut Scope::default())? {
            true => Ok(()),
            false => Err(1),
        }
    }

    pub fn file(&mut self, name: &[u8], text: &[u8]) -> Step {
        self.text(name, text, Scope::default())
    }

    fn text(&mut self, name: &[u8], text: &[u8], mut scope: Scope) -> Step {
        let mut bad = 0;
        for (index, raw) in text.split(|b| *b == b'\n').enumerate() {
            let place = Place {
                file: name,
                line: index + 1,
            };
            if !self.line(&place, raw, &mut scope)? {
                bad += 1;
            }
        }
        if bad > 0 {
            let line = format!(": terminating, {bad} bad configuration options");
            return self.stop([name, line.as_bytes()].concat());
        }
        Ok(())
    }

    /// Read one line. The answer is whether it was a good one, and an error
    /// ends the reading.
    fn line(&mut self, place: &Place, text: &[u8], scope: &mut Scope) -> Result<bool, u8> {
        let text = text.trim_ascii();
        if text.is_empty() || text[0] == b'#' {
            return Ok(true);
        }
        let (keyword, rest) = keyword(text);
        let typed = shown(&keyword);
        let bad = |this: &mut Self, line| {
            this.said.push(line);
            Ok(false)
        };
        let Some(mut all) = words(rest) else {
            return bad(self, place.says("invalid quotes"));
        };
        if rest.is_empty() {
            let line = place.says(&format!("no argument after keyword \"{typed}\""));
            return bad(self, line);
        }
        // A comment alone is a missing value.
        let comment = all.is_empty();
        if comment {
            all.push(Vec::new());
        }
        let conditional = scope.blocks.iter().any(|block| !block.everyone());
        let found = keywords::find(&keyword);
        if let Found::Unknown = found {
            let line = format!(": line {}: Bad configuration option: {typed}", place.line);
            self.said.push([place.file, line.as_bytes()].concat());
        }
        let allowed = match found {
            Found::Keyword(keyword) => keyword.matched,
            Found::Include | Found::Match => true,
            Found::LeftOut(_) | Found::Unknown => false,
        };
        if conditional && !allowed {
            let line = format!("Directive '{typed}' is not allowed within a Match block");
            self.stop(place.says(&line))?;
        }
        let keyword = match found {
            Found::Keyword(keyword) => keyword,
            Found::Unknown => return Ok(false),
            Found::LeftOut("") => return Ok(true),
            Found::LeftOut(what) => {
                self.said
                    .push(place.says(&format!("{what} option {typed}")));
                return Ok(true);
            }
            Found::Include => return self.include(place, &typed, &all, scope),
            Found::Match => {
                if place.line == 0 {
                    let text = b"Match directive not supported as a command-line option";
                    self.stop(text.to_vec())?;
                }
                let block = self.block(place, &all)?;
                scope.blocks.truncate(scope.outer);
                scope.blocks.push(Rc::new(block));
                return Ok(true);
            }
        };
        let lists = [
            "acceptenv",
            "allowgroups",
            "allowusers",
            "authenticationmethods",
            "authorizedkeysfile",
            "channeltimeout",
            "denygroups",
            "denyusers",
            "logverbose",
            "persourcepenalties",
            "setenv",
        ];
        if comment && lists.contains(&keyword.name) {
            self.stop(place.says(&format!("no {typed} specified")))?;
        }
        if log::shows(Level::Debug3) {
            let name = shown(place.file);
            let line = format!("{name}:{} setting {typed} {}", place.line, shown(rest));
            log::at(Level::Debug3, &line);
        }
        let values = match keyword.read(&Words {
            typed: &typed,
            all: &all,
            raw: rest,
        }) {
            Ok(values) => values,
            Err(Fault {
                before,
                text,
                counted,
            }) => {
                self.said.extend(before.map(String::into_bytes));
                self.said.extend(text.map(|text| place.says(&text)));
                return if counted { Ok(false) } else { Err(255) };
            }
        };
        let words = Words {
            typed: &typed,
            all: &all,
            raw: rest,
        };
        self.keep(place, &words, keyword, values, &scope.blocks);
        Ok(true)
    }

    /// Keep a line, with what there is to say about it if it counts: a later
    /// one can take its place, and so can an earlier one.
    fn keep(
        &mut self,
        place: &Place,
        words: &Words,
        keyword: &'static Keyword,
        values: Values,
        blocks: &Blocks,
    ) {
        let typed = words.typed;
        let lacking = |why: &str| place.says(&format!("Unsupported option {typed}: {why}"));
        let verdict = keyword.verdict(&values);
        let able = matches!(verdict, Verdict::Done | Verdict::Empty(_));
        let (warning, stop) = match verdict {
            Verdict::Done => (None, None),
            Verdict::Lacking(why) => {
                self.said.push(lacking(why));
                (Some(self.said.len() - 1), None)
            }
            // The original goes on with its defaults, and so with what the line takes away.
            Verdict::Empty(_) if words.first().starts_with(b"-") => {
                let line = format!("{typed} leaves no algorithm");
                (None, Some(place.says(&line)))
            }
            Verdict::Empty(name) => {
                let line = format!("assemble_algorithms: {name}: invalid argument");
                // In a block for some clients, it keeps only those out.
                let all = blocks.iter().all(|block| block.everyone());
                (None, all.then(|| line.into_bytes()))
            }
            Verdict::Stop(why) => (None, Some(lacking(&why))),
        };

        self.lines.push(Line {
            keyword,
            values: keyword.done(values),
            blocks: blocks.clone(),
            able,
            stop,
            warning,
        });
    }

    fn include(
        &mut self,
        place: &Place,
        typed: &str,
        all: &[Vec<u8>],
        scope: &Scope,
    ) -> Result<bool, u8> {
        if scope.depth == DEPTH {
            self.stop(b"Too many recursive configuration includes".to_vec())?;
        }
        if all.iter().any(Vec::is_empty) {
            self.said
                .push(place.says(&format!("keyword {typed} empty argument")));
            return Ok(false);
        }
        for pattern in all {
            let pattern = Path::new("/etc/ssh").join(OsStr::from_bytes(pattern));
            for path in patterns::files(&pattern) {
                let name = path.as_os_str().as_bytes();
                match fs::read(&path) {
                    Ok(text) => {
                        let inner = Scope {
                            blocks: scope.blocks.clone(),
                            outer: scope.blocks.len(),
                            depth: scope.depth + 1,
                        };
                        self.text(name, &text, inner)?;
                    }
                    Err(e) if e.kind() == io::ErrorKind::IsADirectory => {}
                    Err(e) => {
                        let reason = bu_diag::file_error(&e);
                        self.stop([name, b": ", reason.as_bytes()].concat())?;
                    }
                }
            }
        }
        Ok(true)
    }

    fn block(&mut self, place: &Place, all: &[Vec<u8>]) -> Result<Block, u8> {
        let wrong = |this: &mut Self, text: String| {
            this.said.push(text.into_bytes());
            this.said.push(place.says("Bad Match condition"));
            Err(255)
        };
        let mut tests = Vec::new();
        let mut words = all.iter();
        while let Some(word) = words.next() {
            let (name, own) = match word.iter().position(|b| *b == b'=') {
                Some(at) => (&word[..at], Some(word[at + 1..].to_vec())),
                None => (&word[..], None),
            };
            let lower = name.to_ascii_lowercase();
            match (&lower[..], &own) {
                (b"all", None) if all.len() == 1 => return Ok(Block(vec![Test::All])),
                (b"all", None) => {
                    let text = "'all' cannot be combined with other Match attributes";
                    return wrong(self, text.into());
                }
                (b"invalid-user", None) => {
                    tests.push(Test::InvalidUser);
                    continue;
                }
                _ => {}
            }
            let known: [&[u8]; 8] = [
                b"user",
                b"group",
                b"host",
                b"address",
                b"localaddress",
                b"localport",
                b"version",
                b"rdomain",
            ];
            let value = own.or_else(|| words.next().cloned()).unwrap_or_default();
            if value.is_empty() {
                let text = format!("Missing Match criteria for {}", shown(name));
                return wrong(self, text);
            }
            if !known.contains(&&lower[..]) {
                let text = format!("Unsupported Match attribute {}", shown(name));
                return wrong(self, text);
            }
            tests.push(match &lower[..] {
                b"user" => Test::User(value),
                b"group" => Test::Group(value),
                b"host" => Test::Host(value),
                b"address" | b"localaddress" => {
                    if !patterns::networks_hold(&value) {
                        let text = format!(
                            "Invalid Match address argument '{}' at line {}",
                            shown(&value),
                            place.line
                        );
                        self.said.push(text.into_bytes());
                        return Err(255);
                    }
                    if lower == b"address" {
                        Test::Address(value)
                    } else {
                        Test::LocalAddress(value)
                    }
                }
                b"localport" => match port_number(&value) {
                    Some(port) => {
                        self.port_asked = true;
                        Test::LocalPort(port)
                    }
                    None => {
                        let text = format!("Invalid LocalPort '{}' on Match line", shown(&value));
                        return wrong(self, text);
                    }
                },
                name => {
                    let what = if name == b"version" {
                        "Match Version: this server decides without the client's version"
                    } else {
                        "Match RDomain: this server has no routing domains"
                    };
                    self.said
                        .push(place.says(&format!("Unsupported option {what}")));
                    return Err(255);
                }
            });
        }
        Ok(Block(tests))
    }

    /// Check what only the whole configuration shows.
    pub fn finish(&mut self) -> Step {
        let (mut stop, mut idle) = (None, Vec::new());
        for (at, line) in self.lines.iter().enumerate() {
            if line.stop.is_none() && line.warning.is_none() {
                continue;
            }
            if self.counts(at) {
                stop = stop.or_else(|| line.stop.clone());
            } else {
                idle.extend(line.warning);
            }
        }
        for at in idle.into_iter().rev() {
            self.said.remove(at);
        }
        if let Some(line) = stop {
            return self.stop(line);
        }
        for command in ["AuthorizedKeysCommand", "AuthorizedPrincipalsCommand"] {
            let name = command.to_ascii_lowercase();
            // As in the original, the user can be `none`, and a Match block can lack one: then the
            // command does not run, and the log of a login says so.
            let given = self.values(&name, None).is_some_and(|v| v[0] != b"none");
            if given && self.values(&format!("{name}user"), None).is_none() {
                let line = format!("{command} set without {command}User");
                return self.stop(line.into_bytes());
            }
        }

        let (found, wrong) = self.listens();
        if let Some(host) = wrong.filter(|_| found.is_empty() || self.family().is_some()) {
            let why = "Address family for hostname not supported";
            let line = format!("bad addr or host: {} ({why})", shown(host));
            return self.stop(line.into_bytes());
        }
        let (said, left) = steps::check(self);
        self.said.extend(said);
        if !left {
            let line =
                "AuthenticationMethods cannot be satisfied by enabled authentication methods";
            return self.stop(line.into());
        }
        // FreeBSD's own sshd asks PAM without the line too, and no rules let nobody in.
        if cfg!(target_os = "freebsd") && self.asks_for_pam() && !governs() {
            let line = "sshd: The configuration has no UsePAM line. That means yes on FreeBSD, but the system has no rules of pam.d(5).";
            self.said.push(line.into());
            let line = "sshd: Write UsePAM no to start it without them, and PasswordAuthentication yes if people log in with \
                        passwords.";
            return self.stop(line.into());
        }
        Ok(())
    }

    /// Whether there is a connection for which a line counts. The others have
    /// another line for the same setting that comes before it, or that is in a
    /// Match block for every connection which the line is in too.
    fn counts(&self, at: usize) -> bool {
        let line = &self.lines[at];
        let name = line.keyword.name;
        let adds = match name {
            "port" | "listenaddress" | "hostkey" => return true,
            "allowusers" | "denyusers" | "allowgroups" | "denygroups" | "acceptenv" => true,
            "hostcertificate" => return true,
            _ => false,
        };
        let same = |other: &Line| {
            other.keyword.name == name
                && match name {
                    "subsystem" => other.values[0] == line.values[0],
                    _ => true,
                }
        };
        // Whether the block of the other line holds whenever this one's does.
        let own: Vec<&Test> = line.blocks.iter().flat_map(|block| &block.0).collect();
        let within = |other: &Line| {
            let mut tests = other.blocks.iter().flat_map(|block| &block.0);
            tests.all(|test| *test == Test::All || own.contains(&test))
        };
        let outside = |line: &Line| line.blocks.is_empty() || !line.keyword.matched;
        let mut others = self.lines.iter().enumerate();
        !others.any(|(index, other)| {
            let first = index < at && !adds;
            same(other)
                && within(other)
                && match (outside(line), outside(other)) {
                    (true, false) => true,
                    (false, true) => false,
                    _ => first,
                }
        })
    }

    /// The values of all lines for a keyword that count for a connection, or
    /// for the server without one. Lines in a Match block that holds count
    /// instead of those outside, but for a keyword of the whole server: its
    /// lines after `Match all` are lines like any other.
    pub fn every(&self, name: &str, to: Option<&Connection>) -> Vec<&Values> {
        let named = |line: &&Line| line.keyword.name == name && line.able;
        let lines = || self.lines.iter().filter(named);
        let holds = |line: &&Line| {
            let mut blocks = line.blocks.iter();
            !line.keyword.matched
                || !line.blocks.is_empty()
                    && blocks.all(|block| block.0.iter().all(|test| test.holds(to)))
        };
        let matched: Vec<_> = lines().filter(holds).map(|line| &line.values).collect();
        if !matched.is_empty() {
            return matched;
        }
        let outside = lines().filter(|line| line.blocks.is_empty());
        outside.map(|line| &line.values).collect()
    }
    /// Of several lines the first counts, and of MaxStartups the last.
    pub fn values(&self, name: &str, to: Option<&Connection>) -> Option<&Values> {
        let every = self.every(name, to);
        match name {
            "maxstartups" => every.last().copied(),
            _ => every.first().copied(),
        }
    }
    /// Whether the modules of pam.d(5) decide.
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "breenix"))]
    pub fn uses_pam(&self) -> bool {
        self.asks_for_pam() && governs()
    }
    /// Whether UsePAM is yes. On a system without rules the line is one of those with a warning,
    /// which do not count elsewhere, but keyboard-interactive is there only with it (`steps.rs`).
    pub fn asks_for_pam(&self) -> bool {
        let mut lines = self
            .lines
            .iter()
            .filter(|line| line.keyword.name == "usepam");
        lines
            .next()
            .map_or(cfg!(target_os = "freebsd"), |line| line.values[0] == b"yes")
    }
    /// The family of AddressFamily, as whether it is IPv6. None for both.
    pub fn family(&self) -> Option<bool> {
        let word = self.values("addressfamily", None)?;
        (word[0] != b"any").then(|| word[0] == b"inet6")
    }
    pub fn has_family(&self, address: &SocketAddr) -> bool {
        self.family().is_none_or(|six| six == address.is_ipv6())
    }
    /// The addresses to listen on, each with its port, or with 0 without one, and the host of a
    /// line that has none of the family.
    fn listens(&self) -> (Vec<SocketAddr>, Option<&[u8]>) {
        let (mut found, mut wrong) = (Vec::new(), None);
        for line in self.every("listenaddress", None) {
            let read = |text: &Vec<u8>| std::str::from_utf8(text).ok()?.parse::<SocketAddr>().ok();
            let before = found.len();
            found.extend(
                line[1..]
                    .iter()
                    .filter_map(read)
                    .filter(|a| self.has_family(a)),
            );
            if found.len() == before {
                wrong = wrong.or(Some(&line[0][..]));
            }
        }
        (found, wrong)
    }
    pub fn addresses(&self) -> Vec<SocketAddr> {
        self.listens().0
    }
    /// The bytes and the seconds of RekeyLimit, where 0 is no limit. A line without a time leaves
    /// that to the next one.
    pub fn renewal(&self, to: Option<&Connection>) -> (u64, u32) {
        let lines = self.every("rekeylimit", to);
        let text = |at: usize| {
            lines
                .iter()
                .filter_map(move |v| std::str::from_utf8(&v[at]).ok())
        };
        (
            text(0).next().and_then(|n| n.parse().ok()).unwrap_or(0),
            text(1).find_map(|n| n.parse().ok()).unwrap_or(0),
        )
    }
}

/// What the server asks of the configuration while it runs.
#[cfg_attr(target_os = "macos", allow(dead_code))]
impl Config {
    /// The value of a keyword that has one word.
    pub fn word(&self, name: &str, to: Option<&Connection>) -> &[u8] {
        match self.values(name, to) {
            Some(values) => &values[0],
            None => keywords::named(name).usual.as_bytes(),
        }
    }
    pub fn says_yes(&self, name: &str, to: Option<&Connection>) -> bool {
        self.word(name, to) == b"yes"
    }
    /// A number, where `none` is 0.
    pub fn number(&self, name: &str, to: Option<&Connection>) -> u32 {
        let text = std::str::from_utf8(self.word(name, to)).unwrap_or_default();
        text.parse().unwrap_or(0)
    }
    /// A word that is not `none`.
    pub fn given(&self, name: &str, to: Option<&Connection>) -> Option<&[u8]> {
        Some(self.word(name, to)).filter(|word| *word != b"none")
    }
}
