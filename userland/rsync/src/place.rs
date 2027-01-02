//! The folder that the receiver writes in: what is there, and how it is changed.
use crate::{
    debug::tell,
    attrs::{self, Look},
    fake,
    files::{Extra, File},
    info,
    options::Options,
    report::item,
    say::{Full, Quit, Say, Shown},
    source::absolute,
    tree::{path, Tree},
};
use bu_rsync::{
    attrs::{Acl, SHORT_VALUE},
    list,
};
use bu_sys::{server::close_checked, Entry};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fs,
    io::{self, ErrorKind},
    os::{fd::AsRawFd, unix::fs::PermissionsExt},
    sync::{Arc, Mutex},
};

/// The time of access stays as it is.
const OMIT: (i64, i64) = (0, 0x3fff_fffe);
/// The name of a new file is this long behind the point and the name.
pub const RANDOM: usize = 6;
const LONGEST: usize = 255;

/// A file for the calls that take a path. It keeps the folder open, as the number of a closed one could soon
/// stand for another.
pub struct Held {
    at: attrs::At,
    _dir: Arc<fs::File>,
}
impl std::ops::Deref for Held {
    type Target = attrs::At;
    fn deref(&self) -> &attrs::At {
        &self.at
    }
}
/// A long value that another file can have too. The sender gives it only once.
#[derive(Clone)]
enum Known {
    Value(Vec<u8>),
    /// The file that has it now, and the name of the attribute.
    At(Vec<u8>, Vec<u8>),
}
type Cleared = HashMap<Vec<u8>, HashSet<Vec<u8>>>;
/// The groups that this user is in, or `None` if it does not matter.
fn groups() -> Vec<u32> {
    let mut all = bu_sys::privilege::groups().unwrap_or_default();
    all.push(bu_sys::effective_gid());
    all
}

pub struct Place<'a> {
    pub o: &'a Options,
    pub say: &'a Say,
    pub tree: Tree,
    pub role: &'static str,
    /// This user may set owners, and make devices.
    pub root: bool,
    groups: Vec<u32>,
    umask: u32,
    /// The bits that a new file does not get, and the folder for which that holds.
    denied: (Option<Vec<u8>>, u32),
    /// The only file gets the name that the user gave it.
    pub single: Option<Vec<u8>>,
    /// The folder of a backup that was made last.
    backups: Vec<Vec<u8>>,
    /// The top folder was made by this run.
    pub made: bool,
    /// The long values of extended attributes that came, by their sums. The other thread has the same.
    known: Arc<Mutex<HashMap<Vec<u8>, Known>>>,
    /// The sets and the numbers of those that the sender was asked for. It is asked only once for each.
    asked: HashSet<(usize, usize)>,
    /// The new file that `set` works on, if it is open. That is quicker than by its name.
    pub open: Option<fs::File>,
    /// Something that was asked for could not be given to a file since this was reset. Its source stays then.
    pub lacking: bool,
    /// Where files wait until the end, by their names here. The other thread has the same.
    waiting: Arc<Mutex<HashMap<Vec<u8>, Vec<u8>>>>,
    /// What may go once something new is there for it, by its name, each with all that is in it. The other
    /// thread has the same.
    cleared: Arc<Mutex<Cleared>>,
    /// For the names of temporary files.
    random: Vec<u8>,
}
impl<'a> Place<'a> {
    pub fn new(o: &'a Options, say: &'a Say, mut tree: Tree, role: &'static str, single: Option<Vec<u8>>) -> Self {
        let root = !o.fake_super && o.super_user.unwrap_or(bu_sys::user_ids().1 == 0);
        let umask = crate::modes::umask();
        let far = o.partial_dir.as_ref().filter(|dir| dir.starts_with(b"/"));
        for dir in o.temp_dir.iter().chain(&o.backup_dir).chain(far) {
            tree.also(dir, false);
        }
        for dir in &o.others {
            tree.also(bare(dir), false);
        }
        Self {
            o,
            say,
            tree,
            role,
            root,
            groups: groups(),
            umask,
            denied: (None, 0),
            single,
            backups: Vec::new(),
            made: false,
            known: Arc::default(),
            asked: HashSet::new(),
            open: None,
            lacking: false,
            waiting: Arc::default(),
            cleared: Arc::default(),
            random: Vec::new(),
        }
    }
    /// Whether an option uses NAME, or something below it, for a folder of its own. Nothing else can come there.
    pub fn is_taken(&self, name: &[u8]) -> bool {
        // --partial-dir can be in every folder.
        let partial = self.o.partial_dir.as_deref().filter(|dir| !dir.starts_with(b"/")).is_some_and(|dir| {
            let ends = dir.iter().enumerate().filter(|(_, b)| **b == b'/').map(|(at, _)| at).chain([dir.len()]);
            ends.into_iter().any(|end| name.strip_suffix(&dir[..end]).is_some_and(|above| above.is_empty() || above.ends_with(b"/")))
        });
        partial || self.tree.leads_to_named(name)
    }
    /// Whether the backup of one file could have the name under which another one waits, or a part of it is kept.
    pub fn is_shared(&self) -> bool {
        let folders = self.o.partial_dir.as_deref().filter(|dir| !dir.starts_with(b"/")).zip(self.o.backup_dir.as_deref());
        let Some((partial, Some(way))) = folders.map(|(partial, dir)| (partial, self.tree.way_to(dir))) else { return false };
        // The first one can be in every folder.
        let ends = way.iter().enumerate().filter(|(_, b)| **b == b'/').map(|(at, _)| at + 1);
        ends.chain([0]).map(|at| &way[at..]).filter(|way| !way.is_empty()).any(|way| {
            std::iter::zip(way.split(|b| *b == b'/'), partial.split(|b| *b == b'/')).all(|(a, b)| a == b)
        })
    }
    /// The same for another thread.
    pub fn again(&self, role: &'static str) -> io::Result<Self> {
        Ok(Self {
            o: self.o,
            say: self.say,
            tree: self.tree.again()?,
            role,
            root: self.root,
            groups: self.groups.clone(),
            umask: self.umask,
            denied: (None, 0),
            single: self.single.clone(),
            backups: Vec::new(),
            made: self.made,
            known: self.known.clone(),
            asked: HashSet::new(),
            open: None,
            lacking: false,
            waiting: self.waiting.clone(),
            cleared: self.cleared.clone(),
            random: Vec::new(),
        })
    }
    /// Whether this user may do anything with any file.
    pub fn is_root(&self) -> bool {
        bu_sys::user_ids().1 == 0
    }
    /// The name that a file of the list has here.
    pub fn here<'n>(&self, name: &'n [u8]) -> Cow<'n, [u8]> {
        match &self.single {
            Some(single) => Cow::Owned(single.clone()),
            None => Cow::Borrowed(name),
        }
    }
    pub fn lost(&self, what: &str, name: &[u8], e: &io::Error) {
        self.say.lost(self.role, what, Some(&self.tree.full(name)), e);
    }
    /// The same of a deletion: `delete_file: CALL(NAME) failed: REASON`.
    pub fn stays(&self, call: &str, name: &[u8], e: &io::Error) {
        self.say.failed.store(1, std::sync::atomic::Ordering::Relaxed);
        let (reason, number) = (bu_sys::errno::reason(e), e.raw_os_error().unwrap_or(0));
        let text = format!("rsync: [{}] delete_file: {call}({}) failed: {reason} ({number})\n", self.role, Shown(name));
        self.say.error(text.as_bytes());
    }
    /// The other form of the same: `failed to WHAT on "NAME": REASON`.
    pub fn failed(&self, what: &str, name: &[u8], e: &io::Error) {
        self.say.failed.store(1, std::sync::atomic::Ordering::Relaxed);
        let (reason, number) = (bu_sys::errno::reason(e), e.raw_os_error().unwrap_or(0));
        let name = self.tree.full(name);
        let text = format!("rsync: [{}] {what} {}: {reason} ({number})\n", self.role, Full(&name));
        self.say.error(text.as_bytes());
    }
    /// A path of NAME for the calls that take no open folder.
    pub fn reach(&mut self, name: &[u8]) -> io::Result<Held> {
        let (dir, base) = Tree::split(name);
        let base = if base.is_empty() { b"." } else { base };
        let dir = self.tree.held(dir)?.clone();
        Ok(Held { at: attrs::reach(&dir, base, || self.tree.full(name))?, _dir: dir })
    }

    /// The same for a name that is a folder at the sender. With --keep-dirlinks a link to a folder is as good.
    pub fn look_through(&mut self, name: &[u8]) -> io::Result<Option<Look>> {
        let look = self.look(name)?;
        if !self.o.keep_dirlinks || !look.is_some_and(|look| look.is_link()) {
            return Ok(look);
        }
        let there = crate::trust::look(&self.tree.full(name));
        Ok(there.ok().filter(Look::is_folder).or(look))
    }
    /// What NAME is now. Nothing if there is none.
    pub fn look(&mut self, name: &[u8]) -> io::Result<Option<Look>> {
        let status = match name {
            b"." => self.tree.top().metadata().map(Look::from),
            name => self.tree.status(name).map(Look::from),
        };
        let mut look = match status {
            Ok(look) => look,
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => return Ok(None),
            Err(e) => return Err(e),
        };
        if self.o.fake_super {
            if let Ok(at) = self.reach(name) {
                fake::look(&at, &mut look);
            }
        }
        Ok(Some(look))
    }
    pub fn same_time(&self, time: i64, nanos: u32, look: &Look) -> bool {
        match self.o.window {
            0 => time == look.time,
            n if n < 0 => (time, nanos) == (look.time, look.nanos),
            n => time.saturating_sub(look.time).saturating_abs() <= n,
        }
    }
    /// LOOK as far as the time matters: one that counts as the same stays as it is.
    pub fn near(&self, file: &File, look: &Look) -> Look {
        let same = !(self.o.checksum && file.is_file()) && self.same_time(file.time, file.nanos, look);
        Look { time: if same { file.time } else { look.time }, nanos: if same { file.nanos } else { look.nanos }, ..*look }
    }
    /// Whether this user can give a file to the group.
    fn may_give(&self, gid: u32) -> bool {
        self.root || self.o.fake_super || self.groups.contains(&gid)
    }
    fn keeps_time(&self, file: &File) -> bool {
        self.o.times
            && !(file.is_folder() && self.o.omit_dir_times)
            && !(file.is_link() && self.o.omit_link_times)
    }
    /// The umask, or what the folder around NAME says with a default access list.
    fn denied(&mut self, name: &[u8]) -> u32 {
        let (dir, base) = Tree::split(name);
        if base == b"." || base.is_empty() {
            return self.umask;
        }
        if self.denied.0.as_deref() != Some(dir) {
            let acl = self.reach(dir).and_then(|at| attrs::acl(&at, true)).unwrap_or_default();
            let bits = match (acl.user, acl.mask.or(acl.group), acl.other) {
                (Some(user), Some(group), Some(other)) => {
                    !(u32::from(user) << 6 | u32::from(group) << 3 | u32::from(other)) & 0o777
                }
                _ => self.umask,
            };
            self.denied = (Some(dir.to_vec()), bits);
        }
        self.denied.1
    }
    /// The mode that a file gets. LOOK is what is there already.
    pub fn mode(&mut self, name: &[u8], file: &File, look: Option<&Look>) -> u32 {
        let mode = self.usual_mode(name, file, look);
        if file.is_link() { mode } else { self.o.incoming.of(file.mode & !0o7777 | mode) & 0o7777 }
    }
    fn usual_mode(&mut self, name: &[u8], file: &File, look: Option<&Look>) -> u32 {
        if self.o.perms {
            return file.mode & 0o7777;
        }
        let Some(look) = look else { return file.mode & 0o777 & !self.denied(name) };
        let mode = look.mode & 0o7777;
        if !self.o.executability || !file.is_file() {
            return mode;
        }
        match (file.mode & 0o111, mode & 0o111) {
            (0, _) => mode & !0o111,
            // Whoever may read it may run it.
            (_, 0) => mode | (mode & 0o444) >> 2,
            _ => mode,
        }
    }
    /// The flags of what differs, but for the content.
    pub fn differs(&mut self, name: &[u8], file: &File, extra: &Extra, look: &Look) -> u16 {
        let o = self.o;
        let mut flags = 0_u16;
        let mut also = |yes: bool, bit: u16| flags |= if yes { bit } else { 0 };
        also(file.is_file() && file.size != look.size, item::SIZE);
        also(self.keeps_time(file) && !self.same_time(file.time, file.nanos, look), item::TIME);
        // What a module does to a mode is told only if the client wants the modes to be as they come.
        let mode = if o.perms { self.mode(name, file, Some(look)) } else { self.usual_mode(name, file, Some(look)) };
        also(!file.is_link() && mode != look.mode & 0o7777, item::MODE);
        also(o.owner && (self.root || o.fake_super) && file.uid != look.uid, item::USER);
        also(o.group && self.may_give(file.gid) && file.gid != look.gid, item::GROUP);
        also(o.atimes > 0 && !file.is_folder() && !file.is_link() && extra.atime != look.atime, item::ATIME);
        if o.acls || o.xattrs > 0 {
            if let Ok(at) = self.reach(name) {
                if o.acls && !file.is_link() {
                    let same = |default: bool, wanted: &Option<Arc<Acl>>| {
                        let whole = |mut acl: Acl| {
                            if !default && acl != Default::default() {
                                // The mode says it where the list does not.
                                acl.group.get_or_insert(attrs::bits(file.mode, 3));
                                if !acl.named.is_empty() {
                                    acl.mask = None;
                                }
                            }
                            acl
                        };
                        let own = if o.fake_super { Ok(fake::acl(&at, default)) } else { attrs::acl(&at, default) };
                        own.is_ok_and(|own| whole(own) == whole(wanted.as_deref().cloned().unwrap_or_default()))
                    };
                    also(!same(false, &extra.attrs.access) || file.is_folder() && !same(true, &extra.attrs.default), item::ACL);
                }
                if o.xattrs > 0 {
                    let same = self.same_xattrs(&at, extra);
                    also(!same, item::XATTR);
                    if same && extra.attrs.xattrs.iter().any(|one| one.size > SHORT_VALUE) {
                        // rsync does not ask for these values with a later file then, and does not expect them there in a batch.
                        self.wanted_values((1..=extra.attrs.xattrs.len()).collect(), extra);
                        let mut known = crate::link::lock(&self.known);
                        for one in extra.attrs.xattrs.iter().filter(|one| one.size > SHORT_VALUE) {
                            known.entry(one.value.clone()).or_insert_with(|| Known::At(name.to_vec(), one.name.clone()));
                        }
                    }
                }
            }
        }
        flags
    }
    fn own_xattrs(&self, at: &attrs::At) -> Vec<(Vec<u8>, Vec<u8>)> {
        let takes = |name: &[u8]| self.o.rules.attribute(crate::rules::Side::Receiver, name) != Some(false);
        attrs::xattrs(at, self.o.xattrs > 1, takes).unwrap_or_default()
    }
    fn same_xattrs(&self, at: &attrs::At, extra: &Extra) -> bool {
        let own = self.own_xattrs(at);
        own.len() == extra.attrs.xattrs.len()
            && std::iter::zip(&own, extra.attrs.xattrs.iter()).all(|((name, value), wanted)| {
                *name == wanted.name && value.len() == wanted.size && is_value(value, wanted)
            })
    }
    /// Those of the long values with the numbers LACKS that were not asked for yet with the same set of attributes.
    pub fn wanted_values(&mut self, mut lacks: Vec<usize>, extra: &Extra) -> Vec<usize> {
        let set = extra.attrs.xattrs.as_ptr().addr();
        lacks.retain(|n| self.asked.insert((set, *n)));
        lacks
    }
    /// The file at PATH in another folder has long values that the sender will not send.
    pub fn remember(&mut self, path: &[u8], extra: &Extra) {
        let Ok(at) = self.reach(path) else { return };
        let own = self.own_xattrs(&at);
        let mut known = crate::link::lock(&self.known);
        for wanted in extra.attrs.xattrs.iter().filter(|wanted| wanted.size > SHORT_VALUE) {
            if own.iter().any(|(name, value)| *name == wanted.name && is_value(value, wanted)) {
                known.insert(wanted.value.clone(), Known::At(path.to_vec(), wanted.name.clone()));
            }
        }
    }
    /// The file that takes the place of the one that is not at NAME, in the first other folder that has one.
    pub fn found_elsewhere(&mut self, name: &[u8]) -> Option<Look> {
        (0..self.o.others.len()).find_map(|n| {
            let path = self.elsewhere(n, name);
            self.look(&path).ok().flatten().filter(Look::is_file)
        })
    }
    /// Values came from the sender. What is not the value that the list tells of counts as not there.
    pub fn learn(&self, extra: &Extra, values: Vec<(usize, Vec<u8>)>) {
        let mut known = crate::link::lock(&self.known);
        for (n, value) in values {
            let one = n.checked_sub(1).and_then(|n| extra.attrs.xattrs.get(n));
            if let Some(one) = one.filter(|one| one.size > SHORT_VALUE && value.len() == one.size && is_value(&value, one)) {
                known.insert(one.value.clone(), Known::Value(value));
            }
        }
    }
    /// NAME has got its attributes, so that its values are in the file and need no memory. Gives how much they had.
    pub fn unload(&mut self, name: &[u8], extra: &Extra) -> u64 {
        let here = self.here(name);
        let mut gone = 0;
        for one in extra.attrs.xattrs.iter().filter(|one| one.size > SHORT_VALUE) {
            let at = Known::At(here.to_vec(), one.name.clone());
            let has = self.value(&at).is_some_and(|value| is_value(&value, one));
            let mut known = crate::link::lock(&self.known);
            if let Some(Known::Value(value)) = known.get(&one.value).filter(|_| has) {
                gone += value.len() as u64;
                known.insert(one.value.clone(), at);
            }
        }
        gone
    }
    /// The value itself. A file that waits has it in the place where it does so.
    fn value(&mut self, known: &Known) -> Option<Vec<u8>> {
        match known {
            Known::Value(value) => Some(value.clone()),
            Known::At(name, attribute) => {
                let name = self.waiting(name).unwrap_or_else(|| name.clone());
                self.reach(&name).and_then(|at| attrs::xattr(&at, attribute)).ok()
            }
        }
    }
    /// The numbers of the long values that the file at NAME does not have.
    pub fn lacks(&mut self, name: Option<&[u8]>, extra: &Extra) -> Vec<usize> {
        let own = name.and_then(|name| self.reach(name).ok()).map(|at| self.own_xattrs(&at)).unwrap_or_default();
        let has = |wanted: &bu_rsync::attrs::Xattr| own.iter().any(|(name, value)| *name == wanted.name && is_value(value, wanted));
        let all = extra.attrs.xattrs.iter().enumerate();
        all.filter(|(_, wanted)| wanted.size > SHORT_VALUE && !has(wanted)).map(|(n, _)| n + 1).collect()
    }
    /// Give the file AT the attributes of the list. The long values that did not come are taken from OLD.
    fn set_xattrs(
        &mut self, at: &attrs::At, old: Option<&attrs::At>, extra: &Extra,
    ) -> io::Result<()> {
        let own = self.own_xattrs(at);
        for wanted in extra.attrs.xattrs.iter() {
            // The attributes that rsync keeps for itself, and those that are access lists, are no plain ones.
            if !attrs::is_plain(&wanted.name, self.o.xattrs > 1) {
                return Err(io::Error::new(ErrorKind::PermissionDenied, "an attribute that is not to be set so"));
            }
            let mine = own.iter().find(|(name, _)| *name == wanted.name).map(|(_, value)| value);
            if mine.is_some_and(|value| value.len() == wanted.size && is_value(value, wanted)) {
                continue;
            }
            let known = crate::link::lock(&self.known).get(&wanted.value).filter(|_| wanted.size > SHORT_VALUE).cloned();
            let value = match known.and_then(|known| self.value(&known)).filter(|value| is_value(value, wanted)) {
                Some(value) => value,
                None if wanted.size <= SHORT_VALUE => wanted.value.clone(),
                None => match attrs::xattr(old.unwrap_or(at), &wanted.name) {
                    Ok(value) if is_value(&value, wanted) => value,
                    // The receiver sets it when it comes.
                    _ if self.role == crate::generate::ROLE => continue,
                    Ok(_) => return Err(ErrorKind::InvalidData.into()),
                    Err(e) => return Err(e),
                },
            };
            attrs::set_xattr(at, &wanted.name, &value)?;
        }
        for (name, _) in own.iter().filter(|(name, _)| !extra.attrs.xattrs.iter().any(|one| one.name == *name)) {
            attrs::remove_xattr(at, name)?;
        }
        Ok(())
    }

    /// Something of what is at NAME, which has the status LOOK, is about to change. With --link-dest, --copy-dest, or
    /// --compare-dest a file with several names may be that of an older copy too, which stays as it is. So NAME gets a
    /// file of its own first, and that is what changes. All that changes a file in its place asks this before. Gives
    /// what is at NAME then.
    pub fn own(&mut self, name: &[u8], look: &Look) -> io::Result<Look> {
        if self.o.others.is_empty() || look.is_folder() || look.links < 2 {
            return Ok(*look);
        }
        self.copy(name, name)?;
        self.look(name)?.ok_or_else(|| ErrorKind::NotFound.into())
    }
    /// Give NAME, which has the status LOOK, the attributes of FILE. MODE is the one it gets. The time of a
    /// folder is set when it is full, so TIMES says whether to do that now. With OLD the extended attributes are set too.
    #[allow(clippy::too_many_arguments)]
    pub fn set(
        &mut self, name: &[u8], file: &File, extra: &Extra, look: &Look, mode: u32, times: bool,
        old: Option<Option<&[u8]>>,
    ) {
        self.lacking |= !self.set_all(name, file, extra, look, mode, times, old);
    }
    #[allow(clippy::too_many_arguments)]
    fn set_all(
        &mut self, name: &[u8], file: &File, extra: &Extra, look: &Look, mode: u32, times: bool,
        old: Option<Option<&[u8]>>,
    ) -> bool {
        let o = self.o;
        let mut ok = true;
        let mut look = *look;
        if o.fake_super {
            return self.set_fake(name, file, &look, mode, times, extra, old);
        }
        let uid = (o.owner && self.root && file.uid != look.uid).then_some(file.uid);
        let gid = (o.group && self.may_give(file.gid) && file.gid != look.gid).then_some(file.gid);
        if uid.is_some() || gid.is_some() {
            for (what, new, old) in [("uid", uid, look.uid), ("gid", gid, look.gid)] {
                if let Some(new) = new {
                    tell!(o, self.say, OWN 1, "set {what} of {} from {old} to {new}", Shown(name));
                }
            }
            let to = (uid.unwrap_or(u32::MAX), gid.unwrap_or(u32::MAX));
            if let Err(e) = self.tree_at(name, |entry| entry.set_owner_nofollow(to.0, to.1)) {
                self.lost(if uid.is_some() { "chown" } else { "chgrp" }, name, &e);
                return false;
            }
            // The system takes these bits away from a file that gets another owner.
            look.mode &= !0o6000;
        }
        if let (Some(old), true) = (old, o.xattrs > 0) {
            let at = self.reach(name);
            let old = old.and_then(|old| self.reach(old).ok());
            if let Err(e) = at.and_then(|at| self.set_xattrs(&at, old.as_deref(), extra)) {
                self.lost("rsync_xal_set: lsetxattr", name, &e);
                ok = false;
            }
        }
        // The mask of an ACL can have changed the mode.
        let mut masked = false;
        if o.acls && !file.is_link() {
            let result = self.reach(name).and_then(|at| {
                let none = Default::default();
                masked = attrs::set_acl(&at, extra.attrs.access.as_deref().unwrap_or(&none), mode, false)?;
                if file.is_folder() {
                    attrs::set_acl(&at, extra.attrs.default.as_deref().unwrap_or(&none), mode, true)?;
                }
                Ok(())
            });
            if let Err(e) = result {
                self.lost("set_acl: sys_acl_set_file", name, &e);
                ok = false;
            }
        }
        if !file.is_link() && (masked || mode != look.mode & 0o7777) {
            let result = match &self.open {
                Some(file) => file.set_permissions(PermissionsExt::from_mode(mode)),
                None => self.tree_at(name, |entry| bu_sys::Found::named(entry)?.set_mode(mode)),
            };
            if let Err(e) = result {
                self.failed("failed to set permissions on", name, &e);
                return false;
            }
        }
        if times {
            ok &= self.set_time(name, file, extra, &look);
        }
        ok
    }
    fn set_time(&mut self, name: &[u8], file: &File, extra: &Extra, look: &Look) -> bool {
        // With --fake-super the original does not count links for --omit-link-times here.
        let late = file.is_link() && self.o.omit_link_times;
        if late && !(self.o.fake_super && self.o.times) {
            return true;
        }
        let time = (late || self.keeps_time(file)) && (file.time, file.nanos) != (look.time, look.nanos);
        let atime = self.o.atimes > 0 && !file.is_folder() && extra.atime != look.atime;
        if !time && !atime {
            return true;
        }
        let atime = if self.o.atimes > 0 && !file.is_folder() { (extra.atime, 0) } else { OMIT };
        let time = if time { (file.time, i64::from(file.nanos)) } else { OMIT };
        let result = match &self.open {
            Some(file) => bu_sys::datetime::set_fd_times(file.as_raw_fd(), atime, time),
            None => self.tree_at(name, |entry| entry.set_times(atime, time)),
        };
        match result {
            Ok(()) => true,
            // Some file systems cannot do that for a link.
            Err(e) if file.is_link() && matches!(e.kind(), ErrorKind::Unsupported) => true,
            Err(e) => {
                self.failed("failed to set times on", name, &e);
                false
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn set_fake(
        &mut self, name: &[u8], file: &File, look: &Look, mode: u32, times: bool, extra: &Extra,
        old: Option<Option<&[u8]>>,
    ) -> bool {
        let o = self.o;
        let own = fake::own_mode(file.kind() | mode);
        let mut set = || -> io::Result<()> {
            let look = self.tree.status(name).map(Look::from)?;
            if look.mode & 0o7777 != own {
                self.tree_at(name, |entry| bu_sys::Found::named(entry)?.set_mode(own))?;
            }
            let at = self.reach(name)?;
            if let Some(old) = old.filter(|_| o.xattrs > 0) {
                let old = old.and_then(|old| self.reach(old).ok());
                self.set_xattrs(&at, old.as_deref(), extra)?;
            }
            if o.acls && !file.is_link() {
                let mut access = extra.attrs.access.as_deref().cloned();
                if let Some(acl) = access.as_mut().filter(|acl| !acl.named.is_empty()) {
                    acl.mask.get_or_insert(attrs::bits(mode, 3));
                }
                fake::set_acl(&at, access.as_ref(), false)?;
                if file.is_folder() {
                    fake::set_acl(&at, extra.attrs.default.as_deref(), true)?;
                }
            }
            let look = self.tree.status(name).map(Look::from)?;
            let kept = fake::Kept {
                mode: file.kind() | mode,
                device: if file.is_device() { extra.device } else { (0, 0) },
                uid: if o.owner { file.uid } else { look.uid },
                gid: if o.group { file.gid } else { look.gid },
            };
            fake::write(&at, kept, &look)
        };
        if let Err(e) = set() {
            self.failed("failed to write xattr user.rsync.%stat for", name, &e);
            return false;
        }
        !times || self.set_time(name, file, extra, look)
    }
    /// Do something with NAME in its folder. `.` is the top itself.
    pub fn tree_at<T>(&mut self, name: &[u8], act: impl FnOnce(Entry<'_>) -> io::Result<T>) -> io::Result<T> {
        self.tree.at(name, act)
    }

    /// Make the folder NAME, so that this user can write in it.
    pub fn make_folder(&mut self, name: &[u8], file: &File) -> io::Result<()> {
        let mode = self.mode(name, file, None) & 0o777 | 0o700;
        self.tree_at(name, |entry| entry.create_directory(mode))
    }
    /// Make a link, a device, or the like.
    pub fn make(&mut self, name: &[u8], file: &File, extra: &Extra) -> io::Result<()> {
        if self.o.fake_super {
            let mode = fake::own_mode(file.mode);
            let target = if file.is_link() { &extra.target[..] } else { b"" };
            return self.tree_at(name, |entry| {
                let mut made = entry.create_new(mode)?;
                io::Write::write_all(&mut made, target)
            });
        }
        if file.is_link() {
            let target = &extra.target;
            return self.tree_at(name, |entry| entry.symlink(bu_sys::os_str(target)));
        }
        let device = if file.is_device() { attrs::device_number(extra.device) } else { 0 };
        let mode = file.kind() | self.mode(name, file, None) & 0o777;
        if file.kind() == list::SOCKET && cfg!(not(any(target_os = "linux", target_os = "breenix"))) {
            return Err(ErrorKind::Unsupported.into());
        }
        self.tree_at(name, |entry| entry.make_node(mode, device as _))
    }
    /// A name in --temp-dir, or else in the folder of NAME, that nothing has. MAKE tries it.
    pub fn temporary<T>(
        &mut self, name: &[u8], make: impl FnMut(&mut Self, &[u8]) -> io::Result<T>,
    ) -> Result<(Vec<u8>, T), (Vec<u8>, io::Error)> {
        let temp = self.o.temp_dir.as_deref();
        self.unused(temp.unwrap_or(Tree::split(name).0), name, temp.is_none(), make)
    }
    /// The same in the folder of NAME in any case, so that one step brings it from there to NAME. What MAKE has
    /// begun goes again if it fails.
    fn beside(&mut self, name: &[u8], mut make: impl FnMut(&mut Self, &[u8]) -> io::Result<()>) -> io::Result<Vec<u8>> {
        let made = self.unused(Tree::split(name).0, name, true, |place, new| {
            make(place, new).inspect_err(|e| {
                if e.kind() != ErrorKind::AlreadyExists {
                    place.discard(new);
                }
            })
        });
        made.map(|(new, ())| new).map_err(|(_, e)| e)
    }
    fn unused<T>(
        &mut self, dir: &[u8], name: &[u8], hidden: bool, mut make: impl FnMut(&mut Self, &[u8]) -> io::Result<T>,
    ) -> Result<(Vec<u8>, T), (Vec<u8>, io::Error)> {
        let base = Tree::split(name).1;
        // In a folder for these files alone, they need not be hidden.
        let shape = |random: Option<&[u8]>| {
            let new = temporary_name(base, random);
            Tree::join(dir, if hidden { &new } else { &new[1..] })
        };
        for _ in 0..100 {
            if self.random.len() < RANDOM {
                self.random.resize(RANDOM * 32, 0);
                let _ = bu_sys::random_bytes(&mut self.random);
            }
            let new = shape(Some(&self.random.split_off(self.random.len() - RANDOM)));
            match make(self, &new) {
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err((new, e)),
                Ok(made) => return Ok((new, made)),
            }
        }
        Err((shape(None), ErrorKind::AlreadyExists.into()))
    }
    pub fn rename(&mut self, from: &[u8], to: &[u8]) -> io::Result<()> {
        let (dir, base) = Tree::split(from);
        if dir == Tree::split(to).0 {
            let parent = Some(self.tree.folder(dir)?);
            return Entry { parent, name: path(base) }.rename(&Entry { parent, name: path(Tree::split(to).1) });
        }
        let first = if dir.is_empty() { self.tree.top().try_clone()? } else { self.tree.folder(dir)?.try_clone()? };
        let from = Entry { parent: Some(&first), name: path(base) };
        self.tree.at(to, |to| from.rename(&to))
    }
    pub fn link(&mut self, from: &[u8], to: &[u8]) -> io::Result<()> {
        let (dir, base) = Tree::split(from);
        let first = if dir.is_empty() { self.tree.top().try_clone()? } else { self.tree.folder(dir)?.try_clone()? };
        let from = Entry { parent: Some(&first), name: path(base) };
        self.tree.at(to, |to| from.link_to(&to))
    }
    /// Take away something new that does not come to its place.
    pub fn discard(&mut self, temp: &[u8]) {
        let _ = self.tree_at(temp, |entry| entry.remove(false).or_else(|_| entry.remove(true)));
    }
    /// Move a new file, or bring a copy of it to another file system. In both cases one step puts it there.
    fn bring(&mut self, from: &[u8], to: &[u8]) -> io::Result<()> {
        match self.step(from, to) {
            Err(e) if e.kind() == ErrorKind::CrossesDevices => {
                self.copy(from, to)?;
                self.discard(from);
                Ok(())
            }
            result => result,
        }
    }
    /// What is at NAME, with ALL that is in it, may go once something new is there for it.
    pub fn clear(&self, name: &[u8], all: HashSet<Vec<u8>>) {
        crate::link::lock(&self.cleared).insert(name.to_vec(), all);
    }
    pub fn is_cleared(&self, name: &[u8]) -> bool {
        crate::link::lock(&self.cleared).contains_key(name)
    }
    /// What is at NAME for something new that is to come there. A folder that may go for it counts as nothing.
    pub fn look_past(&mut self, name: &[u8]) -> Option<Look> {
        self.look(name).ok().flatten().filter(|look| !look.is_folder() || !self.is_cleared(name))
    }
    /// The one step that brings something new, which is whole, to NAME. A folder cannot be replaced by a rename,
    /// nor can something else by a folder. So the old one is moved aside for it, moved back if the step fails,
    /// and taken away only after it.
    fn step(&mut self, new: &[u8], name: &[u8]) -> io::Result<()> {
        let cleared = crate::link::lock(&self.cleared).get(name).cloned();
        let Some(all) = cleared else { return self.rename(new, name) };
        let Some(old) = self.look(name)? else { return self.rename(new, name) };
        let mut gone = Vec::new();
        if old.is_folder() {
            self.inside(name, &mut gone)?;
            if gone.iter().any(|(one, _)| !all.contains(one)) {
                // Something came into it since it was looked at.
                return Err(ErrorKind::DirectoryNotEmpty.into());
            }
        }
        gone.push((name.to_vec(), old.is_folder()));
        self.tree.forget(name);
        let aside = self.unused(Tree::split(name).0, name, true, |place, aside| match place.look(aside)? {
            None => place.rename(name, aside),
            Some(_) => Err(ErrorKind::AlreadyExists.into()),
        });
        let (aside, ()) = aside.map_err(|(_, e)| e)?;
        if let Err(e) = self.rename(new, name) {
            if let Err(e) = self.rename(&aside, name) {
                self.lost("rename back", &aside, &e);
            }
            return Err(e);
        }
        crate::link::lock(&self.cleared).remove(name);
        for (one, folder) in gone {
            let one = [&aside, &one[name.len()..]].concat();
            let gone = self.tree_at(&one, |entry| entry.remove(folder)).or_else(|e| {
                if e.kind() != ErrorKind::PermissionDenied {
                    return Err(e);
                }
                self.open_up(Tree::split(&one).0);
                self.tree_at(&one, |entry| entry.remove(folder))
            });
            if let Err(e) = gone {
                self.stays(if folder { "rmdir" } else { "unlink" }, &one, &e);
                break;
            }
        }
        self.tree.forget(&aside);
        Ok(())
    }
    /// The names of all that is in the folder NAME.
    pub fn names_in(&mut self, name: &[u8]) -> io::Result<Vec<Vec<u8>>> {
        let dir = self.tree.folder(if name == b"." { b"" } else { name })?;
        let dir = Entry { parent: Some(dir), name: path(b".") }.open_read(true, true)?;
        let mut names = Vec::new();
        bu_sys::Directory::new(dir)?.visit(|base, _, _| {
            if base != "." && base != ".." {
                names.push(Tree::join(name, base.as_encoded_bytes()));
            }
            Ok(true)
        })?;
        Ok(names)
    }
    /// All that is below the folder NAME, each folder behind what it holds, and whether it is one.
    fn inside(&mut self, name: &[u8], all: &mut Vec<(Vec<u8>, bool)>) -> io::Result<()> {
        for one in self.names_in(name)? {
            let folder = Look::from(self.tree.status(&one)?).is_folder();
            if folder {
                self.inside(&one, all)?;
            }
            all.push((one, folder));
        }
        Ok(())
    }
    /// The owner of a folder that goes can empty it whatever its mode says.
    pub fn open_up(&mut self, name: &[u8]) {
        let Ok(Some(look)) = self.look(name) else { return };
        if !self.o.dry && look.is_folder() && look.mode & 0o200 == 0 && look.uid == bu_sys::user_ids().1 {
            let mode = look.mode & 0o7777 | 0o200;
            let _ = self.tree_at(name, |entry| bu_sys::Found::named(entry)?.set_mode(mode));
        }
    }

    /// Something new takes the place of NAME: MAKE makes it under another name, whole and closed. This and what
    /// it calls is the only way on which something old goes: the options that keep it were asked before,
    /// then its backup is made, and then one step puts the new one there. If anything of that fails, the old
    /// one stays. `false` says that there is no backup, which was told.
    pub fn put(&mut self, name: &[u8], make: impl FnMut(&mut Self, &[u8]) -> io::Result<()>) -> io::Result<bool> {
        let new = self.beside(name, make)?;
        self.settle(&new, name)
    }
    /// Make something new at NAME. If nothing is THERE, it needs no other name.
    pub fn put_new(&mut self, name: &[u8], there: bool, mut make: impl FnMut(&mut Self, &[u8]) -> io::Result<()>) -> io::Result<bool> {
        if there || self.is_cleared(name) { self.put(name, make) } else { make(self, name).map(|()| true) }
    }
    /// The same if the new file TEMP is there already.
    fn settle(&mut self, temp: &[u8], name: &[u8]) -> io::Result<bool> {
        let result = match self.keep_old(name) {
            true => self.bring(temp, name).map(|()| true),
            false => Ok(false),
        };
        if !matches!(result, Ok(true)) {
            self.discard(temp);
        }
        result
    }
    /// Make the backup of what is at NAME, if there has to be one.
    fn keep_old(&mut self, name: &[u8]) -> bool {
        if !self.o.backup {
            return true;
        }
        match self.look(name) {
            Ok(old) => old.is_none_or(|old| old.is_folder()) || self.back_up(name, true),
            Err(e) => {
                self.lost("make_backup: stat", name, &e);
                false
            }
        }
    }
    /// What is at NAME, which is no folder, goes, and nothing new of its kind takes its place.
    pub fn take_away(&mut self, name: &[u8]) -> io::Result<bool> {
        if self.o.backup {
            return Ok(self.back_up(name, false));
        }
        self.tree_at(name, |entry| entry.remove(false)).map(|()| true)
    }
    /// The folder NAME takes the place of something that is none.
    pub fn put_folder(&mut self, name: &[u8], file: &File) -> io::Result<bool> {
        self.clear(name, HashSet::new());
        self.put(name, |place, new| place.make_folder(new, file))
    }

    /// Whether two paths are the same place, by whatever way.
    fn is_one_place(&mut self, a: &[u8], b: &[u8]) -> bool {
        let mut folder = |name: &[u8]| self.tree.folder(Tree::split(name).0).and_then(fs::File::metadata).map(Look::from).ok();
        let (one, two) = (folder(a), folder(b));
        Tree::split(a).1 == Tree::split(b).1 && one.zip(two).is_some_and(|(one, two)| one.is_same(&two))
    }
    /// Where --partial-dir keeps what came of NAME.
    pub fn partial(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        let partial = self.o.partial_dir.as_ref()?;
        let (dir, base) = Tree::split(name);
        if !partial.starts_with(b"/") {
            return Some(Tree::join(&Tree::join(dir, partial), base));
        }
        // The folder of the file itself keeps nothing beside it.
        let shared = Tree::join(partial, base);
        if self.is_one_place(name, &shared) {
            return None;
        }
        // Files of all folders are there, so the name says which one it is.
        let sum = crate::source::short_sum(&self.tree.full(name));
        let sum: String = sum.iter().map(|b| format!("{b:02x}")).collect();
        let base = &base[..base.len().min(LONGEST - sum.len() - 1)];
        Some(Tree::join(partial, &[base, b".", sum.as_bytes()].concat()))
    }
    /// Have the folder of a file that is kept there.
    fn have_folder(&mut self, kept: &[u8]) {
        let dir = Tree::split(kept).0;
        // What fails here is told of the file.
        let _ = match kept.starts_with(b"/") {
            true => self.tree.make_named(dir, 0o700),
            false => self.tree_at(dir, |entry| entry.create_directory(0o700)),
        };
    }
    /// The file that waits to become NAME.
    pub fn waiting(&self, name: &[u8]) -> Option<Vec<u8>> {
        crate::link::lock(&self.waiting).get(name).cloned()
    }
    /// Move a whole file to where --delay-updates keeps it until the end.
    pub fn delay(&mut self, temp: &[u8], name: &[u8]) -> bool {
        let mut kept = temp.to_vec();
        // Without such a folder it waits where it is.
        if let Some(to) = self.partial(name) {
            self.have_folder(&to);
            if let Err(e) = self.bring(temp, &to) {
                let what = format!("rename {} ->", Full(&self.tree.full(temp)));
                self.lost(&what, &to, &e);
                self.discard(temp);
                return false;
            }
            kept = to;
        }
        crate::link::lock(&self.waiting).insert(name.to_vec(), kept);
        true
    }
    /// The same for a file that is a hard link to KEPT, which waits there.
    pub fn link_kept(&mut self, kept: &[u8], name: &[u8]) -> io::Result<()> {
        let to = self.partial(name);
        if let Some(to) = &to {
            self.have_folder(to);
        }
        let mut new = self.beside(to.as_deref().unwrap_or(name), |place, new| place.link(kept, new))?;
        if let Some(to) = to {
            self.rename(&new, &to).inspect_err(|_| self.discard(&new))?;
            new = to;
        }
        crate::link::lock(&self.waiting).insert(name.to_vec(), new);
        Ok(())
    }
    /// Keep the part of a file that came, for the next run. It takes the place of a shorter file, and of nothing else.
    pub fn keep(&mut self, temp: &[u8], name: &[u8], file: &File, extra: &Extra) -> bool {
        let kept = self.partial(name);
        let (Ok(Some(now)), Ok(old)) = (self.look(temp), self.look(name)) else { return false };
        let Ok(there) = kept.as_ref().map_or(Ok(old), |kept| self.look(kept)) else { return false };
        if there.is_some_and(|there| !there.is_file() || there.size > now.size) {
            return false;
        }
        let mode = self.mode(name, file, old.filter(Look::is_file).as_ref());
        self.set(temp, file, extra, &now, mode, false, None);
        if let Some(to) = kept {
            self.have_folder(&to);
            return self.bring(temp, &to).inspect_err(|_| self.discard(temp)).is_ok();
        }
        // Such a time says that the file is not whole, so that nothing passes over it.
        let _ = self.tree_at(temp, |entry| entry.set_times(OMIT, (0, 0)));
        matches!(self.settle(temp, name), Ok(true))
    }
    /// What was kept is not needed any more, and its folder goes with the last file.
    pub fn forget_partial(&mut self, name: &[u8]) {
        let Some(partial) = self.partial(name) else { return };
        match self.tree_at(&partial, |entry| entry.remove(false)) {
            Ok(()) => self.forget_folder(&partial),
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
            // It can be a folder of the user.
            Err(e) => {
                if self.look(&partial).is_ok_and(|look| look.is_some_and(|look| look.is_file())) {
                    self.stays("unlink", &partial, &e);
                }
            }
        }
    }
    /// The file KEPT is gone, and so its folder can go if it was the last one.
    pub fn forget_folder(&mut self, kept: &[u8]) {
        let dir = Tree::split(kept).0;
        if !kept.starts_with(b"/") && self.o.partial_dir.as_deref().is_some_and(|partial| dir.ends_with(partial)) {
            self.tree.forget(dir);
            match self.tree_at(dir, |entry| entry.remove(true)) {
                Err(e) if !matches!(e.kind(), ErrorKind::NotFound | ErrorKind::DirectoryNotEmpty) => self.stays("rmdir", dir, &e),
                _ => {}
            }
        }
    }
    /// A new file is whole and closed, and goes in the place of the old one.
    pub fn arrive(&mut self, temp: &[u8], name: &[u8]) -> bool {
        tell!(self.o, self.say, RECV 1, "renaming {} to {}", Shown(temp), Shown(name));
        match self.settle(temp, name) {
            Ok(done) => done,
            Err(e) => {
                let what = format!("rename {} ->", Full(&self.tree.full(temp)));
                self.lost(&what, name, &e);
                false
            }
        }
    }
    /// The path of NAME in the folder N of --compare-dest and the like.
    pub fn elsewhere(&self, n: usize, name: &[u8]) -> Vec<u8> {
        match bare(self.o.others.get(n).map_or(b"", |dir| dir)) {
            b"/" => [b"/", name].concat(),
            dir => [dir, b"/", name].concat(),
        }
    }
    /// Make NAME with the content of the file FROM and the attributes of the list.
    pub fn take(&mut self, from: &[u8], name: &[u8], file: &File, extra: &Extra) -> io::Result<bool> {
        let data = self.tree_at(from, |entry| entry.open_read_nofollow())?;
        self.put(name, |place, new| {
            let mut copy = place.tree_at(new, |entry| entry.create_new(0o600))?;
            io::Seek::rewind(&mut &data)?;
            crate::link::copy(&data, &mut copy)?;
            let look = Look::from(copy.metadata()?);
            close_checked(copy)?;
            let mode = place.mode(name, file, None);
            place.set(new, file, extra, &look, mode, true, Some(Some(from)));
            Ok(())
        })
    }
    /// The last step for a folder.
    pub fn finish(&mut self, name: &[u8], file: &File, extra: &Extra, look: &Look, mode: u32) {
        let look = &self.near(file, look);
        if self.o.fake_super {
            self.set_time(name, file, extra, look);
            return;
        }
        if mode != look.mode & 0o7777 {
            if let Err(e) = self.tree_at(name, |entry| bu_sys::Found::named(entry)?.set_mode(mode)) {
                self.failed("failed to set permissions on", name, &e);
            }
        }
        self.set_time(name, file, extra, look);
    }
    /// The backup of a file that is written in its place, which has to be a copy.
    pub fn copy_backup(&mut self, name: &[u8]) -> bool {
        let to = self.backup_name(name);
        if self.is_its_own(name, &to) {
            return false;
        }
        let result = self.backup_folders(name).and_then(|()| self.copy(name, &to));
        if let Err(e) = &result {
            self.lost("make_backup: copy", name, e);
        }
        result.is_ok()
    }
    /// Whether the backup TO of NAME would be the file itself, so that there is none.
    fn is_its_own(&mut self, name: &[u8], to: &[u8]) -> bool {
        if self.o.backup_dir.is_none() || !self.is_one_place(name, to) {
            return false;
        }
        self.say.failed.store(1, std::sync::atomic::Ordering::Relaxed);
        self.say.error(format!("the backup of {} would be the file itself\n", Full(&self.tree.full(name))).as_bytes());
        true
    }
    pub fn lost_link(&self, name: &[u8], extra: &Extra, e: &io::Error) {
        let full = self.tree.full(name);
        self.say.lost(self.role, &format!("symlink {} ->", Full(&full)), Some(&extra.target), e);
    }
    pub fn lost_hard_link(&self, name: &[u8], to: &[u8], e: &io::Error) {
        let full = self.tree.full(name);
        self.lost(&format!("link {} =>", Full(&full)), to, e);
    }

    /// The name of the backup of NAME.
    pub fn backup_name(&self, name: &[u8]) -> Vec<u8> {
        let suffix = self.o.suffix();
        match &self.o.backup_dir {
            Some(dir) => [&dir[..], b"/", name, suffix].concat(),
            None => [name, suffix].concat(),
        }
    }
    /// Have the folders for the backup of NAME, with the attributes of those that the files are in.
    fn backup_folders(&mut self, name: &[u8]) -> io::Result<()> {
        let Some(dir) = self.o.backup_dir.clone() else { return Ok(()) };
        let whole = self.backup_name(name);
        let (folder, _) = Tree::split(&whole);
        if self.backups.last().is_some_and(|last| last == folder) {
            return Ok(());
        }
        let folder = folder.to_vec();
        self.tree.make_named(&dir, 0o777)?;
        let ends = folder.iter().enumerate().filter(|(_, b)| **b == b'/').map(|(at, _)| at).chain([folder.len()]);
        for end in ends.filter(|end| *end > dir.len()) {
            let step = &folder[..end];
            let made = self.tree_at(step, |entry| entry.create_directory(0o777)).or_else(|e| {
                // The backup of something else can have this name, and gives way as an older backup does.
                if e.kind() != ErrorKind::AlreadyExists || self.look(step)?.is_some_and(|look| look.is_folder()) {
                    return Err(e);
                }
                self.tree_at(step, |entry| entry.remove(false))?;
                self.tree_at(step, |entry| entry.create_directory(0o777))
            });
            match made {
                Ok(()) => {
                    // It is like the one that the file was in.
                    let like = step[dir.len() + 1..].to_vec();
                    if let (Ok(Some(old)), Ok(Some(new))) = (self.look_through(&like), self.look(step)) {
                        let uid = if self.o.owner { old.uid } else { new.uid };
                        let gid = if self.o.group { old.gid } else { new.gid };
                        if self.root && (uid, gid) != (new.uid, new.gid) {
                            let _ = self.tree_at(step, |entry| entry.set_owner_nofollow(uid, gid));
                        }
                        // The group of the folder around it came with this bit.
                        let kept = if self.o.perms { 0 } else { new.mode & 0o2000 };
                        let _ = self.tree_at(step, |entry| bu_sys::Found::named(entry)?.set_mode(old.mode & 0o7777 | kept));
                        if let (true, Ok(from), Ok(to)) = (self.o.acls, self.reach(&like), self.reach(step)) {
                            for default in [false, true] {
                                let _ = attrs::acl(&from, default).and_then(|acl| attrs::set_acl(&to, &acl, old.mode, default));
                            }
                        }
                    }
                }
                Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
                Err(_) => {}
            }
        }
        self.backups.clear();
        self.backups.push(folder);
        Ok(())
    }
    /// Move what is at NAME to its backup, or, if it KEEPS its place, give it a second name there.
    pub fn back_up(&mut self, name: &[u8], keeps: bool) -> bool {
        let to = self.backup_name(name);
        if self.is_its_own(name, &to) {
            return false;
        }
        let result = self.backup_folders(name).and_then(|()| {
            let (old, there) = (self.look(name)?, self.look(&to)?);
            if let Some(there) = there {
                if there.is_folder() {
                    // One with backups in it stays, and so does the file.
                    self.tree_at(&to, |entry| entry.remove(true))?;
                } else if old.is_some_and(|old| old.is_same(&there)) {
                    // It is another name of the same file already.
                    return if keeps { Ok(()) } else { self.tree_at(name, |entry| entry.remove(false)) };
                }
            }
            if keeps {
                let new = self.beside(&to, |place, new| place.link(name, new).or_else(|_| place.copy_as(name, new)))?;
                return self.rename(&new, &to).inspect_err(|_| self.discard(&new));
            }
            self.rename(name, &to).or_else(|e| match e.kind() {
                ErrorKind::CrossesDevices => {
                    self.copy(name, &to)?;
                    self.tree_at(name, |entry| entry.remove(false))
                }
                _ => Err(e),
            })
        });
        if let Err(e) = result {
            self.lost("make_backup: rename", name, &e);
            return false;
        }
        tell!(self.o, self.say, BACKUP 1, "make_backup: {} {} successful.", if keeps { "HLINK" } else { "RENAME" }, Shown(name));
        self.tell_backup(name);
        true
    }
    pub fn tell_backup(&self, name: &[u8]) {
        if self.o.info[info::BACKUP] > 0 {
            let to = self.backup_name(name);
            self.say.line(format_args!("backed up {} to {}", Shown(name), Shown(&to)));
        }
    }
    /// Copy a file of this computer, with its attributes, and put it at TO in one step.
    fn copy(&mut self, name: &[u8], to: &[u8]) -> io::Result<()> {
        let new = self.beside(to, |place, new| place.copy_as(name, new))?;
        self.rename(&new, to).inspect_err(|_| self.discard(&new))
    }
    /// The copy itself, under a name that nothing has. It is whole and closed.
    fn copy_as(&mut self, name: &[u8], new: &[u8]) -> io::Result<()> {
        let look = self.tree.status(name).map(Look::from)?;
        let mode = look.mode & 0o7777;
        let mut copy = None;
        if look.is_link() {
            let target = self.tree_at(name, |entry| entry.read_link(crate::source::TARGET))?;
            self.tree_at(new, |entry| entry.symlink(bu_sys::os_str(&target)))?;
        } else if look.is_file() {
            let data = self.tree_at(name, |entry| entry.open_read_nofollow())?;
            let mut file = self.tree_at(new, |entry| entry.create_new(0o600))?;
            crate::link::copy(&data, &mut file)?;
            copy = Some(file);
        } else {
            self.tree_at(new, |entry| entry.make_node(look.kind() | mode, attrs::device_number(look.device) as _))?;
        }
        if bu_sys::user_ids().1 == 0 || look.gid != bu_sys::effective_gid() {
            let owned = self.tree_at(new, |entry| entry.set_owner_nofollow(look.uid, look.gid));
            // Only root can give a file away. The group may not be one of this user.
            if self.is_root() {
                owned?;
            }
        }
        if !look.is_link() {
            let (from, to) = (self.reach(name)?, self.reach(new)?);
            if self.o.xattrs > 0 || self.o.fake_super {
                for (name, value) in attrs::xattrs(&from, true, |_| true)? {
                    attrs::set_xattr(&to, &name, &value)?;
                }
            }
            if self.o.acls && !self.o.fake_super {
                attrs::set_acl(&to, &attrs::acl(&from, false)?, look.mode, false)?;
            }
            self.tree_at(new, |entry| bu_sys::Found::named(entry)?.set_mode(mode))?;
        }
        self.tree_at(new, |entry| entry.set_times(OMIT, (look.time, look.nanos.into())))?;
        copy.map_or(Ok(()), close_checked)
    }
}

/// A hidden name for the file that is to become BASE. Without RANDOM bytes it is the pattern of such names.
pub fn temporary_name(base: &[u8], random: Option<&[u8]>) -> Vec<u8> {
    // The name can already look like that, and a long one is cut.
    let base = base.strip_prefix(b".").unwrap_or(base);
    let mut base = &base[..base.len().min(LONGEST - RANDOM - 2)];
    while base.last().is_some_and(|b| *b >= 0x80) && base.len() == LONGEST - RANDOM - 2 {
        base = &base[..base.len() - 1];
    }
    let letters = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let end = random.map_or(b"XXXXXX".to_vec(), |random| random.iter().map(|b| letters[usize::from(*b) % 62]).collect());
    [b".", base, b".", &end].concat()
}
/// A folder without the slashes behind it.
fn bare(dir: &[u8]) -> &[u8] {
    let end = dir.iter().rposition(|b| *b != b'/').map_or(1, |at| at + 1);
    &dir[..end.min(dir.len())]
}
fn is_value(value: &[u8], wanted: &bu_rsync::attrs::Xattr) -> bool {
    match wanted.size > SHORT_VALUE {
        true => crate::source::short_sum(value) == wanted.value,
        false => value == wanted.value,
    }
}

/// Find the folder that the user named, or make it. FIRST is the first list, and ONE says that nothing
/// more comes than its only entry. Gives the folder, and the name of the only file if it is given with it.
pub fn find(
    o: &Options, say: &Say, dest: &[u8], first: &crate::files::Files, one: bool,
) -> Result<(Tree, Option<Vec<u8>>, bool), Quit> {
    const ROLE: &str = "Receiver";
    tell!(o, say, RECV 1, "get_local_name count={} {}", first.items.len(), Shown(dest));
    let full = absolute(dest);
    let dest = if dest.is_empty() { b"." } else { dest };
    let failed = |code: u8, place: &'static str, what: &str, full: &[u8], e: &io::Error| {
        let (reason, number) = (bu_sys::errno::reason(e), e.raw_os_error().unwrap_or(0));
        let text = format!("rsync: [{ROLE}] {what} {} failed: {reason} ({number})", Full(full));
        Quit::saying(code, place, text).of(ROLE)
    };
    let open = |name: &[u8], full: Vec<u8>| -> io::Result<Tree> {
        let mut tree = Tree::trusted(name.to_vec(), o.keep_dirlinks || o.no_implied && o.is_relative())?;
        tree.enter()?;
        tell!(o, say, CHDIR 1, "[{ROLE}] change_dir({})", Shown(&full));
        crate::say::in_folder(&full);
        tree.path = full;
        Ok(tree)
    };
    if crate::wall::hides_any(dest) {
        let text = format!("ERROR: daemon has excluded destination \"{}\"", Shown(dest));
        return Err(Quit::saying(3, "main.c(735)", text).of(ROLE));
    }
    let there = crate::trust::look(dest);
    if there.as_ref().is_ok_and(Look::is_folder) {
        let tree = open(dest, full.clone()).map_err(|e| failed(3, "main.c(768)", "change_dir#1", &full, &e))?;
        return Ok((tree, None, false));
    }
    let many = !one;
    if there.is_ok() && first.items.is_empty() {
        // There is nothing to put in its place.
        let top = open(b".", absolute(b"."));
        return top.map(|tree| (tree, None, false)).map_err(|e| failed(3, "main.c(855)", "change_dir#3", &full, &e));
    }
    if there.is_ok() && many {
        let text = "ERROR: destination must be a directory when copying more than 1 file";
        return Err(Quit::saying(3, "main.c(777)", text).of(ROLE));
    }
    if there.is_ok() && first.items.first().is_some_and(|only| only.is_folder()) {
        let text = "ERROR: cannot overwrite non-directory with a directory";
        return Err(Quit::saying(3, "main.c(783)", text).of(ROLE));
    }
    let slash = dest.ends_with(b"/");
    let mut cut = dest;
    while cut.len() > 1 && cut.ends_with(b"/") {
        cut = &cut[..cut.len() - 1];
    }
    if let Err(e) = &there {
        if e.kind() != ErrorKind::NotFound {
            let (name, reason, number) = (Full(&full), bu_sys::errno::reason(e), e.raw_os_error().unwrap_or(0));
            let text = format!("rsync: [{ROLE}] ERROR: cannot stat destination {name}: {reason} ({number})");
            return Err(Quit::saying(3, "main.c(789)", text).of(ROLE));
        }
        if first.items.is_empty() && !slash {
            // There is nothing to put in it.
            let top = open(b".", absolute(b"."));
            return top.map(|tree| (tree, None, false)).map_err(|e| failed(3, "main.c(855)", "change_dir#3", &full, &e));
        }
        if o.mkpath {
            crate::trust::way(cut).map_err(|e| failed(3, "main.c(826)", "change_dir#2", &full, &e))?;
            let parent = if many || slash { cut } else { Tree::split(cut).0 };
            let ends = parent.iter().enumerate().filter(|(at, b)| **b == b'/' && *at > 0 && parent[at - 1] != b'/').map(|(at, _)| at);
            let missing = |end: &usize| crate::trust::look(&parent[..*end]).is_err();
            let ends: Vec<usize> = ends.chain([parent.len()]).filter(|end| *end > 0 && missing(end)).collect();
            let count = ends.len();
            for end in ends.iter().filter(|_| !o.dry) {
                crate::trust::make(&parent[..*end]).map_err(|e| failed(11, "main.c(808)", "mkdir", &absolute(parent), &e))?;
            }
            if count > 0 && (o.info[info::NAME] > 0 || o.itemize > 0) {
                let what = if count == 1 { "directory" } else { "directories" };
                say.line(format_args!("created {count} {what} for {}", Shown(parent)));
            }
            if o.dry && !(many || slash) && count > 0 {
                // Nothing is there, and the only file gets its name.
                let mut tree = open(b"/", b"/".to_vec()).map_err(|e| failed(3, "main.c(855)", "change_dir#3", b"/", &e))?;
                tree.empty = true;
                return Ok((tree, Some(Tree::split(cut).1.to_vec()), false));
            }
            if !o.dry && (many || slash) {
                let tree = open(cut, full.clone()).map_err(|e| failed(3, "main.c(826)", "change_dir#2", &full, &e))?;
                return Ok((tree, None, false));
            }
        }
        if many || slash {
            crate::trust::way(cut).map_err(|e| failed(3, "main.c(826)", "change_dir#2", &full, &e))?;
            if !o.dry {
                crate::trust::make(cut).map_err(|e| failed(11, "main.c(808)", "mkdir", &full, &e))?;
            }
            if o.info[info::NAME] > 0 || o.itemize > 0 {
                say.line(format_args!("created directory {}", Shown(cut)));
            }
            if o.dry {
                // Nothing is there, and all is new.
                let mut tree = open(b"/", full).map_err(|e| failed(3, "main.c(855)", "change_dir#3", b"/", &e))?;
                tree.empty = true;
                return Ok((tree, None, true));
            }
            let tree = open(cut, full.clone()).map_err(|e| failed(3, "main.c(826)", "change_dir#2", &full, &e))?;
            return Ok((tree, None, true));
        }
    }
    // The only file gets this name.
    let (dir, base) = Tree::split(cut);
    let dir = if dir.is_empty() { if cut.starts_with(b"/") { b"/" } else { &b"."[..] } } else { dir };
    let above = absolute(dir);
    let tree = open(dir, above.clone()).map_err(|e| failed(3, "main.c(855)", "change_dir#3", &above, &e))?;
    Ok((tree, Some(base.to_vec()), false))
}
