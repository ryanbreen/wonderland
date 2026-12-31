//! Listings of keys, for a person and for a program (DETAILS, "Format of the colon listings").
use crate::{net::Mail, options::Ids, Gpg};
use bu_pgp::{
    key::PublicKey,
    keyblock::{
        grouped, reason, KeyState, Keyblock, Part, State, Verdict, Why, AUTHENTICATES, CERTIFIES,
        ENCRYPTS, SHARES, SIGNS,
    },
    ring::Who,
    say::{between, day, hex, shown, Console, Failure, Result},
    signature::{mailbox, sub, Signature},
    trust::{counts, letter, level, name_hash, signer, Model},
};
use std::ffi::OsString;

/// Where a key that is listed comes from.
#[derive(Clone, Copy, PartialEq)]
pub enum From {
    /// A keyring, where the owner may trust it.
    Ring,
    /// The same, for the private keys that belong to it.
    Own,
    /// A file, where nobody knows yet. True for a private key, whose private part is not here.
    File(bool),
    /// The same without anything about its names.
    Bare(bool),
}
impl From {
    fn is_ring(self) -> bool {
        matches!(self, Self::Ring | Self::Own)
    }
}
/// What became of the signatures that were checked.
#[derive(Default)]
struct Count {
    good: usize,
    bad: usize,
    missing: usize,
    other: usize,
}
/// A text where nothing is told unless there is something.
fn told(own: Option<u64>) -> String {
    own.map(|own| own.to_string()).unwrap_or_default()
}
/// The letters of what a key is for.
fn letters(usage: u8, order: [(u8, char); 5]) -> String {
    order
        .iter()
        .filter(|own| usage & own.0 != 0)
        .map(|own| own.1)
        .collect()
}
const PEOPLE: [(u8, char); 5] = [
    (SIGNS, 'S'),
    (CERTIFIES, 'C'),
    (ENCRYPTS, 'E'),
    (AUTHENTICATES, 'A'),
    (SHARES, 'R'),
];
const PROGRAMS: [(u8, char); 5] = [
    (ENCRYPTS, 'e'),
    (SIGNS, 's'),
    (CERTIFIES, 'c'),
    (AUTHENTICATES, 'a'),
    (SHARES, 'r'),
];

/// What ends a key ends its parts as well.
pub fn with_the_whole(state: &State, now: u64) -> State {
    let mut state = state.clone();
    let whole = &state.primary;
    for own in &mut state.subkeys {
        if own.revoked.is_none() {
            own.revoked.clone_from(&whole.revoked);
        }
        if whole.is_expired(now) && own.expires.is_none_or(|own| Some(own) > whole.expires) {
            own.expires = whole.expires;
        }
    }
    state
}

/// How far a name can be believed, as it stands in front of it.
pub fn boxed(own: u8) -> &'static str {
    match own {
        level::MARGINAL => "[marginal]",
        level::FULL => "[  full  ]",
        level::ULTIMATE => "[ultimate]",
        level::NEVER => "[  never ]",
        level::UNDEFINED => "[  undef ]",
        _ => "[ unknown]",
    }
}
impl Gpg {
    /// The names of a command line that has to name a key.
    pub fn who(&self, own: &OsString) -> Result<Who> {
        Who::read(own.as_encoded_bytes())
    }
    pub fn list(&mut self, operands: &[OsString]) -> Result<()> {
        let secret = self.set.command == "list-secret-keys";
        let from = if secret { From::Own } else { From::Ring };
        let none = || Failure::new("No secret key", 17);
        if secret && !self.rings.keys().any(|own| self.has_private(own)) {
            // That there are none is only worth a word where one was asked for.
            return match operands.is_empty() {
                true => Ok(()),
                false => self.unread(&none()),
            };
        }
        let look = (
            self.set.command == "check-sigs" || self.set.sig_check,
            matches!(self.set.command, "list-sigs" | "check-sigs"),
        );
        self.need_trust()?;
        let mut count = Count::default();
        let mut told = false;
        if self.set.colons && !secret {
            // How the file was when this run began. That goes by other rules than it was made
            // by is told by a letter for each.
            let trust = self.trust.borrow();
            let [marginals, completes, depth, model] = trust.old_rules();
            let (created, next) = (trust.created, trust.next);
            let is_other = trust.is_other();
            let same = match trust.model {
                Model::Pgp => model == 1,
                Model::Classic => model == 0,
                _ => false,
            };
            let news = [
                (!is_other && trust.is_stale(self.rules.now), "o"),
                (!same, "t"),
                (is_other && trust.marginals != marginals, "m"),
                (is_other && trust.completes != completes, "c"),
                (is_other && trust.depth != depth, "d"),
            ];
            let news: String = news.iter().filter(|own| own.0).map(|own| own.1).collect();
            drop(trust);
            if is_other {
                self.checker().renew();
                told = true;
            }
            self.con.line(format!(
                "tru:{news}:{model}:{created}:{next}:{marginals}:{completes}:{depth}"
            ));
        }
        if !told {
            self.checker().renew();
        }
        let sigs = match look {
            (true, _) => Some(true),
            (_, own) => (own || self.set.sig_list).then_some(false),
        };
        let mut whos = Vec::new();
        for own in operands {
            match self.who(own) {
                Ok(own) => whos.push(own),
                Err(e) => return self.unread(&e),
            }
        }
        let mut any = false;
        for ring in &self.rings.0 {
            let mut first = true;
            for block in ring.keys() {
                if !whos.is_empty() && !whos.iter().any(|own| own.fits(block).is_some()) {
                    continue;
                }
                if secret && !self.has_private(block) {
                    continue;
                }
                any = true;
                if !self.set.colons && !self.set.lists.mailboxes {
                    let head = match self.set.lists.ring {
                        true => format!("Keyring: {}", ring.shown),
                        false => ring.shown.clone(),
                    };
                    let every = self.set.lists.ring && !whos.is_empty();
                    if every || first && whos.is_empty() {
                        self.con.line(&head);
                        self.con.line("-".repeat(head.chars().count()));
                    }
                }
                first = false;
                let state = if whos.is_empty() {
                    self.state(block)
                } else {
                    self.checker().look(block, 0)
                };
                self.show(block, &state, from, sigs, &mut count);
                if !self.set.colons && !self.set.lists.mailboxes {
                    self.con.line("");
                }
            }
        }
        if !any {
            self.rings.complain(&self.con);
        }
        if !whos.is_empty() && !any {
            let why = if secret { none() } else { Failure::no_key() };
            return self.unread(&why);
        }
        if look.0 && !self.set.colons {
            self.con.flush();
            let s = |own: usize| if own == 1 { "" } else { "s" };
            if count.good > 0 {
                let own = count.good;
                self.con.log(format_args!("{own} good signature{}", s(own)));
            }
            if count.bad > 0 {
                let own = count.bad;
                self.con.log(format_args!("{own} bad signature{}", s(own)));
            }
            if count.missing > 0 {
                self.unchecked(count.missing);
            }
            if count.other > 0 {
                let own = count.other;
                let why = if own == 1 { "an error" } else { "errors" };
                self.con.log(format_args!(
                    "{own} signature{} not checked due to {why}",
                    s(own)
                ));
            }
        }
        Ok(())
    }
    pub fn unchecked(&self, own: usize) {
        let (s, why) = if own == 1 {
            ("", "a missing key")
        } else {
            ("s", "missing keys")
        };
        self.con
            .log(format_args!("{own} signature{s} not checked due to {why}"));
    }
    fn unread(&self, why: &Failure) -> Result<()> {
        self.con
            .status(format!("ERROR keylist.getkey {}", why.code));
        self.con
            .error(format_args!("error reading key: {}", why.text));
        Ok(())
    }
    /// What can be believed of a key, without a word to anybody.
    pub fn state(&self, block: &Keyblock) -> State {
        let quiet = Console::silent();
        let find = |own: &[u8]| self.rings.key(own);
        block.state(&self.rules, &find, &quiet)
    }
    /// A key ID in the form that was asked for.
    fn id(&self, id: &[u8; 8]) -> String {
        let front = if self.set.hex_ids { "0x" } else { "" };
        match self.set.ids {
            Ids::Short => format!("{front}{}", hex(&id[4..])),
            _ => format!("{front}{}", hex(id)),
        }
    }
    /// One key as whoever asked wants to see it. `sigs` are listed, and checked if this is true.
    pub fn show_ring(&self, block: &Keyblock, state: &State) {
        let sigs = match (self.set.sig_check, self.set.sig_list) {
            (true, _) => Some(true),
            (_, true) => Some(false),
            _ => None,
        };
        self.show(block, state, From::Ring, sigs, &mut Count::default());
        if !self.set.colons && !self.set.lists.mailboxes {
            self.con.line("");
        }
    }
    fn show(
        &self,
        block: &Keyblock,
        state: &State,
        from: From,
        sigs: Option<bool>,
        count: &mut Count,
    ) {
        if let Some((block, state)) = main_first(block, state) {
            return self.show(&block, &state, from, sigs, count);
        }
        let state = &with_the_whole(state, self.rules.now);
        if self.set.colons {
            self.for_programs(block, state, from, sigs);
        } else if self.set.lists.mailboxes {
            for (user, own) in block.users.iter().zip(&state.users) {
                if let (true, Some(mail)) = (own.is_valid(), mailbox(&user.name)) {
                    let print = block.primary.hex();
                    self.con.line(format!("{print} {}", shown(&mail)));
                }
            }
        } else {
            self.for_people(block, state, from, sigs, count);
        }
    }
    /// The same for a key that is not in a keyring.
    pub fn show_file(&self, block: &Keyblock, secret: bool) {
        let state = self.state(block);
        let sigs = match (self.set.sig_check, self.set.sig_list) {
            (true, _) => Some(true),
            (_, true) => Some(false),
            _ => None,
        };
        self.show(
            block,
            &state,
            From::File(secret),
            sigs,
            &mut Count::default(),
        );
        if !self.set.colons && !self.set.lists.mailboxes {
            self.con.line("");
        }
    }

    /// A key of a file that nobody said anything about: what it claims to be, and no more.
    pub fn show_bare(&self, block: &Keyblock, secret: bool) {
        let state = self.state(block);
        if !self.set.colons {
            let sigs = (self.con.verbose.get() > 0).then_some(false);
            let from = From::Bare(secret);
            return self.for_people(block, &state, from, sigs, &mut Count::default());
        }
        let words = if secret {
            ["sec", "ssb"]
        } else {
            ["pub", "sub"]
        };
        let row = |word: &str, key: &PublicKey| {
            let (id, made) = (key.long_id(), key.created);
            format!("{word}:-:{}:{}:{id}:{made}::::", key.size(), key.algorithm)
        };
        self.con.line(
            row(words[0], &block.primary)
                .trim_end_matches(':')
                .to_string()
                + ":::-:",
        );
        for own in &block.users {
            self.con
                .line(format!("uid:::::::::{}:", between(&own.told())));
        }
        for own in &block.subkeys {
            self.con.line(row(words[1], &own.key));
        }
    }

    fn head(&self, word: &str, key: &PublicKey, own: &KeyState) -> String {
        let id = match self.set.ids {
            Ids::None => String::new(),
            _ => format!("/{}", self.id(&key.id())),
        };
        let mut line = format!("{word:<5} {}{id} {}", key.kind(), day(key.created.into()));
        if self.set.lists.usage {
            line.push_str(&format!(" [{}]", letters(own.usage, PEOPLE)));
        }
        if let Some(back) = &own.revoked {
            line.push_str(&format!(" [revoked: {}]", day(back.created.into())));
        } else if let Some(end) = own.expires {
            let word = if own.is_expired(self.rules.now) {
                "expired"
            } else {
                "expires"
            };
            line.push_str(&format!(" [{word}: {}]", day(end)));
        }
        line
    }
    fn for_people(
        &self,
        block: &Keyblock,
        state: &State,
        from: From,
        sigs: Option<bool>,
        count: &mut Count,
    ) {
        let con = &self.con;
        let words = |key: &PublicKey| match from {
            From::File(true) | From::Bare(true) => ["sec#", "ssb#"],
            From::Own if self.card_of(key).is_some() => ["sec>", "ssb>"],
            From::Own if self.has(key) => ["sec", "ssb"],
            From::Own => ["sec#", "ssb#"],
            _ => ["pub", "sub"],
        };
        let print = |key: &PublicKey, front: bool| {
            let own = match self.set.prints {
                0 => key.hex(),
                _ => grouped(&key.fingerprint),
            };
            let front = match front && self.set.prints > 0 && self.set.ids != Ids::None {
                true => "Key fingerprint = ",
                false => "",
            };
            con.line(format!("      {front}{own}"));
        };
        let grip = |key: &PublicKey| {
            if let (true, Some(own)) = (self.set.grips, key.keygrip()) {
                con.line(format!("      Keygrip = {}", hex(&own)));
            }
        };
        con.line(self.head(words(&block.primary)[0], &block.primary, &state.primary));
        print(&block.primary, true);
        if let Some(own) = self.card_of(&block.primary).filter(|_| from == From::Own) {
            let own = crate::card::short(&own);
            con.line(format!("      Card serial no. = {own}"));
        }
        grip(&block.primary);
        for (own, secret) in &state.revokers {
            let own = if self.set.prints > 0 {
                grouped(own)
            } else {
                hex(own)
            };
            let secret = if *secret { " (sensitive)" } else { "" };
            con.line(format!("      Revocable by: {own}{secret}"));
        }
        let mut list = |all: &[Signature], part: Part| {
            for sig in all {
                if let Some(checks) = sigs {
                    self.sig_for_people(block, part, sig, checks, count);
                }
            }
        };
        list(&block.direct, Part::Primary);
        let room = match self.set.ids {
            Ids::None => 14,
            Ids::Short => 12,
            Ids::Long => 20,
        } + if self.set.hex_ids { 2 } else { 0 };
        let now = self.rules.now;
        for (at, user) in block.users.iter().enumerate() {
            let own = &state.users[at];
            let back = own.revoked.is_some();
            let hidden = (back || own.expired) && !self.set.lists.users;
            if hidden && (from.is_ring() || self.taking.imports.show) {
                continue;
            }
            let word = match from {
                From::Bare(_) => {
                    con.line(format!("{:room$}{}", "uid", shown(&user.told())));
                    list(&user.sigs, Part::User(at));
                    continue;
                }
                _ if back => Some("[ revoked]"),
                _ if own.expired => Some("[ expired]"),
                From::File(_) => None,
                _ if !self.set.lists.validity => None,
                _ if state.primary.revoked.is_some() => Some("[ revoked]"),
                _ if state.primary.is_expired(now) => Some("[ expired]"),
                _ => Some(boxed(self.trust.borrow().name(block, at))),
            };
            let word = word.unwrap_or("          ");
            con.line(format!("{:room$}{word} {}", "uid", shown(&user.told())));
            let mail = mailbox(&user.name).filter(|_| user.is_name && self.set.wkd_hash);
            if let Some(own) = mail.as_deref().and_then(Mail::read) {
                let (name, domain) = (own.directory_name(), shown(&own.domain));
                con.line(format!("{:room$}{name}@{domain}", ""));
            }
            list(&user.sigs, Part::User(at));
        }
        for (at, subkey) in block.subkeys.iter().enumerate() {
            let own = &state.subkeys[at];
            let gone = own.revoked.is_some() || own.is_expired(now) || !own.valid;
            let hidden = match from {
                From::Ring | From::Own => gone && !self.set.lists.subkeys,
                From::File(_) => {
                    gone && self.taking.imports.show && !self.set.lists.subkeys || !own.valid
                }
                From::Bare(_) => false,
            };
            if hidden {
                continue;
            }
            con.line(self.head(words(&subkey.key)[1], &subkey.key, own));
            if self.set.prints > 1 || self.set.sub_prints {
                print(&subkey.key, false);
            }
            grip(&subkey.key);
            list(&subkey.sigs, Part::Subkey(at));
        }
    }
    /// What became of a signature on a key. None where whoever made it is unknown.
    pub fn check_sig(&self, block: &Keyblock, part: Part, sig: &Signature) -> Option<Verdict> {
        self.check_sig_to(block, part, sig, &self.con)
    }
    pub fn check_sig_to(
        &self,
        block: &Keyblock,
        part: Part,
        sig: &Signature,
        con: &Console,
    ) -> Option<Verdict> {
        let (by, is_primary) = match block.is_own(sig) {
            true => (&block.primary, true),
            false => signer(&self.rings, sig)?,
        };
        if !block.is_own(sig) && !counts(sig, &self.rules) {
            con.once("Note: third-party key signatures using the SHA1 algorithm are rejected");
            con.once("(use option \"--allow-weak-key-signatures\" to override)");
            return Some(Verdict::Unusable(Why::Hash));
        }
        if !is_primary {
            let (id, class) = (by.long_id(), sig.class);
            let text = Why::Usage.failure().text;
            con.info(format_args!(
                "bad key signature from key {id}: {text} (0x{class:02x}, 0x2)"
            ));
            return Some(Verdict::Unusable(Why::Usage));
        }
        if part == Part::Primary && !block.is_own(sig) {
            // Only whom the owner named may revoke the key.
            let named = self.state(block).revokers;
            if !named.iter().any(|own| own.0 == by.fingerprint) {
                return Some(Verdict::Unusable(Why::General));
            }
        }
        let quiet = Console::silent();
        Some(block.over(part, sig, by, &self.rules, &quiet))
    }
    /// Who made a signature, by the first name on the key.
    fn maker(&self, block: &Keyblock, sig: &Signature) -> Option<Vec<u8>> {
        if block.is_own(sig) {
            return Some(block.name(&self.state(block)));
        }
        let who = match sig.issuer() {
            Some(own) => own.to_vec(),
            None => sig.issuer_id().to_vec(),
        };
        let (own, _) = self.rings.find(&Who::Id(who))?;
        Some(own.name(&self.state(own)))
    }
    /// One signature with what became of it.
    pub fn sig_shown(&self, block: &Keyblock, part: Part, sig: &Signature) {
        let mut count = Count::default();
        self.sig_for_people(block, part, sig, true, &mut count);
        if count.missing > 0 {
            self.sig_line("sig", '?', sig, "[User ID not found]");
        }
    }
    fn sig_for_people(
        &self,
        block: &Keyblock,
        part: Part,
        sig: &Signature,
        checks: bool,
        count: &mut Count,
    ) {
        let verdict = checks.then(|| self.check_sig(block, part, sig));
        let mut mark = ' ';
        let mut failure = None;
        if let Some(own) = verdict {
            let Some(own) = own else {
                count.missing += 1;
                return;
            };
            (mark, failure) = match own {
                Verdict::Good => ('!', None),
                Verdict::Bad => ('-', None),
                Verdict::Unusable(why) => ('%', Some(why.failure().text)),
            };
            match own {
                Verdict::Good => count.good += 1,
                Verdict::Bad => count.bad += 1,
                Verdict::Unusable(_) => count.other += 1,
            }
        }
        let word = if matches!(sig.class, 0x20 | 0x28 | 0x30) {
            "rev"
        } else {
            "sig"
        };
        let name = match failure {
            Some(own) => format!("[{own}] "),
            None if block.is_own(sig) => "[self-signature]".into(),
            None => match self.maker(block, sig) {
                Some(own) => shown(&own),
                None => "[User ID not found]".into(),
            },
        };
        self.sig_line(word, mark, sig, &name);
        self.said(sig);
    }
    fn sig_line(&self, word: &str, mark: char, sig: &Signature, name: &str) {
        let class = match sig.class {
            0x11..=0x13 => char::from(sig.class - 0x10 + b'0'),
            _ => ' ',
        };
        let has = |kind: u8, own: char| if sig.sub(kind).is_some() { own } else { ' ' };
        let no = |kind: u8, own: char| match sig.sub(kind) {
            Some([0, ..]) => own,
            _ => ' ',
        };
        let depth = match sig.sub(sub::TRUST) {
            Some([own @ 1..=9, ..]) => char::from(b'0' + own),
            Some([own, ..]) if *own > 9 => 'T',
            _ => ' ',
        };
        let expired = if sig.is_expired(self.rules.now) {
            'X'
        } else {
            ' '
        };
        let flags: String = [
            no(sub::EXPORTABLE, 'L'),
            no(sub::REVOCABLE, 'R'),
            has(sub::POLICY, 'P'),
            has(sub::NOTATION, 'N'),
            expired,
            depth,
        ]
        .iter()
        .collect();
        let end = match (self.set.lists.ends, sig.expires()) {
            (false, _) => String::new(),
            (_, Some(own)) => format!(" {}", day(own)),
            _ => " never     ".into(),
        };
        let id = self.id(&sig.issuer_id());
        let made = day(sig.created.into());
        self.con.line(format!(
            "{word}{mark}{class} {flags} {id} {made}{end}  {name}"
        ));
    }
    /// What a signature has to say beside that.
    fn said(&self, sig: &Signature) {
        let con = &self.con;
        for own in sig
            .subs()
            .filter(|own| own.kind == sub::POLICY && self.set.lists.policy)
        {
            con.line(format!("   Signature policy: {}", shown(own.body)));
        }
        for own in sig
            .subs()
            .filter(|own| own.kind == sub::KEYSERVER && self.set.lists.keyserver)
        {
            con.line(format!("   Preferred keyserver: {}", shown(own.body)));
        }
        for own in sig.notations() {
            let on = match own.name.contains(&b'@') {
                true => self.set.lists.others,
                false => self.set.lists.standard,
            };
            if on {
                let front = if own.critical {
                    "Critical signature"
                } else {
                    "Signature"
                };
                let value = match own.readable {
                    true => shown(own.value),
                    false => format!("[ not human readable ({} bytes) ]", own.value.len()),
                };
                con.line(format!("   {front} notation: {}={value}", shown(own.name)));
            }
        }
        let told = matches!(sig.sub(sub::REASON), Some([_, _, ..] | [1..=255]));
        if told {
            self.reason(sig);
        }
    }
    fn reason(&self, sig: &Signature) {
        if let Some([code, text @ ..]) = sig.sub(sub::REASON) {
            self.con
                .line(format!("      reason for revocation: {}", reason(*code)));
            for line in text.split(|b| *b == b'\n').filter(|own| !own.is_empty()) {
                self.con
                    .line(format!("         revocation comment: {}", shown(line)));
            }
        }
    }
    /// A revocation that stands on its own in a file.
    pub fn show_revocation(&self, sig: &Signature) {
        let id = sig.issuer_id().to_vec();
        let found = self.rings.find(&Who::Id(id));
        let verdict = found.and_then(|(block, _)| self.check_sig(block, Part::Primary, sig));
        let mark = match verdict {
            Some(Verdict::Good) => '!',
            Some(Verdict::Bad) => '-',
            Some(Verdict::Unusable(_)) => '%',
            None => '?',
        };
        let name = found.map(|(block, _)| block.name(&self.state(block)));
        if self.set.colons {
            let name = name.map(|own| between(&own)).unwrap_or_default();
            self.con
                .line(self.sig_words("rvs", &mark.to_string(), sig, &name));
            self.parts(sig);
            return;
        }
        let name = name.map_or("[User ID not found]".into(), |own| shown(&own));
        self.sig_line("rvs", mark, sig, &name);
        self.reason(sig);
    }

    fn for_programs(&self, block: &Keyblock, state: &State, from: From, sigs: Option<bool>) {
        let con = &self.con;
        let trust = self.trust.borrow();
        let now = self.rules.now;
        let key = &block.primary;
        let (valid, owner) = (trust.key(block, state), trust.trusted(&key.fingerprint));
        let of = |own: &KeyState| match () {
            () if state.primary.revoked.is_some() || own.revoked.is_some() => 'r',
            () if state.primary.is_expired(now) || own.is_expired(now) => 'e',
            () => letter(valid),
        };
        let words = match from {
            From::File(true) | From::Own => ["sec", "ssb"],
            _ => ["pub", "sub"],
        };
        // Whether the private part is there.
        let token = |key: &PublicKey| match (from, self.has(key)) {
            (From::Own, false) => "#".into(),
            (From::Ring, true) if !self.set.with_secret => String::new(),
            (From::Own | From::Ring, true) => match self.card_of(key) {
                Some(own) => hex(&own),
                None => "+".into(),
            },
            _ => String::new(),
        };
        let mut usage = letters(state.primary.usage, PROGRAMS);
        if state.primary.revoked.is_none() && !state.primary.is_expired(now) {
            let subkeys = state.subkeys.iter();
            let subkeys =
                subkeys.filter(|own| own.valid && own.revoked.is_none() && !own.is_expired(now));
            let whole = subkeys.fold(state.primary.usage, |all, own| all | own.usage);
            usage.push_str(&letters(whole & !SHARES, PROGRAMS).to_uppercase());
        }
        if owner & 0x80 != 0 {
            usage.push('D');
        }
        let curve = |key: &PublicKey| key.curve().map_or("", |own| own.name);
        let fits = |key: &PublicKey| {
            let own = [(key.version == 5, "8"), (key.is_compliant(), "23")];
            let own = own.iter().filter(|own| own.0).map(|own| own.1);
            own.collect::<Vec<_>>().join(" ")
        };
        let more = |key: &PublicKey| {
            con.line(format!("fpr:::::::::{}:", key.hex()));
            let secret = from == From::Own || self.set.with_secret && self.has(key);
            let grips = self.set.grips || secret;
            if let (true, Some(own)) = (grips, key.keygrip()) {
                con.line(format!("grp:::::::::{}:", hex(&own)));
            }
            if self.set.key_data {
                for (at, number) in key.numbers.iter().enumerate() {
                    // The object of a curve has its size in front.
                    let is_curve = key.curve().is_some() && at != 1;
                    let size = if is_curve {
                        hex(&[number.len() as u8])
                    } else {
                        String::new()
                    };
                    con.line(format!("pkd:{at}:{}:{size}{}:", key.bits[at], hex(number)));
                }
            }
        };
        con.line(format!(
            "{}:{}:{}:{}:{}:{}:{}::{}:::{usage}:::{}::{}:{}::0:",
            words[0],
            of(&state.primary),
            key.size(),
            key.algorithm,
            key.long_id(),
            key.created,
            told(state.primary.expires),
            letter(owner & 15),
            token(key),
            curve(key),
            fits(key)
        ));
        for (own, secret) in &state.revokers {
            let kind = if *secret { "80s" } else { "80" };
            let algorithm = block.direct.iter().flat_map(Signature::subs);
            let algorithm = algorithm.filter(|one| one.kind == sub::REVOKER);
            let mut algorithm = algorithm.filter(|one| one.body.ends_with(own));
            let algorithm = algorithm
                .next()
                .and_then(|own| own.body.get(1))
                .copied()
                .unwrap_or(0);
            con.line(format!("rvk:::{algorithm}::::::{}:{kind}:", hex(own)));
        }
        more(key);
        let list = |all: &[Signature], part: Part| {
            for sig in all {
                if let Some(checks) = sigs {
                    self.sig_for_programs(block, part, sig, checks);
                }
            }
        };
        list(&block.direct, Part::Primary);
        for (at, user) in block.users.iter().enumerate() {
            let own = &state.users[at];
            let word = match () {
                () if state.primary.revoked.is_some() || own.revoked.is_some() => 'r',
                () if state.primary.is_expired(now) || own.expired => 'e',
                () => letter(trust.name(block, at)),
            };
            let made = match own.own.is_some() && own.revoked.is_none() {
                true => own.created.to_string(),
                false => String::new(),
            };
            let kind = if user.is_name { "uid" } else { "uat" };
            let name = match user.is_name {
                true => between(&user.name),
                false => {
                    let count = bu_pgp::signature::subs(&user.name).count();
                    format!("{count} {}", user.name.len())
                }
            };
            con.line(format!(
                "{kind}:{word}::::{made}:{}:{}::{name}::::::::::0:",
                told(own.expires),
                hex(&name_hash(user))
            ));
            list(&user.sigs, Part::User(at));
        }
        for (at, subkey) in block.subkeys.iter().enumerate() {
            let own = &state.subkeys[at];
            let key = &subkey.key;
            con.line(format!(
                "{}:{}:{}:{}:{}:{}:{}:::::{}:::{}::{}:{}:",
                words[1],
                if own.valid { of(own) } else { 'i' },
                key.size(),
                key.algorithm,
                key.long_id(),
                key.created,
                told(own.expires),
                letters(own.usage, PROGRAMS),
                token(key),
                curve(key),
                fits(key)
            ));
            more(key);
            list(&subkey.sigs, Part::Subkey(at));
        }
    }
    fn sig_for_programs(&self, block: &Keyblock, part: Part, sig: &Signature, checks: bool) {
        let word = if matches!(sig.class, 0x20 | 0x28 | 0x30) {
            "rev"
        } else {
            "sig"
        };
        let name = self.maker(block, sig);
        let verdict = checks.then(|| self.check_sig(block, part, sig));
        let name = match verdict {
            Some(Some(Verdict::Unusable(why))) => Some(format!("[{}] ", why.failure().text).into()),
            _ => name,
        };
        let mark = match verdict {
            None if name.is_none() => "?",
            None => "",
            Some(Some(Verdict::Good)) => "!",
            Some(Some(Verdict::Bad)) => "-",
            Some(Some(Verdict::Unusable(_))) => "%",
            Some(None) => "?",
        };
        let name = match name {
            Some(own) => between(&own),
            None if checks => String::new(),
            None => "[User ID not found]".into(),
        };
        self.con.line(self.sig_words(word, mark, sig, &name));
        self.parts(sig);
    }
    /// The subpackets of a signature that were asked for, the highest kind first.
    fn parts(&self, sig: &Signature) {
        let wanted = &self.set.lists.subs;
        let mut all: Vec<_> = sig
            .subs()
            .map(|own| (1, own))
            .chain(sig.outer_subs().map(|own| (0, own)))
            .filter(|own| wanted.contains(&own.1.kind))
            .collect();
        all.sort_by_key(|own| std::cmp::Reverse(own.1.kind));
        for (hashed, own) in all {
            let mut body = String::new();
            for one in own.body {
                match one {
                    b' '..=b'~' if !b"%:".contains(one) => body.push(char::from(*one)),
                    _ => body.push_str(&format!("%{one:02X}")),
                }
            }
            let flags = hashed | u8::from(own.critical) << 1;
            let (kind, size) = (own.kind, own.body.len());
            self.con.line(format!("spk:{kind}:{flags:x}:{size}:{body}"));
        }
    }
    fn sig_words(&self, word: &str, mark: &str, sig: &Signature, name: &str) -> String {
        let mut trust = match sig.sub(sub::TRUST) {
            Some([depth, amount, ..]) => format!("{depth} {amount}"),
            _ => String::new(),
        };
        if let Some(own) = sig.sub(sub::REGEX) {
            let own = own.split(|b| *b == 0).next().unwrap_or(own);
            trust.push_str(&format!(":{}", between(own)));
        } else {
            trust.push(':');
        }
        let local = matches!(sig.sub(sub::EXPORTABLE), Some([0, ..]));
        let mut class = format!("{:02x}{}", sig.class, if local { 'l' } else { 'x' });
        let mut comment = String::new();
        if let Some([code, text @ ..]) = sig.sub(sub::REASON) {
            class.push_str(&format!(",{code:02x}"));
            if !text.is_empty() {
                comment = format!("::::{}:", between(text));
            }
        }
        format!(
            "{word}:{mark}::{}:{}:{}:{}:{trust}:{name}:{class}::{}:::{}:{comment}",
            sig.algorithm,
            sig.long_id(),
            sig.created,
            told(sig.expires()),
            sig.issuer().map(hex).unwrap_or_default(),
            sig.hash.0
        )
    }
}
/// The key with the name that counts most in front, where it is not there already.
pub fn main_first(block: &Keyblock, state: &State) -> Option<(Keyblock, State)> {
    let main = state.main.filter(|own| *own > 0)?;
    let (mut block, mut state) = (block.clone(), state.clone());
    block.users[..=main].rotate_right(1);
    state.users[..=main].rotate_right(1);
    state.main = Some(0);
    Some((block, state))
}
