//! --edit-key, as far as it goes without a private key: look at a key, and say how far one trusts
//! its owner.
use crate::{list::main_first, Gpg};
use bu_pgp::{
    keyblock::{grouped, Keyblock, AUTHENTICATES, CERTIFIES, ENCRYPTS, SIGNS},
    say::{day, hex, shown, Failure, Result},
    trust::{level, word},
};
use std::ffi::OsString;

const HELP: &str = "\
quit      leave this menu, which save does as well
help      show this help
list      show the key again
fpr       show the fingerprint
grip      show the keygrips
trust     say how far you trust the owner of the key
enable    use the key again
disable   do not use the key any more

What changes the key itself needs its private part, which is not here yet.
";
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

impl Gpg {
    /// Something for the person alone, whom a script does not have.
    pub fn person(&self, text: impl std::fmt::Display) {
        if !(self.set.no_tty && self.set.commands.is_some()) {
            self.con.plain(text);
        }
    }
    fn picture(&self, block: &Keyblock) {
        let state = self.state(block);
        let first = main_first(block, &state);
        let (block, state) = first
            .as_ref()
            .map_or((block, &state), |own| (&own.0, &own.1));
        let trust = self.trust.borrow();
        let now = self.rules.now;
        let head = |name: &str, key: &bu_pgp::key::PublicKey, own: &bu_pgp::keyblock::KeyState| {
            let made = day(key.created.into());
            let end = match (&own.revoked, own.expires) {
                (Some(back), _) => format!("revoked: {}", day(back.created.into())),
                (_, Some(end)) if end <= now => format!("expired: {}", day(end)),
                (_, Some(end)) => format!("expires: {}", day(end)),
                _ => "expires: never     ".into(),
            };
            let all = [
                (SIGNS, 'S'),
                (CERTIFIES, 'C'),
                (ENCRYPTS, 'E'),
                (AUTHENTICATES, 'A'),
            ];
            let usage: String = all
                .iter()
                .filter(|one| own.usage & one.0 != 0)
                .map(|one| one.1)
                .collect();
            self.person(format_args!("{name}  {}/{}", key.kind(), key.long_id()));
            self.person(format_args!(
                "     created: {made}  {end}  usage: {usage:<4}"
            ));
        };
        self.person("");
        head("pub", &block.primary, &state.primary);
        let owner = trust.owner(&block.primary.fingerprint);
        let valid = match trust.key(block, state) {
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
        for (own, state) in block.subkeys.iter().zip(&state.subkeys) {
            head("sub", &own.key, state);
        }
        for (at, user) in block.users.iter().enumerate() {
            let own = &state.users[at];
            let told = match () {
                () if own.revoked.is_some() || state.primary.revoked.is_some() => "revoked",
                () if own.expired || state.primary.is_expired(now) => "expired",
                () => word(trust.name(block, at)),
            };
            let main = if state.main == Some(at) { '.' } else { ' ' };
            let name = shown(&user.told());
            self.person(format_args!("[{told:>8}] ({}){main} {name}", at + 1));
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
        self.need_trust()?;
        self.checker().renew();
        self.checker().look(block, 0);
        self.picture(block);
        let mut given = operands[1..].iter();
        loop {
            let line = match given.next() {
                Some(own) => Some(own.clone()),
                // A script that asks for one change does not wait for more of them.
                None if self.con.batch.get() && self.set.commands.is_none() => return Ok(()),
                None => self.ask("GET_LINE", "keyedit.prompt", "gpg> ")?,
            };
            let Some(line) = line else { return Ok(()) };
            let line = line.to_string_lossy().to_ascii_lowercase();
            match line.split_whitespace().next().unwrap_or("") {
                "" | "list" | "l" => self.picture(block),
                "quit" | "q" | "save" => return Ok(()),
                "help" | "?" => self.person(HELP),
                "fpr" => {
                    let own = grouped(&block.primary.fingerprint);
                    self.person(format_args!(" Primary key fingerprint: {own}\n"));
                }
                "grip" => {
                    for own in block.keys() {
                        let grip = own.keygrip().map(|own| hex(&own)).unwrap_or_default();
                        self.person(format_args!("{}: Keygrip = {grip}", own.long_id()));
                    }
                    self.person("");
                }
                "trust" => {
                    if self.decide(block)? {
                        self.picture(block);
                        self.person("What follows from this for other keys is found out when the program runs again.\n");
                    }
                }
                own @ ("enable" | "disable") => {
                    let print = &block.primary.fingerprint;
                    let old = self.trust.borrow().given(print).unwrap_or(0);
                    let new = if own == "enable" {
                        old & 0x7f
                    } else {
                        old | 0x80
                    };
                    if new != old {
                        self.trust_owner(print, new)?;
                    }
                }
                own if CHANGES.contains(&own) => {
                    self.con.error(format_args!(
                        "'{own}' is not here: it needs a private key, and this gpg has none yet"
                    ));
                    if self.con.batch.get() || !given.as_slice().is_empty() {
                        return Ok(());
                    }
                }
                _ => {
                    self.con.log("Invalid command  (try \"help\")");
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
                return Err(Failure::new("", crate::STOPPED));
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
/// What another gpg does with a key of one's own.
const CHANGES: &[&str] = &[
    "uid",
    "key",
    "check",
    "sign",
    "lsign",
    "tsign",
    "nrsign",
    "adduid",
    "addphoto",
    "deluid",
    "delkey",
    "delsig",
    "addkey",
    "addcardkey",
    "keytocard",
    "bkuptocard",
    "addrevoker",
    "revkey",
    "revuid",
    "revsig",
    "expire",
    "primary",
    "pref",
    "showpref",
    "setpref",
    "keyserver",
    "notation",
    "passwd",
    "toggle",
    "clean",
    "minimize",
    "cross-certify",
    "showphoto",
    "backsign",
    "change-usage",
];
