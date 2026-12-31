//! Keys from others and for others: --receive-keys, --search-keys, --send-keys, --refresh-keys,
//! --fetch-keys, --locate-keys, and what a signature or a message needs on the way.
use crate::{
    home,
    import::{bears, Count, Taking},
    net::{is_nothing, no_data, Cert, Mail, Net},
    options::{Imports, Way},
    Gpg,
};
use bu_pgp::{
    algorithm,
    keyblock::{Keyblock, ENCRYPTS},
    ring::{Rings, Who},
    say::{day, hex, quoted, shown, unhex, Console, Failure, Result},
    signature::{mailbox, sub, Signature},
    store::Store,
    trust::Trust,
    verify::Finds,
};
use std::{
    cell::RefCell,
    ffi::{OsStr, OsString},
    rc::Rc,
};

/// The front of the numbers that the program itself gives a failure.
const OWN: u32 = 2 << 24;
/// How many keys of a server are shown at once.
const PAGE: usize = 11;

fn not_found() -> Failure {
    Failure::new("Not found", OWN + 27)
}
/// The address that a person means with a name, if it is one alone.
pub fn address(name: &[u8]) -> Option<Vec<u8>> {
    let name = name.trim_ascii();
    let is_bare = !name.contains(&b'<') || name.starts_with(b"<") && name.ends_with(b">");
    let is_name = !matches!(name.first(), None | Some(b'=' | b'*' | b'@'));
    mailbox(name).filter(|_| is_bare && is_name)
}
/// A key ID as a server wants to have it.
fn asked(who: &Who) -> Option<String> {
    match who {
        Who::Id(own) | Who::Exactly(own) => Some(format!("0x{}", hex(own))),
        _ => None,
    }
}

/// What a server has for some words (draft-gallagher-openpgp-hkp, section 5.2).
#[derive(Debug, Default, PartialEq)]
struct Index {
    /// How many keys it says that it has.
    count: Option<usize>,
    keys: Vec<Row>,
}
#[derive(Debug, Default, PartialEq)]
struct Row {
    id: Vec<u8>,
    names: Vec<Vec<u8>>,
    text: String,
}
impl Index {
    fn read(raw: &[u8], now: u64) -> std::result::Result<Self, Option<u32>> {
        let mut own = Self::default();
        let mut stays = false;
        for line in raw.split(|b| *b == b'\n').map(<[u8]>::trim_ascii_end) {
            let mut words = line.split(|b| *b == b':');
            let first = words.next().unwrap_or_default();
            let words: Vec<&[u8]> = words.take(8).collect();
            let word = |at: usize| words.get(at).copied().unwrap_or_default();
            let number = |at: usize| std::str::from_utf8(word(at)).ok()?.parse::<u32>().ok();
            match first {
                b"info" => {
                    if number(0) != Some(1) {
                        return Err(number(0));
                    }
                    own.count = number(1).map(|own| own as usize);
                }
                b"pub" => {
                    let id = unhex(word(0)).filter(|own| matches!(own.len(), 4 | 8 | 20 | 32));
                    stays = id.is_some();
                    let Some(id) = id else { continue };
                    let mut text = String::new();
                    if let Some(own) = number(2).filter(|own| *own > 0) {
                        text.push_str(&format!("{own} bit "));
                    }
                    match number(1).map(|own| u8::try_from(own).unwrap_or(0)) {
                        Some(own) if algorithm::usage(own) != 0 => {
                            text.push_str(&format!("{} ", algorithm::name(own)));
                        }
                        Some(_) => text.push_str("unknown "),
                        None => {}
                    }
                    let long = &id[id.len().saturating_sub(8)..];
                    text.push_str(&format!("key {}", hex(long)));
                    let time = |at: usize| number(at).filter(|own| *own > 0).map(u64::from);
                    if let Some(own) = time(3) {
                        text.push_str(&format!(", created: {}", day(own)));
                    }
                    let end = time(4);
                    if let Some(own) = end {
                        text.push_str(&format!(", expires: {}", day(own)));
                    }
                    let has = |own: u8| word(5).contains(&own);
                    let is_over = has(b'e') || end.is_some_and(|own| own <= now);
                    let rows = [
                        (has(b'r'), " (revoked)"),
                        (has(b'd'), " (disabled)"),
                        (is_over, " (expired)"),
                    ];
                    rows.iter()
                        .filter(|own| own.0)
                        .for_each(|own| text.push_str(own.1));
                    let names = Vec::new();
                    own.keys.push(Row { id, names, text });
                }
                b"uid" if stays => {
                    if let Some(key) = own.keys.last_mut() {
                        key.names.push(bu_http::url::decode(word(0)));
                    }
                }
                _ => {}
            }
        }
        Ok(own)
    }
}
/// The rows that a person chose by their numbers.
fn chosen(words: &[u8], most: usize) -> Vec<usize> {
    let words = words.split(|b| b.is_ascii_whitespace() || *b == b',');
    let number = |own: &[u8]| std::str::from_utf8(own).ok()?.parse::<usize>().ok();
    let own = words.filter_map(number);
    own.filter(|own| (1..=most).contains(own)).collect()
}

impl Gpg {
    fn net(&self) -> Result<Rc<Net>> {
        if self.set.no_servers {
            return Err(Failure::new("No dirmngr", OWN + 92));
        }
        let mut net = self.net.borrow_mut();
        if net.is_none() {
            *net = Some(Rc::new(Net::new(&self.con, &self.set)?));
        }
        net.clone().ok_or_else(Failure::general)
    }
    /// Take keys by other rules than usual, and tell which ones there were.
    fn taking<T>(&mut self, own: Taking, job: impl FnOnce(&mut Self) -> T) -> (T, Vec<Vec<u8>>) {
        let old = std::mem::replace(&mut self.taking, own);
        let done = job(self);
        let own = std::mem::replace(&mut self.taking, old);
        (done, own.taken)
    }
    /// What is taken from a key server that was asked for some keys.
    fn from_server(&self, wanted: Vec<Who>) -> Taking {
        Taking {
            wanted: Some(wanted),
            public: true,
            ..Taking::all(&self.set.net_imports)
        }
    }
    /// The operands that name keys by their numbers. A server knows no others.
    fn numbers(&self, operands: &[OsString]) -> Vec<Who> {
        let mut all = Vec::new();
        for own in operands {
            match Who::read(own.as_encoded_bytes()) {
                Ok(Who::Id(own) | Who::Exactly(own)) => all.push(Who::Id(own)),
                _ => {
                    let own = quoted(own.as_encoded_bytes());
                    let text = format!("\"{own}\" not a key ID: skipping");
                    self.con.error(text);
                }
            }
        }
        all
    }
    /// Ask servers for keys, one after the other, and take them.
    fn received(
        &mut self,
        net: &Net,
        servers: &[String],
        ids: Vec<Who>,
        taking: Taking,
    ) -> Result<()> {
        let job = |gpg: &mut Self| {
            let (mut count, mut any) = (Count::default(), false);
            let mut worst = None;
            for own in ids.iter().filter_map(asked) {
                let target = format!("/pks/lookup?op=get&options=mr&search={own}");
                match net.ask(&gpg.con, servers, &target, None) {
                    Ok((raw, server)) => {
                        let page = server.page();
                        gpg.con.verbose(format_args!("data source: {page}"));
                        gpg.take_in(raw, &mut count)?;
                        any = true;
                    }
                    // Others may have it, and there may be other keys.
                    Err(e) if is_nothing(&e) => {}
                    Err(e) => {
                        worst = Some(e);
                        break;
                    }
                }
            }
            if any {
                gpg.imported(&count);
            }
            match worst {
                Some(e) => Err(e),
                None if any => Ok(()),
                None => Err(no_data()),
            }
        };
        self.taking(taking, job).0
    }
    pub fn receive(&mut self, operands: &[OsString]) -> Result<()> {
        let mut ids = self.numbers(operands);
        ids.reverse();
        if ids.is_empty() {
            return Ok(());
        }
        let net = self.net()?;
        let taking = self.from_server(ids.clone());
        self.received(&net, &net.servers, ids, taking)
    }

    pub fn send(&mut self, operands: &[OsString]) -> Result<()> {
        if self.set.no_servers {
            self.con.log("no keyserver known");
            return Err(Failure::new("No keyserver available", OWN + 186));
        }
        let mut worst = Ok(());
        for who in self.numbers(operands) {
            let Some((block, _)) = self.rings.find(&who) else {
                self.con.log("WARNING: nothing exported");
                let own = asked(&who).unwrap_or_default();
                let own = own.trim_start_matches("0x");
                self.con.log(format_args!("skipped \"{own}\": Not found"));
                worst = Err(not_found());
                continue;
            };
            let block = block.clone();
            let id = block.primary.long_id();
            let print = block.primary.hex();
            let raw = self.for_others(block)?;
            let net = self.net()?;
            self.con.status(format!("EXPORTED {print}"));
            let first = net.servers.first().map_or("none", |own| own);
            self.con.info(format_args!("sending key {id} to {first}"));
            let body = [b"keytext=", bu_http::url::encode(&raw).as_slice()].concat();
            let done = net.ask(&self.con, &net.servers, "/pks/add", Some(&body));
            if let Err(e) = done {
                self.con.status(format!("ERROR keyserver_send {}", e.code));
                self.con
                    .log(format_args!("keyserver send failed: {}", e.text));
                worst = Err(e);
            }
        }
        worst
    }

    pub fn refresh(&mut self, operands: &[OsString]) -> Result<()> {
        let mut whos = Vec::new();
        for own in operands {
            whos.push(self.who(own)?);
        }
        let mut ids: Vec<Who> = Vec::new();
        let mut liked = Vec::new();
        for block in self.rings.keys() {
            let print = Who::Id(block.primary.fingerprint.clone());
            let wanted = whos.is_empty() || whos.iter().any(|own| own.fits(block).is_some());
            if !wanted || ids.contains(&print) {
                continue;
            }
            if let Some(own) = self.liked_server(block) {
                liked.push((own, block.primary.long_id(), print.clone()));
            }
            ids.push(print);
        }
        ids.reverse();
        if ids.is_empty() {
            return Ok(());
        }
        let net = self.net()?;
        for (server, id, print) in liked {
            let name = shown(server.as_bytes());
            self.con
                .info(format_args!("requesting key {id} from {name}"));
            match self.from_liked(&net, &server, print.clone(), false) {
                Ok(()) => ids.retain(|own| *own != print),
                Err(e) => self.con.log(format_args!(
                    "WARNING: unable to refresh key {id} via {name}: {}",
                    e.text
                )),
            }
        }
        if ids.is_empty() {
            return Ok(());
        }
        let first = net.servers.first().map_or("none", |own| own);
        let (count, s) = (ids.len(), if ids.len() == 1 { "" } else { "s" });
        self.con
            .info(format_args!("refreshing {count} key{s} from {first}"));
        let taking = self.from_server(ids.clone());
        self.received(&net, &net.servers, ids, taking)
    }
    /// The server that the owner of a key wants to be asked, if whoever runs this wants it as well.
    fn liked_server(&self, block: &Keyblock) -> Option<String> {
        if !self.set.honors_server {
            return None;
        }
        let state = self.state(block);
        let at = state.main?;
        let sig = block.users[at].sigs.get(state.users[at].own?)?;
        String::from_utf8(sig.sub(sub::KEYSERVER)?.to_vec()).ok()
    }
    /// Ask such a server, whose address may be that of the key itself.
    fn from_liked(&mut self, net: &Net, server: &str, who: Who, quiet: bool) -> Result<()> {
        let is_page = server.starts_with("http://") || server.starts_with("https://");
        let taking = Taking {
            quiet,
            ..self.from_server(vec![who.clone()])
        };
        if !is_page {
            return self.received(net, &[server.to_owned()], vec![who], taking);
        }
        let raw = net.page(&self.con, server)?;
        self.taking(taking, |gpg| gpg.answered(raw, true)).0
    }
    fn answered(&mut self, raw: Vec<u8>, tells: bool) -> Result<()> {
        let mut count = Count::default();
        self.take_in(raw, &mut count)?;
        if tells {
            self.imported(&count);
        }
        Ok(())
    }

    pub fn fetch(&mut self, operands: &[OsString]) -> Result<()> {
        if operands.is_empty() {
            return Err(Failure::new("No name", OWN + 220));
        }
        let net = self.net()?;
        let (mut worst, mut any) = (Ok(()), false);
        for own in operands {
            let name = own.to_string_lossy();
            let told = shown(own.as_encoded_bytes());
            self.con.info(format_args!("requesting key from '{told}'"));
            match net.page(&self.con, &name) {
                Ok(raw) => {
                    let taking = Taking::all(&self.set.net_imports);
                    self.taking(taking, |gpg| gpg.answered(raw, true)).0?;
                    any = true;
                }
                Err(e) => {
                    let text = format!("WARNING: unable to fetch URI {told}: {}", e.text);
                    self.con.log(text);
                    worst = Err(e);
                }
            }
        }
        if any {
            Ok(())
        } else {
            worst
        }
    }

    pub fn search(&mut self, operands: &[OsString]) -> Result<()> {
        if operands.is_empty() {
            return Ok(());
        }
        let words = operands.iter().map(|own| {
            let raw = own.as_encoded_bytes();
            match Who::read(raw) {
                Ok(Who::Name(own)) => own,
                Ok(who) => asked(&who).map_or_else(|| raw.to_vec(), String::into_bytes),
                Err(_) => raw.to_vec(),
            }
        });
        let words = words.collect::<Vec<_>>().join(&b' ');
        let told = quoted(&words);
        let fails = |e: Failure| {
            self.con
                .log(format_args!("error searching keyserver: {}", e.text));
            e
        };
        let net = self.net().map_err(fails)?;
        let word = crate::net::escaped(&words);
        let target = format!("/pks/lookup?op=index&options=mr&fingerprint=on&search={word}");
        let con = &self.con;
        let raw = match net.ask(con, &net.servers, &target, None) {
            Ok((raw, server)) => {
                con.info(format_args!("data source: {}", server.page()));
                raw
            }
            Err(e) if is_nothing(&e) => {
                con.log(format_args!("key \"{told}\" not found on keyserver"));
                return Err(not_found());
            }
            Err(e) => return Err(fails(e)),
        };
        match raw.trim_ascii().first() {
            None => return Err(fails(Failure::new("End of file", (10 << 24) + 0x3fff))),
            Some(b'<') => {
                return Err(fails(Failure::new(
                    "Unsupported encoding",
                    (10 << 24) + 147,
                )))
            }
            _ => {}
        }
        let index = Index::read(&raw, self.rules.now).map_err(|version| {
            let version = version.unwrap_or(0);
            con.log(format_args!(
                "the server speaks version {version}, and not version 1"
            ));
            fails(Failure::new("Unsupported protocol", OWN + 121))
        })?;
        if self.set.colons {
            con.out(&raw);
            if con.batch.get() {
                return Ok(());
            }
        }
        if index.keys.is_empty() {
            con.log(format_args!("key \"{told}\" not found on keyserver"));
            return Ok(());
        }
        let all = index.count.unwrap_or(index.keys.len());
        for (page, rows) in index.keys.chunks(PAGE).enumerate() {
            let first = page * PAGE;
            for (at, own) in rows.iter().enumerate().filter(|_| !self.set.colons) {
                let mut text = format!("({})", first + at + 1);
                for name in &own.names {
                    text.push_str(&format!("\t{}\n", shown(name)));
                }
                con.line(format!("{text}\t  {}", own.text));
            }
            let last = first + rows.len();
            let text = format!(
                "Keys {}-{last} of {all} for \"{told}\". Numbers to get, N for more, or Q to end: ",
                first + 1
            );
            let answer = self.ask("GET_LINE", "keysearch.prompt", &text)?;
            let answer = answer.unwrap_or_else(|| "q".into());
            let answer = answer.as_encoded_bytes().trim_ascii();
            if answer.eq_ignore_ascii_case(b"q") {
                return Err(fails(Failure::new("Operation cancelled", OWN + 99)));
            }
            let rows = chosen(answer, last);
            if rows.is_empty() {
                continue;
            }
            let ids = rows.iter().map(|at| Who::Id(index.keys[at - 1].id.clone()));
            let ids: Vec<_> = ids.collect();
            let taking = self.from_server(ids.clone());
            let done = self.received(&net, &net.servers, ids, taking);
            return done.map_err(|e| {
                if !is_nothing(&e) {
                    return e;
                }
                self.con
                    .log(format_args!("key \"{told}\" not found on keyserver"));
                not_found()
            });
        }
        Ok(())
    }

    /// The ways to the key of somebody, as the options name them.
    fn ways(&self) -> Vec<Way> {
        let usual = || vec![Way::Local, Way::Directory];
        let mut all = self.set.locate.clone().unwrap_or_else(usual);
        if !all
            .iter()
            .any(|own| matches!(own, Way::Local | Way::NoLocal))
        {
            all.insert(0, Way::Local);
        }
        all.retain(|own| *own != Way::NoLocal);
        all
    }
    /// Get a key for an address in one of these ways.
    fn by_way(&mut self, way: &Way, raw: &[u8]) -> Result<Vec<Vec<u8>>> {
        let net = self.net()?;
        let mail = Mail::read(raw).ok_or_else(no_data)?;
        // Whoever answers can send any key. One without the address is not the one for it.
        let mut taking = Taking {
            public: true,
            quiet: true,
            mail: Some(raw.to_vec()),
            ..Taking::all(&Imports::default())
        };
        let target = || {
            let own = crate::net::escaped(raw);
            format!("/pks/lookup?op=get&options=mr&search={own}&exact=on")
        };
        let con = &self.con;
        let from_server = |servers: &[String]| net.ask(con, servers, &target(), None);
        let address = raw;
        let raw = match way {
            Way::Local | Way::NoLocal => return Err(Failure::no_key()),
            Way::Directory => {
                // Whoever keeps the directory answers for the names of this domain, and no others.
                taking.only_mail = true;
                net.directory(con, &mail)?
            }
            Way::Dane => net.dane(con, &mail)?,
            Way::Cert => match net.cert(&mail)? {
                Cert::Key(own) => own,
                Cert::Elsewhere(print, page) => {
                    let who = Who::Id(print);
                    let is_id = matches!(&who, Who::Id(own) if matches!(own.len(), 20 | 32));
                    taking.wanted = is_id.then(|| vec![who.clone()]);
                    let page = String::from_utf8_lossy(&page).into_owned();
                    match (page.is_empty(), asked(&who).filter(|_| is_id)) {
                        (true, Some(id)) => {
                            let target = format!("/pks/lookup?op=get&options=mr&search={id}");
                            net.ask(con, &net.servers, &target, None)?.0
                        }
                        (true, None) => return Err(no_data()),
                        (false, id) => {
                            let id = id.unwrap_or_default();
                            let id = &id[id.len().saturating_sub(16)..];
                            let page_told = shown(page.as_bytes());
                            con.info(format_args!("requesting key {id} from {page_told}"));
                            net.page(con, &page)?
                        }
                    }
                }
            },
            Way::Servers => {
                taking.imports = self.set.net_imports.clone();
                from_server(&net.servers)?.0
            }
            Way::Server(own) => {
                taking.imports = self.set.net_imports.clone();
                from_server(&[own.clone()])?.0
            }
            Way::Ldap(_) => return Err(Failure::new("LDAP is not here", 1)),
        };
        let (done, mut prints) = self.taking(taking, |gpg| gpg.answered(raw, true));
        done?;
        prints.dedup();
        // The keyring can know that the owner of a key took the name back.
        prints.retain(|own| {
            let found = self.rings.find(&Who::Id(own.clone()));
            found.is_some_and(|(own, _)| bears(own, &self.state(own), address))
        });
        Ok(prints)
    }
    /// Get a key for an address from others, in the first way that has one that will do.
    pub fn fetched<T>(
        &mut self,
        name: &str,
        mail: &[u8],
        mut taken: impl FnMut(&mut Self, &[u8]) -> Result<T>,
    ) -> Option<Result<T>> {
        let mut last = None;
        for way in self.ways().iter().filter(|own| **own != Way::Local) {
            let told = match way {
                Way::Cert => "DNS CERT",
                Way::Dane => "DANE",
                Way::Directory => "WKD",
                Way::Servers => "keyserver",
                Way::Server(own) => own,
                Way::Ldap(own) => own,
                Way::Local | Way::NoLocal => "Local",
            };
            let done = self.by_way(way, mail).and_then(|prints| match &prints[..] {
                [own] => {
                    let own = own.clone();
                    self.con
                        .verbose(format_args!("found fingerprint {}", hex(&own)));
                    taken(self, &own)
                }
                // Nobody knows which of several ones it is.
                _ => Err(Failure::new("No fingerprint", OWN + 178)),
            });
            let told = shown(told.as_bytes());
            match done {
                Ok(own) => {
                    let text = format!("automatically retrieved '{name}' via {told}");
                    self.con.verbose(text);
                    return Some(Ok(own));
                }
                Err(e) if e.code == crate::STOPPED => return Some(Err(e)),
                Err(e) => {
                    let text = format!("error retrieving '{name}' via {told}: {}", e.text);
                    self.con.log(text);
                    last = Some(Err(e));
                }
            }
        }
        last
    }
    /// Show a key that somebody may have.
    fn located(&self, block: &Keyblock, again: bool) {
        let checker = self.checker();
        let state = checker.look(block, 0);
        let fit = self.fit(block, &state, ENCRYPTS, None);
        if again && matches!(fit, crate::people::Fit::Good(_)) {
            checker.look(block, 0);
        }
        self.show_ring(block, &state);
    }
    pub fn locate(&mut self, operands: &[OsString]) -> Result<()> {
        if operands.is_empty() {
            return Ok(());
        }
        self.need_trust()?;
        self.checker().renew();
        let elsewhere = self.set.command == "locate-external-keys";
        let looks_here = !elsewhere && self.ways().contains(&Way::Local);
        for name in operands.iter().rev() {
            if let Err(e) = self.locate_one(name, looks_here) {
                if e.code == crate::STOPPED {
                    return Err(e);
                }
                self.con
                    .error(format_args!("error reading key: {}", e.text));
            }
        }
        Ok(())
    }
    fn locate_one(&mut self, name: &OsStr, looks_here: bool) -> Result<()> {
        let raw = name.as_encoded_bytes();
        let who = Who::read(raw)?;
        let mail = address(raw);
        let bare = mail.is_some() && !raw.contains(&b'<');
        let mut here: Vec<&Keyblock> = Vec::new();
        if looks_here {
            here.extend(self.rings.keys().filter(|own| who.fits(own).is_some()));
        }
        if mail.is_some() {
            let rank = |own: &&&Keyblock| {
                let level = self.trust.borrow().key(own, &self.state(own));
                (level, own.primary.created)
            };
            here = here.iter().max_by_key(rank).copied().into_iter().collect();
        }
        here.iter().for_each(|own| self.located(own, bare));
        let Some(mail) = mail.filter(|_| here.is_empty()) else {
            return Ok(());
        };
        let taken = |gpg: &mut Self, print: &[u8]| {
            gpg.checker().renew();
            let found = gpg.rings.find(&Who::Id(print.to_vec()));
            let (block, _) = found.ok_or_else(Failure::no_key)?;
            gpg.located(block, bare);
            Ok(())
        };
        match self.fetched(&shown(raw), &mail, taken) {
            // Where several came, the keyring has them, and there is nothing to complain of.
            Some(Err(e)) if !matches!(e.code & 0xffff, 9 | 178) => Err(e),
            _ => Ok(()),
        }
    }
    /// The same program once more, with what the files say now.
    fn anew(&self) -> Option<Self> {
        let quiet = Console::silent();
        let (rings, trust, takes) = home::open(&quiet, &self.set).ok()?;
        Some(Self {
            desk: self.desk.clone(),
            link: self.link.clone(),
            rules: self.rules.clone(),
            rings,
            takes,
            trust: RefCell::new(trust),
            store: Store::new(&self.set.home),
            words: RefCell::new(Vec::new()),
            taking: Taking::all(&self.set.imports),
        })
    }
    /// Get the key of a signature from wherever the options say.
    fn get_signer(&mut self, sig: &Signature) -> Result<()> {
        let who = match sig.issuer() {
            Some(own) => Who::Id(own.to_vec()),
            None => Who::Id(sig.issuer_id().to_vec()),
        };
        let is_there = |gpg: &Self| gpg.rings.find(&who).is_some();
        if is_there(self) {
            return Ok(());
        }
        let block = sig.sub(sub::KEY_BLOCK).and_then(|own| own.get(1..));
        if let Some(raw) = block.filter(|own| self.set.key_import && !own.is_empty()) {
            let taking = Taking {
                wanted: Some(vec![who.clone()]),
                public: true,
                ..Taking::all(&Imports {
                    own_sigs: true,
                    ..self.set.imports.clone()
                })
            };
            let raw = raw.to_vec();
            self.taking(taking, |gpg| gpg.answered(raw, false)).0?;
        }
        if is_there(self) || !self.set.key_retrieve {
            return Ok(());
        }
        let id = sig.long_id();
        let liked = sig.sub(sub::KEYSERVER).filter(|_| self.set.honors_server);
        let liked = liked.and_then(|own| String::from_utf8(own.to_vec()).ok());
        let net = self.net()?;
        if let Some(server) = liked {
            let name = shown(server.as_bytes());
            self.con.info(format_args!("Key available at: {name}"));
            self.con
                .info(format_args!("requesting key {id} from {name}"));
            // The others come next in any case.
            let _ = self.from_liked(&net, &server, who.clone(), true);
            if is_there(self) {
                return Ok(());
            }
        }
        let mail = sig.sub(sub::SIGNER).and_then(mailbox);
        if let Some(mail) = mail.filter(|_| self.ways().contains(&Way::Directory)) {
            // The directory is asked for a person, and the signature says who this is.
            let _ = self.by_way(&Way::Directory, &mail);
            if is_there(self) {
                return Ok(());
            }
        }
        if let Some(own) = &self.set.keyserver {
            let own = shown(own.as_bytes());
            self.con
                .info(format_args!("requesting key {id} from {own}"));
        }
        let taking = Taking {
            quiet: true,
            ..self.from_server(vec![who.clone()])
        };
        let target = format!(
            "/pks/lookup?op=get&options=mr&search={}",
            asked(&who).unwrap_or_default()
        );
        let (raw, server) = net.ask(&self.con, &net.servers, &target, None)?;
        self.con
            .verbose(format_args!("data source: {}", server.page()));
        self.taking(taking, |gpg| gpg.answered(raw, true)).0
    }
}
impl Finds for Gpg {
    fn find(&self, sig: &Signature) -> Option<(Rings, RefCell<Trust>)> {
        let mut other = self.anew()?;
        // That there is no key is told by whoever needs it.
        if let Err(e) = other.get_signer(sig) {
            self.con
                .verbose(format_args!("no key from others: {}", e.text));
        }
        Some((other.rings, other.trust))
    }
}

#[test]
fn an_index_is_read_as_it_was_meant() {
    let raw = b"info:1:3\r
pub:0123456789ABCDEF0123456789ABCDEF01234567:22:255:1767000000::\r
uid:Ann One <ann@example.org>:1767000000::
uid:Ann%3a%0aOther:::
pub:zz:1:2048:::
uid:nobody
pub:0123456789ABCDEF:99::1000:2000:dr
junk
";
    let own = Index::read(raw, 1000).unwrap();
    assert_eq!((own.count, own.keys.len()), (Some(3), 2));
    let first = &own.keys[0];
    assert_eq!(
        first.text,
        "255 bit EDDSA key 89ABCDEF01234567, created: 2025-12-29"
    );
    assert_eq!(
        first.names,
        [&b"Ann One <ann@example.org>"[..], b"Ann:\nOther"]
    );
    let second = &own.keys[1];
    assert_eq!(
        second.text,
        "unknown key 0123456789ABCDEF, created: 1970-01-01, expires: 1970-01-01 (revoked) (disabled)"
    );
    assert!(second.names.is_empty());
    assert_eq!(Index::read(b"info:2:1\n", 0), Err(Some(2)));
    for cut in 0..raw.len() {
        for b in [0, b':', b'\n', b'%', b'9', 255] {
            let mut odd = raw.to_vec();
            odd[cut] = b;
            let _ = (Index::read(&odd, 0), Index::read(&raw[..cut], 0));
        }
    }
}
#[test]
fn numbers_choose_rows() {
    assert_eq!(chosen(b"3 5", 11), [3, 5]);
    assert_eq!(chosen(b"1,12, 0 x 2", 11), [1, 2]);
    assert!(chosen(b"n", 11).is_empty());
}
