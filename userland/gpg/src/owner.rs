//! How far the owner of the home folder trusts the owners of keys: --import-ownertrust,
//! --export-ownertrust, --check-trustdb, and --quick-set-ownertrust.
use crate::Gpg;
use bu_pgp::{
    files,
    say::{day, now, shown, unhex, Failure, Result},
    trust::level,
};
use std::{
    ffi::{OsStr, OsString},
    io::Read,
};

impl Gpg {
    /// Give a key a new ownertrust, and find out later what follows from it.
    pub fn trust_owner(&self, print: &[u8], owner: u8) -> Result<()> {
        self.need_trust()?;
        let done = self.trust.borrow_mut().set_owner(print, owner);
        done.map_err(|e| {
            let path = self.trust.borrow().path.clone();
            let path = shown(path.as_os_str().as_encoded_bytes());
            self.dies(format_args!("Fatal: can't write '{path}': {}", e.text))
        })
    }
    pub fn import_owners(&self, operands: &[OsString]) -> Result<()> {
        if operands.len() > 1 {
            self.con
                .plain("usage: gpg [options] --import-ownertrust [file]");
            return Err(Failure::new("", crate::STOPPED));
        }
        let hyphen = OsString::from("-");
        let name = operands.first().unwrap_or(&hyphen);
        let bare = name == "-";
        let shown = if bare {
            "[stdin]".into()
        } else {
            shown(name.as_encoded_bytes())
        };
        self.need_trust()?;
        let mut raw = Vec::new();
        let read = files::input(OsStr::new(name), self.set.special);
        let read = read.and_then(|mut from| Ok(from.read_to_end(&mut raw)?));
        if let Err(e) = read {
            self.con
                .error(format_args!("can't open '{shown}': {}", e.text));
            return Ok(());
        }
        for line in raw.split(|b| *b == b'\n').map(<[u8]>::trim_ascii) {
            if line.is_empty() || line[0] == b'#' {
                continue;
            }
            let bad = |why: &str| self.con.error(format_args!("error in '{shown}': {why}"));
            let Some(at) = line.iter().position(|b| *b == b':') else {
                bad("colon missing");
                continue;
            };
            let print = unhex(&line[..at]).filter(|own| matches!(own.len(), 16 | 20 | 32));
            let Some(print) = print else {
                bad("invalid fingerprint");
                continue;
            };
            let value = line[at + 1..]
                .split(|b| *b == b':')
                .next()
                .unwrap_or_default();
            let value = std::str::from_utf8(value)
                .ok()
                .and_then(|own| own.parse::<u8>().ok());
            let Some(value) = value else {
                bad("no ownertrust value");
                continue;
            };
            if value == 0 {
                continue;
            }
            let old = self.trust.borrow().given(&print);
            if old == Some(value) {
                continue;
            }
            self.con.info(match old {
                Some(0) => format!("setting ownertrust to {value}"),
                Some(old) => format!("changing ownertrust from {old} to {value}"),
                None => format!("inserting ownertrust of {value}"),
            });
            self.trust_owner(&print, value)?;
        }
        Ok(())
    }
    pub fn export_owners(&self) -> Result<()> {
        let trust = self.trust.borrow();
        if !trust.is_there {
            let path = shown(trust.path.as_os_str().as_encoded_bytes());
            let text = format!("Fatal: can't open '{path}': No such file or directory");
            return Err(self.dies(text));
        }
        let made = self.con.long_time(now());
        self.con
            .line(format!("# List of assigned trustvalues, created {made}"));
        self.con
            .line("# (Use \"gpg --import-ownertrust\" to restore them)");
        for (print, owner) in trust.owners() {
            self.con
                .line(format!("{}:{owner}:", bu_pgp::say::hex(print)));
        }
        Ok(())
    }
    /// Find out again which names can be believed.
    pub fn check_trust(&self) -> Result<()> {
        let was_there = self.trust.borrow().is_there;
        self.need_trust()?;
        let mut trust = self.trust.borrow_mut();
        let updates = self.set.command == "update-trustdb";
        if !updates && !self.set.yes && !trust.is_stale(self.rules.now) {
            if trust.next != 0 {
                let text = format!("next trustdb check due at {}", day(trust.next.into()));
                self.con.info(text);
                return Ok(());
            }
            if !was_there {
                self.con.info("no need for a trustdb check");
                return Ok(());
            }
        }
        trust.check(&self.rings, &self.rules, &self.con)
    }
    pub fn quick_owner(&self, operands: &[OsString]) -> Result<()> {
        let [name, value] = operands else {
            self.con
                .plain("usage: gpg [options] --quick-set-ownertrust USER-ID VALUE");
            return Err(Failure::new("", crate::STOPPED));
        };
        let who = self.who(name)?;
        let Some((block, _)) = self.rings.find(&who) else {
            let name = shown(name.as_encoded_bytes());
            self.con
                .error(format_args!("key \"{name}\" not found: No public key"));
            return Ok(());
        };
        let print = &block.primary.fingerprint;
        let old = self.trust.borrow().given(print).unwrap_or(0);
        let own = match value.to_str().map(str::to_ascii_lowercase).as_deref() {
            Some("ultimate") => level::ULTIMATE,
            Some("full") => level::FULL,
            Some("marginal") => level::MARGINAL,
            Some("never") => level::NEVER,
            Some("undefined") => level::UNDEFINED,
            Some("disable") => old | 0x80,
            Some("enable") => old & 0x7f,
            _ => {
                let value = shown(value.as_encoded_bytes());
                self.con.error(format_args!(
                    "setting the ownertrust to '{value}' failed: Invalid argument"
                ));
                return Ok(());
            }
        };
        match own == old {
            true => Ok(()),
            false => self.trust_owner(print, own),
        }
    }
}
