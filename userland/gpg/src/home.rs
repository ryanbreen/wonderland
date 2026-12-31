//! The folder with the keys: which files are in it, and what is made there.
use crate::{options::Settings, stop, Gpg};
use bu_pgp::{
    files,
    ring::{make, Entry, Kind, Ring, Rings, Who},
    say::{shown, Console, Failure, Result},
    store::Form,
    trust::{Model, Trust},
};
use std::{
    ffi::OsStr,
    fs::DirBuilder,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};

fn name(path: &Path) -> String {
    shown(path.as_os_str().as_encoded_bytes())
}
/// Make the usual folder where it is missing. One that was named has to be there.
fn folder(con: &Console, set: &Settings) {
    if set.dry_run || !set.usual_home || set.home.exists() {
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
/// Where a keyring is. The kind of the file may stand in front of its name.
fn ring(name: &OsStr, home: &Path) -> (PathBuf, Kind) {
    let raw = name.as_encoded_bytes();
    let (kind, raw) = match (
        raw.strip_prefix(b"gnupg-ring:"),
        raw.strip_prefix(b"gnupg-kbx:"),
    ) {
        (Some(own), _) => (Kind::Packets, own),
        (_, Some(own)) => (Kind::Box, own),
        _ => (Kind::Box, raw),
    };
    let own: std::ffi::OsString = std::os::unix::ffi::OsStringExt::from_vec(raw.to_vec());
    (files::keyring(&own, home), kind)
}
/// The keyrings and the trust of the owner, and which keyring takes new keys. There is none where
/// the one that should could not be opened: no other one gets them in its place.
pub fn open(con: &Console, set: &Settings) -> Result<(Rings, Trust, Option<usize>)> {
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
        let nowhere = Trust::open(PathBuf::from("/dev/null"), set.usual, wanted)?;
        return Ok((rings, nowhere, None));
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
    paths.extend(set.rings.iter().map(|own| ring(own, &set.home)));
    let first = match &set.primary {
        Some(own) => Some(ring(own, &set.home)),
        None => paths.first().cloned(),
    };
    let first = first.map(|own| own.0);
    let mut takes = None;
    for (at, (path, kind)) in paths.iter().enumerate() {
        // Only the first one is made: another name may be a mistake.
        let is_new = at == 0 && !path.exists();
        if is_new && !set.dry_run && make(path, *kind).is_ok() {
            let kind = if *kind == Kind::Box {
                "keybox"
            } else {
                "keyring"
            };
            con.info(format_args!("{kind} '{}' created", name(path)));
        }
        let ring = match is_new && set.dry_run {
            true => Ok(Ring::nowhere(path, *kind)),
            false => Ring::open(path),
        };
        match ring {
            Ok(ring) => {
                // Two names can stand for one file.
                let same = rings.0.iter().position(|own| own.is(&ring));
                let at = same.unwrap_or(rings.0.len());
                if same.is_none() {
                    rings.0.push(ring);
                }
                if first.as_ref() == Some(path) {
                    takes = Some(at);
                }
            }
            Err(e) => {
                let why = bu_diag::file_error(&e);
                con.error(format_args!("keyblock resource '{}': {why}", name(path)));
            }
        }
    }
    let mut trust = Trust::open(trust.clone(), set.usual, wanted).map_err(|e| {
        let text = format!("Fatal: can't open '{}': {}", name(&trust), e.text);
        stop(con, text)
    })?;
    trust.model = set.model.unwrap_or(Model::Pgp);
    trust.writes = !set.dry_run;
    for (at, own) in set.trusted.iter().enumerate() {
        let always = at < set.always_trusted;
        let who = Who::read(own.as_encoded_bytes());
        let found = who.ok().and_then(|own| rings.find(&own));
        match found {
            Some((block, _)) if trust.add_mine(&block.primary.fingerprint, always) => {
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
    Ok((rings, trust, takes))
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
            if !(self.set.home.is_dir() || self.set.dry_run && self.set.usual_home) {
                let own = name(&self.set.home);
                let text = format!("Fatal: {own}: directory does not exist!");
                return Err(stop(&self.con, text));
            }
        }
        let path = trust.path.clone();
        trust.make(&self.con).map_err(|e| {
            let text = format!("Fatal: can't create '{}': {}", name(&path), e.text);
            stop(&self.con, text)
        })
    }
    /// Whether the private part of a key is here, or in an agent that runs already.
    pub fn has(&self, key: &bu_pgp::key::PublicKey) -> bool {
        self.store.has(key) || self.link.has(key)
    }
    /// Which card has the private part of a key, by its serial number.
    pub fn card_of(&self, key: &bu_pgp::key::PublicKey) -> Option<Vec<u8>> {
        match self.store.read(key) {
            Ok(Some(kept)) => match kept.form {
                Form::Card(own) => Some(own.serial),
                _ => None,
            },
            Ok(None) if self.link.has(key) => self.link.card_of(key),
            _ => None,
        }
    }
    /// Whether there is a private key for any part of a key.
    pub fn has_private(&self, block: &bu_pgp::keyblock::Keyblock) -> bool {
        block.keys().any(|own| self.has(own))
    }
    /// All keyrings for this run alone, with the keys that are in them now. What stands in the way
    /// of one is told by whoever has something to change in it.
    pub fn lock_all(&mut self) -> Vec<Option<Failure>> {
        let rings = &mut self.rings.0;
        let path = |own: &Ring| std::fs::canonicalize(&own.path).ok();
        // Two programs that take them in the same order never wait for each other.
        let mut order: Vec<usize> = (0..rings.len()).collect();
        order.sort_by_cached_key(|at| path(&rings[*at]));
        let mut faults = vec![None; rings.len()];
        for at in order {
            faults[at] = rings[at].lock().err();
        }
        faults
    }
    pub fn unlock_all(&mut self) {
        self.rings.0.iter_mut().for_each(Ring::unlock);
    }
    /// Where a key is, by its keyring and its place in it.
    pub fn place_of(&self, print: &[u8]) -> Option<(usize, usize)> {
        let is_it =
            |own: &Entry| matches!(own, Entry::Key(own) if own.block.primary.fingerprint == print);
        let mut rings = self.rings.0.iter().enumerate();
        rings.find_map(|(at, own)| Some((at, own.entries.iter().position(is_it)?)))
    }
}
