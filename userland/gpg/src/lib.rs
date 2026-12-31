//! gpg(1): encrypt, sign, and check, keep public and private keys, and turn armor into bytes and
//! back. Written from the manual page, the RFCs, and what the program of Debian prints. It uses a
//! private key without a passphrase itself, and asks the agent for the others. It speaks with key
//! servers itself. What needs a card is refused by name.
#![forbid(unsafe_code)]

mod agent;
mod ask;
mod card;
mod certify;
mod change;
mod delete;
mod edit;
mod encrypt;
mod export;
mod filter;
mod generate;
mod home;
mod import;
mod ldap;
mod list;
mod misc;
mod net;
mod options;
mod owner;
mod packets;
mod pass;
mod people;
mod read;
mod rework;
mod servers;
mod signing;
mod unlock;
mod vouch;

use agent::Link;
use bu_pgp::{
    keyblock::Rules,
    ring::Rings,
    say::{shown, Console, Failure, Result},
    store::Store,
    trust::Trust,
    verify::Checker,
};
use bu_secret::Secret;
use bu_sys::shell::{set_limit, Limit};
use import::Taking;
use net::Net;
use options::Settings;
use std::{cell::RefCell, ffi::OsString, process::ExitCode, rc::Rc};

/// Where the program speaks with its user.
struct Desk {
    con: Console,
    set: Settings,
    /// Where the answers to questions come from, once there was one.
    answers: RefCell<Option<Box<dyn std::io::Read + Send>>>,
    /// Who asks others, once there was a question.
    net: RefCell<Option<Rc<Net>>>,
}
/// What the program has at hand while it runs.
struct Gpg {
    desk: Rc<Desk>,
    link: Rc<Link>,
    rules: Rules,
    rings: Rings,
    /// The keyring that takes new keys, by its place.
    takes: Option<usize>,
    trust: RefCell<Trust>,
    /// The private keys, and the passphrases that opened some of them in this run.
    store: Store,
    words: RefCell<Vec<Secret>>,
    taking: Taking,
}
impl std::ops::Deref for Gpg {
    type Target = Desk;
    fn deref(&self) -> &Desk {
        &self.desk
    }
}
/// The code of a failure that was told already, and that ends the program at once.
const STOPPED: u32 = u32::MAX - 1;
/// Tell why the program cannot go on.
fn stop(con: &Console, text: impl std::fmt::Display) -> Failure {
    con.log(text);
    Failure::new("", STOPPED)
}

pub fn main(args: std::env::ArgsOs) -> ExitCode {
    // A core file would have the passphrases and the private keys in it.
    let _ = set_limit(Limit::Core, [Some(0); 2]);
    let con = Console::new("gpg");
    let (set, operands) = match options::read(args.skip(1), &con) {
        Ok(own) => own,
        Err(why) => {
            if why == options::CONFLICT {
                con.log(why);
                con.status("FAILURE gpg-exit 33554433");
                return ExitCode::from(2);
            }
            con.status("FAILURE option-parser 33554433");
            // An empty one was told already.
            if !why.is_empty() {
                con.log(why);
            }
            return ExitCode::from(2);
        }
    };
    if let Some(why) = set.wrong {
        con.log(why);
        con.status("FAILURE option-postprocessing 33554433");
        return ExitCode::from(2);
    }
    if set.about(&con) {
        return ExitCode::from(con.code());
    }
    ExitCode::from(run(con, set, &operands))
}
fn run(con: Console, mut set: Settings, operands: &[OsString]) -> u8 {
    for own in operands
        .iter()
        .filter(|own| own.as_encoded_bytes().starts_with(b"--"))
    {
        let own = shown(own.as_encoded_bytes());
        con.log(format_args!("Note: '{own}' is not considered an option"));
    }
    let mut rules = Rules::new(true);
    rules.any_time = set.any_time;
    rules.crossed = set.crossed;
    rules.weak_vouchers = set.weak_vouchers;
    rules.known.clone_from(&set.known);
    if set.any_digest {
        rules.weak.clear();
    }
    rules.weak.extend(&set.weak);
    let (rings, mut trust, takes) = match home::open(&con, &set) {
        Ok(own) => own,
        Err(_) => return 2,
    };
    trust.look_for_foreign(&rings, &rules);
    let store = Store::new(&set.home);
    set.imports.only_show |= set.command == "show-keys";
    let desk = Rc::new(Desk {
        con,
        set,
        answers: RefCell::new(None),
        net: RefCell::new(None),
    });
    let mut gpg = Gpg {
        link: Rc::new(Link::new(desk.clone())),
        taking: Taking::all(&desk.set.imports),
        desk,
        rules,
        rings,
        takes,
        trust: RefCell::new(trust),
        store,
        words: RefCell::new(Vec::new()),
    };
    let done = gpg.command(operands);
    gpg.con.flush();
    // How the command itself failed is told in the place of the way the program ended.
    let mut told = false;
    if let Err(e) = done {
        if e.code == STOPPED {
            return 2;
        }
        gpg.con.set_failed();
        if let Some((word, text)) = gpg.about(operands) {
            let log = || gpg.con.log(format_args!("{text}: {}", e.text));
            let first = word == "verify";
            if first {
                log();
            }
            if !word.is_empty() {
                gpg.con.status(format!("FAILURE {word} {}", e.code));
                told = true;
            }
            if !first {
                log();
            }
        } else if !e.text.is_empty() {
            gpg.con.log(e.text);
        }
    }
    let code = gpg.con.code();
    if code != 0 && !told {
        gpg.con.status("FAILURE gpg-exit 33554433");
    }
    code
}

impl Gpg {
    /// What a command calls its failure: the word for a script, and the text for a person.
    fn about(&self, operands: &[OsString]) -> Option<(&'static str, String)> {
        let name = operands.first().map(|own| shown(own.as_encoded_bytes()));
        let name = name.filter(|own| own != "-");
        let name = name.unwrap_or_else(|| "[stdin]".into());
        let (word, text) = match self.set.command {
            "verify" if self.set.many => ("verify", "verify files failed"),
            "verify" => ("verify", "verify signatures failed"),
            "decrypt" => ("decrypt", "decrypt_message failed"),
            "" => ("", "processing message failed"),
            "list-packets" => ("", "processing message failed"),
            "dearmor" => ("", "dearmoring failed"),
            "enarmor" => ("", "enarmoring failed"),
            "export" | "export-secret-keys" | "export-secret-subkeys" => ("", "key export failed"),
            "symmetric" => ("symencrypt", "symmetric encryption"),
            "encrypt" | "encrypt-symmetric" => ("encrypt", "encryption"),
            "store" => ("store", "storing"),
            "sign" => ("sign", "signing failed"),
            "clear-sign" => ("sign", "clear-sign"),
            "sign-encrypt" | "sign-encrypt-symmetric" => ("sign-encrypt", "sign+encrypt"),
            "sign-symmetric" => ("sign-symencrypt", "sign+symmetric"),
            "recv-keys" => ("recv-keys", "keyserver receive failed"),
            "send-keys" => ("send-keys", "keyserver send failed"),
            "search-keys" => ("search-keys", "keyserver search failed"),
            "refresh-keys" => ("refresh-keys", "keyserver refresh failed"),
            "fetch-keys" => ("fetch-keys", "key fetch failed"),
            "export-ssh-key" => ("export-ssh-key", "export as ssh key failed"),
            _ => return None,
        };
        // These tell which file it was.
        Some(match self.set.command {
            "symmetric" => (word, format!("{text} of '{name}' failed")),
            "store" => (word, format!("{text} '{name}' failed")),
            own if own.starts_with("encrypt")
                || own.starts_with("sign-")
                || own == "clear-sign" =>
            {
                (word, format!("{name}: {text} failed"))
            }
            _ => (word, text.into()),
        })
    }
    fn command(&mut self, operands: &[OsString]) -> Result<()> {
        match self.set.command {
            "" | "verify" | "decrypt" => self.read(operands),
            "list-packets" => self.list_packets(operands),
            "dearmor" => self.dearmor(operands),
            "enarmor" => self.enarmor(operands),
            "list-keys" | "list-sigs" | "check-sigs" | "list-secret-keys" => self.list(operands),
            "show-keys" | "import" => self.import(operands),
            "recv-keys" => self.receive(operands),
            "send-keys" => self.send(operands),
            "search-keys" => self.search(operands),
            "refresh-keys" => self.refresh(operands),
            "fetch-keys" => self.fetch(operands),
            "locate-keys" | "locate-external-keys" => self.locate(operands),
            "export" | "export-secret-keys" | "export-secret-subkeys" => self.export(operands),
            "export-ssh-key" => self.export_for_ssh(operands),
            "generate-key" | "full-generate-key" => self.generate(operands),
            "quick-generate-key" => self.quick_generate(operands),
            "quick-add-key" => self.quick_add_key(operands),
            "generate-designated-revocation" => self.revocation_for(operands),
            "export-secret-ssh-key" => self.export_private_for_ssh(operands),
            "quick-add-adsk" => self.quick_share(operands),
            "quick-add-uid" => self.quick_add_name(operands),
            "quick-set-primary-uid" => self.quick_first_name(operands),
            "quick-revoke-uid" => self.quick_end_name(operands),
            "quick-set-expire" => self.quick_expire(operands),
            "quick-update-pref" => self.quick_likes(operands),
            "quick-sign-key" | "quick-lsign-key" => self.quick_vouch(operands),
            "sign-key" | "lsign-key" => self.vouch_for(operands),
            "quick-revoke-sig" => self.quick_take_back(operands),
            "change-passphrase" => self.change_passphrase(operands),
            "generate-revocation" => self.revocation_of(operands),
            "symmetric" | "sign-symmetric" => self.symmetric(operands),
            "encrypt" | "encrypt-symmetric" | "sign-encrypt" | "sign-encrypt-symmetric" => {
                self.encrypt(operands)
            }
            "sign" | "store" => self.sign(operands),
            "clear-sign" => self.clear_sign(operands),
            "delete-keys" | "delete-secret-keys" | "delete-secret-and-public-keys" => {
                self.delete(operands)
            }
            "import-ownertrust" => self.import_owners(operands),
            "export-ownertrust" => self.export_owners(),
            "check-trustdb" | "update-trustdb" => self.check_trust(),
            "list-trustdb" => self.list_trust(),
            "fix-trustdb" => {
                self.how_to_repair();
                Ok(())
            }
            // Nothing here keeps such a cache.
            "rebuild-keydb-caches" => Ok(()),
            "list-gcrypt-config" => self.algorithms(),
            "quick-set-ownertrust" => self.quick_owner(operands),
            "edit-key" => self.edit(operands),
            "card-status" => self.card_status(),
            "edit-card" => self.card_edit(operands),
            "change-pin" => self.change_pin(),
            "print-md" => self.print_digest(operands),
            "print-mds" => self.print_digests(operands),
            "gen-random" => self.random(operands),
            "list-config" => self.config(operands),
            own => {
                let text = format!(
                    "--{own} is not here: this gpg makes keys, encrypts, signs, and checks, {}",
                    options::why(own)
                );
                Err(Failure::general()).inspect_err(|_: &Failure| self.con.log(text))
            }
        }
        .map_err(|e| match self.set.command {
            // Told above.
            own if !options::why(own).is_empty() => Failure::new("", e.code),
            _ => e,
        })
    }
    fn checker(&self) -> Checker<'_> {
        Checker {
            con: &self.con,
            rules: &self.rules,
            rings: &self.rings,
            trust: Some(&self.trust),
            renews: self.set.checks_trust,
            shows: self.set.verify,
            signers: self.set.signers.clone(),
            kinds: self.set.kinds.clone(),
            most: self.set.most,
            secrets: Some(self),
            finds: (self.set.key_import || self.set.key_retrieve).then_some(self),
        }
    }
}
