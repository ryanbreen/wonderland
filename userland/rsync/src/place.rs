//! The folder that the receiver writes in: what is there, and how it is changed.
use crate::{
    attrs::{self, Look},
    fake,
    files::{Extra, File},
    info,
    options::Options,
    report::item,
    say::{Quit, Say, Shown},
    source::absolute,
    tree::{path, Tree},
};
use bu_rsync::{attrs::SHORT_VALUE, list};
use bu_sys::Entry;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, ErrorKind},
    os::{fd::AsRawFd, unix::fs::PermissionsExt},
    path::PathBuf,
    sync::{Arc, Mutex},
};

/// The time of access stays as it is.
const OMIT: (i64, i64) = (0, 0x3fff_fffe);
/// The name of a new file is this long behind the point and the name.
const RANDOM: usize = 6;
const LONGEST: usize = 255;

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
    known: Arc<Mutex<HashMap<Vec<u8>, Vec<u8>>>>,
    /// The sums of those that the sender was asked for. It is asked only once for each.
    asked: HashSet<Vec<u8>>,
    /// The new file that `set` works on, if it is open. That is quicker than by its name.
    pub open: Option<fs::File>,
    /// For the names of temporary files.
    random: Vec<u8>,
}
impl<'a> Place<'a> {
    pub fn new(o: &'a Options, say: &'a Say, mut tree: Tree, role: &'static str, single: Option<Vec<u8>>) -> Self {
        let root = !o.fake_super && o.super_user.unwrap_or(bu_sys::user_ids().1 == 0);
        let umask = crate::modes::umask();
        let far = o.partial_dir.as_ref().filter(|dir| dir.starts_with(b"/"));
        for dir in o.temp_dir.iter().chain(&o.backup_dir).chain(far) {
            tree.also(dir);
        }
        for dir in &o.others {
            tree.also(bare(dir));
        }
        Self { o, say, tree, role, root, groups: groups(), umask, denied: (None, 0), single, backups: Vec::new(), made: false, known: Arc::default(), asked: HashSet::new(), open: None, random: Vec::new() }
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
            random: Vec::new(),
        })
    }
    /// Whether this user may do anything with any file.
    pub fn is_root(&self) -> bool {
        bu_sys::user_ids().1 == 0
    }
    /// The name that a file of the list has here.
    pub fn here(&self, name: &[u8]) -> Vec<u8> {
        match &self.single {
            Some(single) => single.clone(),
            None => name.to_vec(),
        }
    }
    pub fn lost(&self, what: &str, name: &[u8], e: &io::Error) {
        self.say.lost(self.role, what, Some(&self.tree.full(name)), e);
    }
    /// The other form of the same: `failed to WHAT on "NAME": REASON`.
    pub fn failed(&self, what: &str, name: &[u8], e: &io::Error) {
        self.say.failed.store(1, std::sync::atomic::Ordering::Relaxed);
        let (reason, number) = (bu_sys::errno::reason(e), e.raw_os_error().unwrap_or(0));
        let name = self.tree.full(name);
        let text = format!("rsync: [{}] {what} \"{}\": {reason} ({number})\n", self.role, Shown(&name));
        self.say.error(text.as_bytes());
    }
    /// A path of NAME for the calls that take no open folder.
    pub fn reach(&mut self, name: &[u8]) -> io::Result<PathBuf> {
        let full = self.tree.full(name);
        let (dir, base) = Tree::split(name);
        let base = if base.is_empty() { b"." } else { base };
        Ok(attrs::reach(self.tree.folder(dir)?, base, || full))
    }

    /// The same for a name that is a folder at the sender. With --keep-dirlinks a link to a folder is as good.
    pub fn look_through(&mut self, name: &[u8]) -> io::Result<Option<Look>> {
        let look = self.look(name)?;
        if !self.o.keep_dirlinks || !look.is_some_and(|look| look.is_link()) {
            return Ok(look);
        }
        let there = fs::metadata(path(&self.tree.full(name))).map(Look::from);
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
            n => (time - look.time).abs() <= n,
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
        also(!file.is_link() && self.mode(name, file, Some(look)) != look.mode & 0o7777, item::MODE);
        also(o.owner && (self.root || o.fake_super) && file.uid != look.uid, item::USER);
        also(o.group && self.may_give(file.gid) && file.gid != look.gid, item::GROUP);
        also(o.atimes > 0 && !file.is_folder() && !file.is_link() && extra.atime != look.atime, item::ATIME);
        if o.acls || o.xattrs > 0 {
            if let Ok(at) = self.reach(name) {
                if o.acls && !file.is_link() {
                    let same = |default: bool, wanted: &Option<bu_rsync::attrs::Acl>| {
                        let whole = |mut acl: bu_rsync::attrs::Acl| {
                            if !default && acl != Default::default() {
                                // The mode says it where the list does not.
                                acl.group.get_or_insert((file.mode >> 3 & 7) as u8);
                                if !acl.named.is_empty() {
                                    acl.mask = None;
                                }
                            }
                            acl
                        };
                        let own = if o.fake_super { Ok(fake::acl(&at, default)) } else { attrs::acl(&at, default) };
                        own.is_ok_and(|own| whole(own) == whole(wanted.clone().unwrap_or_default()))
                    };
                    also(!same(false, &extra.attrs.access) || file.is_folder() && !same(true, &extra.attrs.default), item::ACL);
                }
                if o.xattrs > 0 {
                    also(!self.same_xattrs(&at, extra), item::XATTR);
                }
            }
        }
        flags
    }
    fn own_xattrs(&self, at: &std::path::Path) -> Vec<(Vec<u8>, Vec<u8>)> {
        let takes = |name: &[u8]| self.o.rules.attribute(crate::rules::Side::Receiver, name) != Some(false);
        attrs::xattrs(at, self.o.xattrs > 1, takes).unwrap_or_default()
    }
    fn same_xattrs(&self, at: &std::path::Path, extra: &Extra) -> bool {
        let own = self.own_xattrs(at);
        own.len() == extra.attrs.xattrs.len()
            && std::iter::zip(&own, &extra.attrs.xattrs).all(|((name, value), wanted)| {
                *name == wanted.name && value.len() == wanted.size && is_value(value, wanted)
            })
    }
    /// The numbers of the long values that the file at NAME does not have, and that were not asked for yet.
    pub fn wanted_values(&mut self, name: Option<&[u8]>, extra: &Extra) -> Vec<usize> {
        let mut lacks = self.lacks(name, extra);
        lacks.retain(|n| self.asked.insert(extra.attrs.xattrs[n - 1].value.clone()));
        lacks
    }
    /// The file at PATH in another folder has long values that the sender will not send.
    pub fn remember(&mut self, path: &[u8], extra: &Extra) {
        let Ok(at) = self.reach(path) else { return };
        let own = self.own_xattrs(&at);
        let mut known = crate::link::lock(&self.known);
        for wanted in extra.attrs.xattrs.iter().filter(|wanted| wanted.size > SHORT_VALUE) {
            if let Some((_, value)) = own.iter().find(|(name, value)| *name == wanted.name && is_value(value, wanted)) {
                known.insert(wanted.value.clone(), value.clone());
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
    /// Values came from the sender.
    pub fn learn(&self, extra: &Extra, values: Vec<(usize, Vec<u8>)>) {
        let mut known = crate::link::lock(&self.known);
        for (n, value) in values {
            if let Some(one) = n.checked_sub(1).and_then(|n| extra.attrs.xattrs.get(n)) {
                known.insert(one.value.clone(), value);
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
        &self, at: &std::path::Path, old: Option<&std::path::Path>, extra: &Extra,
    ) -> io::Result<()> {
        let own = self.own_xattrs(at);
        for wanted in &extra.attrs.xattrs {
            let mine = own.iter().find(|(name, _)| *name == wanted.name).map(|(_, value)| value);
            if mine.is_some_and(|value| value.len() == wanted.size && is_value(value, wanted)) {
                continue;
            }
            let known = crate::link::lock(&self.known).get(&wanted.value).filter(|_| wanted.size > SHORT_VALUE).cloned();
            let value = match known {
                Some(value) => value,
                None if wanted.size <= SHORT_VALUE => wanted.value.clone(),
                None => match attrs::xattr(old.unwrap_or(at), &wanted.name) {
                    Ok(value) if is_value(&value, wanted) => value,
                    // The receiver sets it when it comes.
                    _ if self.role == crate::generate::ROLE => continue,
                    result => result?,
                },
            };
            attrs::set_xattr(at, &wanted.name, &value)?;
        }
        for (name, _) in own.iter().filter(|(name, _)| !extra.attrs.xattrs.iter().any(|one| one.name == *name)) {
            attrs::remove_xattr(at, name)?;
        }
        Ok(())
    }

    /// Give NAME, which has the status LOOK, the attributes of FILE. MODE is the one it gets. The time of a
    /// folder is set when it is full, so TIMES says whether to do that now. With OLD the extended attributes are set too.
    #[allow(clippy::too_many_arguments)]
    pub fn set(
        &mut self, name: &[u8], file: &File, extra: &Extra, look: &Look, mode: u32, times: bool,
        old: Option<Option<&[u8]>>,
    ) -> bool {
        let o = self.o;
        let mut look = *look;
        if o.fake_super {
            return self.set_fake(name, file, &look, mode, times, extra, old);
        }
        let uid = (o.owner && self.root && file.uid != look.uid).then_some(file.uid);
        let gid = (o.group && self.may_give(file.gid) && file.gid != look.gid).then_some(file.gid);
        if uid.is_some() || gid.is_some() {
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
            }
        }
        let mut ok = true;
        if o.acls && !file.is_link() {
            let result = self.reach(name).and_then(|at| {
                let none = Default::default();
                attrs::set_acl(&at, extra.attrs.access.as_ref().unwrap_or(&none), mode, false)?;
                if file.is_folder() {
                    attrs::set_acl(&at, extra.attrs.default.as_ref().unwrap_or(&none), mode, true)?;
                }
                Ok(())
            });
            if let Err(e) = result {
                self.lost("set_acl: sys_acl_set_file", name, &e);
                ok = false;
            }
        }
        // The mask of an ACL can have changed the mode.
        let masked = o.acls && extra.attrs.access.is_some();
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
    pub fn set_time(&mut self, name: &[u8], file: &File, extra: &Extra, look: &Look) -> bool {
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
                let mut access = extra.attrs.access.clone();
                if let Some(acl) = access.as_mut().filter(|acl| !acl.named.is_empty()) {
                    acl.mask.get_or_insert((mode >> 3 & 7) as u8);
                }
                fake::set_acl(&at, access.as_ref(), false)?;
                if file.is_folder() {
                    fake::set_acl(&at, extra.attrs.default.as_ref(), true)?;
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
        if file.kind() == list::SOCKET && cfg!(not(target_os = "linux")) {
            return Err(ErrorKind::Unsupported.into());
        }
        self.tree_at(name, |entry| entry.make_node(mode, device as _))
    }
    /// A name in the folder of NAME, or in --temp-dir, that nothing has. MAKE tries it.
    pub fn temporary<T>(
        &mut self, name: &[u8], mut make: impl FnMut(&mut Self, &[u8]) -> io::Result<T>,
    ) -> Result<(Vec<u8>, T), (Vec<u8>, io::Error)> {
        let (dir, base) = Tree::split(name);
        let dir = match &self.o.temp_dir {
            Some(temp) => temp.clone(),
            None => dir.to_vec(),
        };
        // The name can already look like that, and a long one is cut.
        let base = base.strip_prefix(b".").unwrap_or(base);
        let mut base = &base[..base.len().min(LONGEST - RANDOM - 2)];
        while base.last().is_some_and(|b| *b >= 0x80) && base.len() == LONGEST - RANDOM - 2 {
            base = &base[..base.len() - 1];
        }
        // In a folder for these files alone, they need not be hidden.
        let dot = if self.o.temp_dir.is_some() { &b""[..] } else { b"." };
        let shape = |random: &[u8]| {
            let file = [dot, base, b".", random].concat();
            if dir.is_empty() { file } else { [&dir[..], b"/", &file].concat() }
        };
        for _ in 0..100 {
            if self.random.len() < RANDOM {
                self.random.resize(RANDOM * 32, 0);
                let _ = bu_sys::random_bytes(&mut self.random);
            }
            let mut random = self.random.split_off(self.random.len() - RANDOM);
            random.iter_mut().for_each(|b| *b = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789"[usize::from(*b) % 62]);
            let new = shape(&random);
            match make(self, &new) {
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err((new, e)),
                Ok(made) => return Ok((new, made)),
            }
        }
        Err((shape(b"XXXXXX"), ErrorKind::AlreadyExists.into()))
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
    /// Put something in the place of NAME in one step, so that there is always the old one or the new one.
    pub fn replace(
        &mut self, name: &[u8], mut make: impl FnMut(&mut Self, &[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        match self.temporary(name, |at, new| make(at, new)) {
            Ok((new, ())) => self.rename(&new, name).inspect_err(|_| drop(self.tree_at(&new, |entry| entry.remove(false)))),
            Err((_, e)) => Err(e),
        }
    }

    /// Where --partial-dir keeps what came of NAME.
    pub fn partial(&self, name: &[u8]) -> Option<Vec<u8>> {
        let partial = self.o.partial_dir.as_ref()?;
        let (dir, base) = Tree::split(name);
        Some(match dir {
            _ if partial.starts_with(b"/") => [partial, &b"/"[..], base].concat(),
            b"" => [partial, &b"/"[..], base].concat(),
            dir => [dir, b"/", partial, b"/", base].concat(),
        })
    }
    /// Move a whole file to where --delay-updates keeps it until the end.
    pub fn delay(&mut self, temp: &[u8], name: &[u8]) -> bool {
        let Some(to) = self.partial(name) else { return false };
        let _ = self.tree_at(Tree::split(&to).0, |entry| entry.create_directory(0o700));
        if let Err(e) = self.rename(temp, &to) {
            let what = format!("rename \"{}\" ->", Shown(&self.tree.full(temp)));
            self.lost(&what, &to, &e);
            let _ = self.tree_at(temp, |entry| entry.remove(false));
            return false;
        }
        true
    }
    /// The same for a file that is a hard link to KEPT, which waits there.
    pub fn link_kept(&mut self, kept: &[u8], name: &[u8]) -> io::Result<()> {
        let Some(to) = self.partial(name) else { return Ok(()) };
        let _ = self.tree_at(Tree::split(&to).0, |entry| entry.create_directory(0o700));
        self.replace(&to, |place, new| place.link(kept, new))
    }
    /// Keep the part of a file that came, for the next run.
    pub fn keep(&mut self, temp: &[u8], name: &[u8], file: &File, extra: &Extra) -> bool {
        let old = self.look(name).ok().flatten().filter(Look::is_file);
        let Ok(Some(now)) = self.look(temp) else { return false };
        let mode = self.mode(name, file, old.as_ref());
        self.set(temp, file, extra, &now, mode, false, None);
        let to = match self.partial(name) {
            Some(to) => {
                let _ = self.tree_at(Tree::split(&to).0, |entry| entry.create_directory(0o700));
                to
            }
            None => {
                // Such a time says that the file is not whole, so that nothing passes over it.
                let _ = self.tree_at(temp, |entry| entry.set_times(OMIT, (0, 0)));
                name.to_vec()
            }
        };
        self.rename(temp, &to).is_ok()
    }
    /// What was kept is not needed any more, and its folder goes with the last file.
    pub fn forget_partial(&mut self, name: &[u8]) {
        if let Some(partial) = self.partial(name) {
            if self.tree_at(&partial, |entry| entry.remove(false)).is_ok() {
                self.forget_folder(&partial);
            }
        }
    }
    /// The file KEPT is gone, and so its folder can go if it was the last one.
    pub fn forget_folder(&mut self, kept: &[u8]) {
        if !kept.starts_with(b"/") {
            let dir = Tree::split(kept).0;
            self.tree.forget(dir);
            let _ = self.tree_at(dir, |entry| entry.remove(true));
        }
    }
    /// A new file is whole, and goes in the place of the old one.
    pub fn arrive(&mut self, temp: &[u8], name: &[u8]) -> bool {
        if self.o.backup && self.look(name).is_ok_and(|look| look.is_some()) && !self.back_up(name, true) {
            let _ = self.tree_at(temp, |entry| entry.remove(false));
            return false;
        }
        let result = self.rename(temp, name).or_else(|e| {
            if e.kind() != ErrorKind::CrossesDevices {
                return Err(e);
            }
            self.copy(temp, name)?;
            self.tree_at(temp, |entry| entry.remove(false))
        });
        if let Err(e) = result {
            let full = self.tree.full(temp);
            let what = format!("rename \"{}\" ->", Shown(&full));
            self.lost(&what, name, &e);
            let _ = self.tree_at(temp, |entry| entry.remove(false));
            return false;
        }
        true
    }
    /// The path of NAME in the folder N of --compare-dest and the like.
    pub fn elsewhere(&self, n: usize, name: &[u8]) -> Vec<u8> {
        match bare(self.o.others.get(n).map_or(b"", |dir| dir)) {
            b"/" => [b"/", name].concat(),
            dir => [dir, b"/", name].concat(),
        }
    }
    /// Make NAME with the content of the file FROM and the attributes of the list.
    pub fn take(&mut self, from: &[u8], name: &[u8], file: &File, extra: &Extra) -> io::Result<()> {
        let mut data = self.tree_at(from, |entry| entry.open_read_nofollow())?;
        let made = self.temporary(name, |at, new| at.tree_at(new, |entry| entry.create_new(0o600)));
        let (new, mut copy) = made.map_err(|(_, e)| e)?;
        let result = (|| {
            io::copy(&mut data, &mut copy)?;
            let look = Look::from(copy.metadata()?);
            drop(copy);
            let mode = self.mode(name, file, None);
            self.set(&new, file, extra, &look, mode, true, Some(Some(from)));
            self.rename(&new, name)
        })();
        result.inspect_err(|_| drop(self.tree_at(&new, |entry| entry.remove(false))))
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
    pub fn copy_backup(&mut self, name: &[u8]) {
        let to = self.backup_name(name);
        if let Err(e) = self.backup_folders(name).and_then(|()| self.copy(name, &to)) {
            self.lost("make_backup: copy", name, &e);
        }
    }
    pub fn lost_link(&self, name: &[u8], extra: &Extra, e: &io::Error) {
        let full = self.tree.full(name);
        self.say.lost(self.role, &format!("symlink \"{}\" ->", Shown(&full)), Some(&extra.target), e);
    }
    pub fn lost_hard_link(&self, name: &[u8], to: &[u8], e: &io::Error) {
        let full = self.tree.full(name);
        self.lost(&format!("link \"{}\" =>", Shown(&full)), to, e);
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
        let ends = folder.iter().enumerate().filter(|(_, b)| **b == b'/').map(|(at, _)| at).chain([folder.len()]);
        for end in ends.filter(|end| *end > 0) {
            let step = &folder[..end];
            match self.tree_at(step, |entry| entry.create_directory(0o777)) {
                Ok(()) if step.len() > dir.len() => {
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
                _ => {}
            }
        }
        self.backups.clear();
        self.backups.push(folder);
        Ok(())
    }
    /// Move what is at NAME to its backup, or, if it KEEPS its place, give it a second name there.
    pub fn back_up(&mut self, name: &[u8], keeps: bool) -> bool {
        let to = self.backup_name(name);
        if let (Ok(Some(old)), Ok(Some(there))) = (self.look(name), self.look(&to)) {
            if old.is_same(&there) {
                // It is its own backup, by another name, or by another path.
                if old.links == 1 {
                    self.say.io_error.fetch_or(crate::say::IO_VANISHED, std::sync::atomic::Ordering::Relaxed);
                    let text = format!("file has vanished: \"{}\"\n", Shown(&self.tree.full(name)));
                    self.say.error(text.as_bytes());
                    return true;
                }
                if keeps {
                    return true;
                }
            }
        }
        let result = self.backup_folders(name).and_then(|()| {
            if keeps {
                let made = self.replace(&to, |at, new| at.link(name, new));
                return made.or_else(|_| self.copy(name, &to));
            }
            if let Ok(Some(old)) = self.look(&to) {
                if old.is_folder() {
                    self.tree_at(&to, |entry| entry.remove(true))?;
                }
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
        self.tell_backup(name);
        true
    }
    pub fn tell_backup(&self, name: &[u8]) {
        if self.o.info[info::BACKUP] > 0 {
            let to = self.backup_name(name);
            self.say.line(format_args!("backed up {} to {}", Shown(name), Shown(&to)));
        }
    }
    /// Copy a file of this computer, with its attributes.
    pub fn copy(&mut self, name: &[u8], to: &[u8]) -> io::Result<()> {
        let mut data = self.tree_at(name, |entry| entry.open_read_nofollow())?;
        let look = Look::from(data.metadata()?);
        if !look.is_file() {
            return Err(ErrorKind::Unsupported.into());
        }
        let made = self.temporary(to, |at, new| at.tree_at(new, |entry| entry.create_new(0o600)));
        let (new, mut copy) = made.map_err(|(_, e)| e)?;
        let result = (|| {
            io::copy(&mut data, &mut copy)?;
            if self.root {
                self.tree_at(&new, |entry| entry.set_owner_nofollow(look.uid, look.gid))?;
            }
            bu_sys::Found::from(&copy).set_mode(look.mode & 0o7777)?;
            self.tree_at(&new, |entry| entry.set_times(OMIT, (look.time, look.nanos.into())))?;
            self.rename(&new, to)
        })();
        result.inspect_err(|_| drop(self.tree_at(&new, |entry| entry.remove(false))))
    }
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
    let full = absolute(dest);
    let dest = if dest.is_empty() { b"." } else { dest };
    let failed = |code: u8, place: &'static str, what: &str, full: &[u8], e: &io::Error| {
        let (reason, number) = (bu_sys::errno::reason(e), e.raw_os_error().unwrap_or(0));
        let text = format!("rsync: [{ROLE}] {what} \"{}\" failed: {reason} ({number})", Shown(full));
        Quit::saying(code, place, text).of(ROLE)
    };
    let open = |name: &[u8], full: Vec<u8>| -> io::Result<Tree> {
        let mut tree = Tree::trusted(name.to_vec(), o.keep_dirlinks || o.no_implied && o.is_relative())?;
        tree.path = full;
        tree.enter()?;
        Ok(tree)
    };
    let there = fs::metadata(path(dest)).map(Look::from);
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
    let slash = dest.ends_with(b"/");
    let mut cut = dest;
    while cut.len() > 1 && cut.ends_with(b"/") {
        cut = &cut[..cut.len() - 1];
    }
    if let Err(e) = &there {
        if e.kind() != ErrorKind::NotFound {
            let (name, reason, number) = (Shown(&full), bu_sys::errno::reason(e), e.raw_os_error().unwrap_or(0));
            let text = format!("rsync: [{ROLE}] ERROR: cannot stat destination \"{name}\": {reason} ({number})");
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
            let missing = |end: &usize| fs::metadata(path(&parent[..*end])).is_err();
            let count = ends.chain([parent.len()]).filter(|end| *end > 0 && missing(end)).count();
            if !o.dry && count > 0 {
                fs::create_dir_all(path(parent)).map_err(|e| failed(11, "main.c(808)", "mkdir", &absolute(parent), &e))?;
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
                fs::create_dir(path(cut))
                    .or_else(|e| if e.kind() == ErrorKind::AlreadyExists { Ok(()) } else { Err(e) })
                    .map_err(|e| failed(11, "main.c(808)", "mkdir", &full, &e))?;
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
