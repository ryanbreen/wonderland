//! The folder with the keys: which files are in it, and what is made there.
use crate::{options::Settings, stop, Gpg};
use bu_pgp::{
    files,
    ring::{make, Kind, Ring, Rings, Who},
    say::{shown, Console, Result},
    trust::{Model, Trust},
};
use std::{
    fs::DirBuilder,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};

fn name(path: &Path) -> String {
    shown(path.as_os_str().as_encoded_bytes())
}
/// Make the usual folder where it is missing. One that was named has to be there.
fn folder(con: &Console, set: &Settings) {
    if !set.usual_home || set.home.exists() {
        return;
    }
    if DirBuilder::new().mode(0o700).create(&set.home).is_ok() {
        con.info(format_args!("directory '{}' created", name(&set.home)));
    }
}
/// Tell where others could change what this program believes.
fn warn(con: &Console, set: &Settings) {
    let Ok(own) = std::fs::metadata(&set.home) else {
        return;
    };
    let what = match () {
        () if set.no_warning => return,
        () if own.uid() != bu_sys::user_ids().1 => "unsafe ownership",
        () if own.mode() & 0o77 != 0 => "unsafe permissions",
        () => return,
    };
    let own = name(&set.home);
    con.log(format_args!("WARNING: {what} on homedir '{own}'"));
}
/// The keyrings and the trust of the owner.
pub fn open(con: &Console, set: &Settings) -> Result<(Rings, Trust)> {
    warn(con, set);
    let trust = match &set.trust_file {
        Some(own) => files::keyring(own, &set.home),
        None => set.home.join("trustdb.gpg"),
    };
    let wanted = [set.marginals, set.completes, set.depth];
    let mut rings = Rings::default();
    if matches!(
        set.command,
        "dearmor" | "enarmor" | "list-config" | "gen-random"
    ) {
        let nowhere = Trust::open(PathBuf::from("/dev/null"), wanted)?;
        return Ok((rings, nowhere));
    }
    let mut paths = Vec::new();
    if !set.no_default && !set.no_rings {
        folder(con, set);
        let [new, old] = ["pubring.kbx", "pubring.gpg"].map(|own| set.home.join(own));
        let is_old = !new.exists() && old.exists();
        paths.push(if is_old {
            (old, Kind::Packets)
        } else {
            (new, Kind::Box)
        });
    }
    for own in &set.rings {
        // The kind of the file may stand in front of its name.
        let raw = own.as_encoded_bytes();
        let (kind, raw) = match (
            raw.strip_prefix(b"gnupg-ring:"),
            raw.strip_prefix(b"gnupg-kbx:"),
        ) {
            (Some(own), _) => (Kind::Packets, own),
            (_, Some(own)) => (Kind::Box, own),
            _ => (Kind::Box, raw),
        };
        let own: std::ffi::OsString = std::os::unix::ffi::OsStringExt::from_vec(raw.to_vec());
        paths.push((files::keyring(&own, &set.home), kind));
    }
    for (at, (path, kind)) in paths.iter().enumerate() {
        // Only the first one is made: another name may be a mistake.
        if at == 0 && !path.exists() && make(path, *kind).is_ok() {
            let kind = if *kind == Kind::Box {
                "keybox"
            } else {
                "keyring"
            };
            con.info(format_args!("{kind} '{}' created", name(path)));
        }
        if rings.0.iter().any(|own| own.path == *path) {
            continue;
        }
        match Ring::open(path) {
            Ok(own) => rings.0.push(own),
            Err(e) => {
                let why = bu_diag::file_error(&e);
                con.error(format_args!("keyblock resource '{}': {why}", name(path)));
            }
        }
    }
    let mut trust = Trust::open(trust.clone(), wanted).map_err(|e| {
        let text = format!("Fatal: can't open '{}': {}", name(&trust), e.text);
        stop(con, text)
    })?;
    trust.model = set.model.unwrap_or(Model::Pgp);
    for own in &set.trusted {
        let who = Who::read(own.as_encoded_bytes());
        let found = who.ok().and_then(|own| rings.find(&own));
        match found {
            Some((block, _)) if trust.add_mine(&block.primary.fingerprint) => {
                let id = block.primary.long_id();
                con.info(format_args!("key {id} marked as ultimately trusted"));
            }
            Some(_) => {}
            None => {
                let own = shown(own.as_encoded_bytes());
                con.log(format_args!(
                    "key {own}: no public key for trusted key - skipped"
                ));
            }
        }
    }
    Ok((rings, trust))
}

impl Gpg {
    /// The file with the trust, made where it is missing.
    pub fn need_trust(&self) -> Result<()> {
        let mut trust = self.trust.borrow_mut();
        if trust.is_there {
            return Ok(());
        }
        if self.set.trust_file.is_none() {
            folder(&self.con, &self.set);
            if !self.set.home.is_dir() {
                let own = name(&self.set.home);
                let text = format!("Fatal: {own}: directory does not exist!");
                return Err(stop(&self.con, text));
            }
        }
        let path = trust.path.clone();
        trust.make(&self.con).map_err(|e| {
            let text = format!("Fatal: can't create '{}': {}", name(&path), e.text);
            stop(&self.con, text)
        })?;
        // A key of one's own is news to a file that was just made.
        if !trust.mine.is_empty() {
            trust.next = 1;
        }
        Ok(())
    }
    /// The keyring that takes new keys, by its place.
    pub fn new_keys_go(&self) -> Option<usize> {
        let rings = &self.rings.0;
        let named = self.set.primary.as_ref().and_then(|own| {
            let path = files::keyring(own, &self.set.home);
            rings.iter().position(|own| own.path == path)
        });
        named.or((!rings.is_empty()).then_some(0))
    }
}
