//! --edit-key: a menu in which somebody looks at a key and changes it. What each word does to the
//! key is in [`crate::rework`].
use crate::{
    list::{main_first, with_the_whole},
    rework::Work,
    Gpg, STOPPED,
};
use bu_pgp::{
    key::PublicKey,
    keyblock::{
        grouped, KeyState, Keyblock, AUTHENTICATES, CERTIFIES, ENCRYPTS, SHARES, SIGNS,
    },
    ring::Who,
    say::{day, hex, shown, Failure, Result},
    trust::{level, word},
};
use std::ffi::OsString;

const QUESTION: &str = "\
How far do you trust the owner of this key to check whose keys other keys are,
before signing them?

  1 = I do not know, or do not want to say
  2 = not at all
  3 = a little
  4 = fully
  5 = as much as myself, because the key is mine
  m = back to the menu
";

/// How long a key lives, as a listing has it.
pub fn end_of(own: &KeyState, now: u64) -> String {
    match (&own.revoked, own.expires) {
        (Some(back), _) => format!("revoked: {}", day(back.created.into())),
        (_, Some(end)) if end <= now => format!("expired: {}", day(end)),
        (_, Some(end)) => format!("expires: {}", day(end)),
        _ => "expires: never     ".into(),
    }
}

impl Gpg {
    /// Something for the person alone, whom a script does not have.
    pub fn person(&self, text: impl std::fmt::Display) {
        if !(self.set.no_tty && self.set.commands.is_some()) {
            self.con.plain(text);
        }
    }
    fn picture(&self, work: &Work) {
        let block = &work.block;
        let state = with_the_whole(&self.state(block), self.rules.now);
        let trust = self.trust.borrow();
        let now = self.rules.now;
        let head = |name: &str, mark: char, key: &PublicKey, own: &KeyState| {
            let made = day(key.created.into());
            let end = end_of(own, now);
            let all = [
                (SIGNS, 'S'),
                (CERTIFIES, 'C'),
                (ENCRYPTS, 'E'),
                (AUTHENTICATES, 'A'),
                (SHARES, 'R'),
            ];
            let usage = all.iter().filter(|one| own.usage & one.0 != 0);
            let usage: String = usage.map(|one| one.1).collect();
            self.person(format_args!(
                "{name}{mark} {}/{}",
                key.kind(),
                key.long_id()
            ));
            self.person(format_args!(
                "     created: {made}  {end}  usage: {usage:<4}"
            ));
            if let Some(own) = self.card_of(key).filter(|_| work.is_mine) {
                let own = crate::card::short(&own);
                self.person(format_args!("     card-no: {own}"));
            }
        };
        let names = if work.is_mine {
            ["sec", "ssb"]
        } else {
            ["pub", "sub"]
        };
        self.person("");
        for (print, _) in &state.revokers {
            let found = self.rings.find(&Who::Id(print.clone())).map(|own| own.0);
            let name = found.map(|own| shown(&own.name(&self.state(own))));
            let name = name.unwrap_or_default();
            self.person(format_args!("{} can revoke this key: {name}", hex(print)));
        }
        head(names[0], ' ', &block.primary, &state.primary);
        let owner = trust.trusted(&block.primary.fingerprint);
        let valid = match trust.key(block, &state) {
            _ if state.primary.revoked.is_some() => "revoked",
            _ if state.primary.is_expired(now) => "expired",
            own => word(own),
        };
        self.person(format_args!(
            "     trust: {:<13} validity: {valid}",
            word(owner & 15)
        ));
        if owner & 0x80 != 0 {
            self.person("*** This key has been disabled");
        }
        for (at, (own, state)) in block.subkeys.iter().zip(&state.subkeys).enumerate() {
            let mark = if work.keys[at] { '*' } else { ' ' };
            head(names[1], mark, &own.key, state);
        }
        for (at, user) in block.users.iter().enumerate() {
            let own = &state.users[at];
            let told = match () {
                () if own.revoked.is_some() || state.primary.revoked.is_some() => "[ revoked]",
                () if own.expired || state.primary.is_expired(now) => "[ expired]",
                () => crate::list::boxed(trust.name(block, at)),
            };
            let mark = match () {
                () if work.names[at] => '*',
                () if state.main == Some(at) => '.',
                () => ' ',
            };
            let name = shown(&user.told());
            self.person(format_args!("{told} ({}){mark} {name}", at + 1));
        }
        self.person("");
    }
    pub fn edit(&mut self, operands: &[OsString]) -> Result<()> {
        self.needs(operands, "--edit-key user-id [commands]")?;
        let who = self.who(&operands[0])?;
        let Some((block, _)) = self.rings.find(&who) else {
            let name = shown(operands[0].as_encoded_bytes());
            self.con
                .error(format_args!("key \"{name}\" not found: No public key"));
            return Ok(());
        };
        let block = block.clone();
        self.need_trust()?;
        self.checker().renew();
        let state = self.checker().look(&block, 0);
        let is_mine = self.has_private(&block);
        // The name that counts most stands in front, and nobody wants the others to move about.
        let first = main_first(&block, &state).map_or_else(|| block.clone(), |own| own.0);
        let mut work = Work::new(&block, first, is_mine);
        if is_mine {
            self.person("The private part of this key is here.");
        }
        self.picture(&work);
        let mut given = operands[1..].iter();
        loop {
            let line = match given.next() {
                Some(own) => Some(own.clone()),
                // A script that asks for one change does not wait for more of them.
                None if self.con.batch.get() && self.set.commands.is_none() => Some("quit".into()),
                None => self.ask("GET_LINE", "keyedit.prompt", "gpg> ")?,
            };
            self.rules.now = bu_pgp::say::now();
            let Some(line) = line else {
                if work.is_changed() {
                    self.con.log("the key is as it was, because nobody said save");
                }
                return Ok(());
            };
            let line = line.to_string_lossy();
            let line = line.trim();
            let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            let word = word.to_ascii_lowercase();
            match &word[..] {
                "" | "list" | "l" => self.picture(&work),
                "quit" | "q" => {
                    if !work.is_changed() {
                        return Ok(());
                    }
                    if self.agrees("keyedit.save.okay", "Save the changes?")? {
                        return self.saved(work);
                    }
                    // A script has said it once, which is enough.
                    if self.set.commands.is_some()
                        || self.agrees("keyedit.cancel.okay", "Leave without them?")?
                    {
                        return Ok(());
                    }
                }
                "save" => return self.saved(work),
                "help" | "?" => {
                    for (word, _, text) in WORDS.iter().filter(|own| !own.2.is_empty()) {
                        self.person(format_args!("{word:<13} {text}"));
                    }
                    self.person(HELP);
                }
                "fpr" => {
                    let own = grouped(&work.block.primary.fingerprint);
                    self.person(format_args!(" Primary key fingerprint: {own}\n"));
                }
                "grip" => {
                    for own in work.block.keys() {
                        let grip = own.keygrip().map(|own| hex(&own)).unwrap_or_default();
                        self.person(format_args!("{}: Keygrip = {grip}", own.long_id()));
                    }
                    self.person("");
                }
                "trust" => {
                    if self.decide(&work.block)? {
                        self.picture(&work);
                        self.person("What follows from this for other keys is found out when the program runs again.\n");
                    }
                }
                "enable" | "disable" => {
                    let print = &work.block.primary.fingerprint;
                    let old = self.trust.borrow().given(print).unwrap_or(0);
                    let new = match word == "enable" {
                        true => old & 0x7f,
                        false => old | 0x80,
                    };
                    if new != old {
                        self.trust_owner(print, new)?;
                    }
                }
                own => {
                    let Some((own, private, _)) = WORDS.iter().find(|one| one.0 == own) else {
                        self.con.log("Invalid command  (try \"help\")");
                        continue;
                    };
                    if *private && !work.is_mine {
                        self.con.log("The private part of the key is not here.");
                        continue;
                    }
                    match self.reworked(&mut work, own, rest.trim()) {
                        Ok(true) => self.picture(&work),
                        Ok(false) => {}
                        Err(e) if e.code == STOPPED => return Err(e),
                        // The menu goes on. What a script gives with the command does not.
                        Err(e) => {
                            self.con.error(format_args!("{own} failed: {}", e.text));
                            if self.con.batch.get() {
                                return Ok(());
                            }
                        }
                    }
                }
            }
        }
    }
    /// Ask how far the owner is trusted. False where nothing changed.
    fn decide(&self, block: &Keyblock) -> Result<bool> {
        self.person(QUESTION);
        loop {
            let own = self.ask("GET_LINE", "edit_ownertrust.value", "Your decision? ")?;
            let Some(own) = own else {
                return Err(Failure::new("", STOPPED));
            };
            let own = match own.as_encoded_bytes() {
                b"m" | b"M" | b"q" | b"Q" => return Ok(false),
                b"1" => level::UNDEFINED,
                b"2" => level::NEVER,
                b"3" => level::MARGINAL,
                b"4" => level::FULL,
                b"5" => level::ULTIMATE,
                _ => continue,
            };
            let text = "Do you really want to set this key to ultimate trust?";
            if own == level::ULTIMATE && !self.agrees("edit_ownertrust.set_ultimate.okay", text)? {
                continue;
            }
            let print = &block.primary.fingerprint;
            let old = self.trust.borrow().given(print).unwrap_or(0);
            let own = own | old & 0x80;
            if own != old {
                self.trust_owner(print, own)?;
            }
            return Ok(own != old);
        }
    }
}
/// The words of the menu, whether they need the private part of the key, and what they do.
#[rustfmt::skip]
const WORDS: &[(&str, bool, &str)] = &[
    ("quit", false, "leave this menu"),
    ("save", false, "write the changes, and leave this menu"),
    ("help", false, "show this help"),
    ("list", false, "show the key again"),
    ("fpr", false, "show the fingerprint"),
    ("grip", false, "show the keygrips"),
    ("uid", false, "mark the name N, or the other way around"),
    ("key", false, "mark the subkey N, or the other way around"),
    ("check", false, "check the signatures"),
    ("sign", false, "sign the names"),
    ("lsign", false, "sign them for yourself alone"),
    ("tsign", false, "sign them, and trust the owner to do so for others"),
    ("nrsign", false, "sign them for ever"),
    ("lnrsign", false, ""), ("nrlsign", false, ""), ("ltsign", false, ""), ("tlsign", false, ""),
    ("nrtsign", false, ""), ("tnrsign", false, ""),
    ("revsig", false, "take your signatures back"),
    ("delsig", false, "delete signatures of the marked names"),
    ("adduid", true, "add a name"),
    ("addphoto", true, "add a picture"),
    ("primary", true, "have the marked name come first"),
    ("revuid", true, "take marked names back"),
    ("revphoto", true, ""),
    ("deluid", false, "delete marked names"),
    ("delphoto", false, ""),
    ("addkey", true, "add a subkey"),
    ("addcardkey", true, "add a subkey that a card makes"),
    ("keytocard", true, "move the marked key into a card"),
    ("bkuptocard", true, "put the key of a file into a card"),
    ("addadsk", true, "let a key of somebody else decrypt as well"),
    ("change-usage", true, "change what the marked key is for"),
    ("expire", true, "change when the key or the marked subkeys end"),
    ("revkey", true, "take the key or the marked subkeys back"),
    ("delkey", false, "delete marked subkeys"),
    ("addrevoker", true, "let another key take this one back"),
    ("passwd", true, "change the passphrase"),
    ("password", true, ""),
    ("pref", false, "show what the owner likes, with numbers"),
    ("showpref", false, "show what the owner likes"),
    ("setpref", true, "change what the owner likes"),
    ("updpref", true, ""),
    ("keyserver", true, "set the server where new versions of the key are"),
    ("notation", true, "add a note, or with - in front take one away"),
    ("cross-certify", true, "have subkeys sign for their key"),
    ("backsign", true, ""),
    ("clean", false, "delete what is of no use any more"),
    ("minimize", false, "delete all signatures of others"),
    ("showphoto", false, ""),
    ("toggle", false, ""), ("t", false, ""),
    ("trust", false, "say how far you trust the owner of the key"),
    ("enable", false, "use the key again"),
    ("disable", false, "do not use the key any more"),
];
const HELP: &str = "
uid and key take a number, a key ID, * for all, or 0 for none. With no mark, a word is about all
names, or about the primary key. Nothing changes in the keyring before save.
";
