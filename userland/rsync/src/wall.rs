//! The wall around the folder of a daemon's module. Behind it every path begins at that folder, whether it has a
//! slash at its beginning or not, and it is walked name by name from there with open folders, so that no `..` and no
//! symbolic link leads out, whoever changes the folders meanwhile. All that opens a path goes through here or `trust`.
use crate::{
    attrs::Look,
    rules::{Ask, Rules, Scope, Side},
    say::{Say, Shown, IO_ANY},
    source::absolute,
    tree::Tree,
    trust::{self, folder, parts, target, MOST},
};
use bu_rsync::list::{FOLDER, LINK};
use bu_sys::Entry;
use std::{
    collections::HashMap,
    fs::File,
    io::{self, ErrorKind, Read},
    sync::{atomic::Ordering::Relaxed, Arc, Mutex, OnceLock, PoisonError},
};

/// What a system says of a name that is not there, and of a folder that is none.
const NOTHING: i32 = 2;
const NO_FOLDER: i32 = 20;

/// The error for what is hidden: the same as for what is not there.
pub fn nothing() -> io::Error {
    io::Error::from_raw_os_error(NOTHING)
}
struct Wall {
    top: Arc<File>,
    /// The system holds this process in the same folder, so a link that begins at the root begins there.
    rooted: bool,
    /// What the configuration hides, and the path of the folder for the patterns that begin at the root.
    rules: Rules,
    path: Vec<u8>,
    /// The rules of the files in each folder that somebody asked for.
    scopes: Mutex<HashMap<Vec<u8>, Found>>,
    /// Who hears that one of them is wrong.
    say: OnceLock<Arc<Say>>,
}
/// What the files with rules in a folder, and in those above it, say. Without all of them nobody knows what is hidden.
type Found = Result<Option<Arc<Scope>>, ()>;
impl Wall {
    /// The rules for what is in the folder NAME. They stay as they were when this process first asked, whatever becomes of
    /// their files.
    fn scope(&self, name: &[u8]) -> Found {
        let mut known = self.scopes.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = known.get(name) {
            return found.clone();
        }
        let mut found = Ok(None);
        let ends = name.iter().enumerate().filter(|(_, b)| **b == b'/').map(|(at, _)| at);
        for end in [0].into_iter().chain(ends).chain([name.len()]) {
            let folder = &name[..end];
            if let Some(here) = known.get(folder) {
                found = here.clone();
                continue;
            }
            found = found.and_then(|up| self.enter(up.as_ref(), folder));
            known.insert(folder.to_vec(), found.clone());
        }
        found
    }
    fn enter(&self, up: Option<&Arc<Scope>>, name: &[u8]) -> Found {
        let path = if name.is_empty() { self.path.clone() } else { [self.path.strip_suffix(b"/").unwrap_or(&self.path), b"/", name].concat() };
        let what = match self.rules.enter(up, &path, name) {
            Ok(scope) => {
                let unread = scope.iter().flat_map(|scope| scope.unread()).next();
                let what = unread.map(|(file, number)| format!("{}: {}", Shown(file), crate::daemon::reason(&io::Error::from_raw_os_error(*number))));
                let Some(what) = what else { return Ok(scope) };
                what
            }
            Err(quit) => quit.said,
        };
        if let Some(say) = self.say.get() {
            say.log(format!("rsync: the rules of a folder cannot be read, and all in it is hidden: {what}").as_bytes());
            say.error(b"rsync: the rules of a folder in this module cannot be read\n");
            say.failed.store(1, Relaxed);
            say.io_error.fetch_or(IO_ANY, Relaxed);
        }
        Err(())
    }
}
static WALL: OnceLock<Wall> = OnceLock::new();

/// From now on, this process serves only what is in the folder TOP, which is at PATH, and what RULES do not hide.
pub fn build(top: File, rooted: bool, rules: Rules, path: Vec<u8>) {
    let rules = rules.of_module();
    let _ = WALL.set(Wall { top: Arc::new(top), rooted, rules, path, scopes: Mutex::default(), say: OnceLock::new() });
}
/// SAY hears that a file with rules is wrong.
pub fn tells(say: Arc<Say>) {
    WALL.get().map(|wall| wall.say.set(say));
}
/// The text of the file NAME, whose path begins with that of the module's folder, and what it is, for the rules of the
/// module. They hide nothing from themselves.
pub fn own_file(name: &[u8]) -> io::Result<(Vec<u8>, Look)> {
    let wall = WALL.get().ok_or_else(nothing)?;
    let name = name.strip_prefix(&wall.path[..]).ok_or_else(nothing)?;
    let mut text = Vec::new();
    let file = go(name, To::End, true, true)?.entry().open_read_nofollow()?;
    let it = file.metadata()?.into();
    match file.take(MOST + 1).read_to_end(&mut text)? as u64 > MOST {
        true => Err(ErrorKind::FileTooLarge.into()),
        false => Ok((text, it)),
    }
}
pub fn stands() -> bool {
    WALL.get().is_some()
}
/// Whether the module says that there is nothing at WAY, a path without links from its folder on. The folders on the
/// way are for the caller.
pub fn hides(way: &[u8], folder: bool) -> bool {
    let Some(wall) = WALL.get().filter(|wall| !wall.rules.is_empty()) else { return false };
    let name = way.strip_prefix(b"/").unwrap_or(way);
    if name.is_empty() {
        return false;
    }
    let Ok(scope) = (if wall.rules.has_files() { wall.scope(Tree::split(name).0) } else { Ok(None) }) else { return true };
    let ask = |side| Ask { side, root: &wall.path, scope: scope.as_ref(), dying: false, excluded: false };
    [Side::Sender, Side::Receiver].into_iter().any(|side| !wall.rules.takes(&ask(side), name, folder))
}
/// The same where it is not known whether WAY is a folder.
pub fn hides_both(way: &[u8]) -> bool {
    hides(way, false) && hides(way, true)
}
/// The same for a folder that somebody names, with all on the way to it.
pub fn hides_any(name: &[u8]) -> bool {
    let way = absolute(name);
    let ends = way.iter().enumerate().filter(|(at, b)| **b == b'/' && *at > 0).map(|(at, _)| at).chain([way.len()]);
    ends.into_iter().any(|end| hides(&way[..end], true))
}

/// The end of a path: the folders on the way to it, and what is not one of them. A name that is not there is one, too.
pub struct Spot {
    top: Arc<File>,
    held: Vec<(Vec<u8>, File)>,
    rest: Vec<Vec<u8>>,
}
impl Spot {
    fn here(&self) -> &File {
        self.held.last().map_or(&*self.top, |(_, file)| file)
    }
    pub fn entry(&self) -> Entry<'_> {
        Entry { parent: Some(self.here()), name: crate::tree::path(self.rest.first().map_or(b".", |base| base)) }
    }
    /// The path without links.
    pub fn way(&self) -> Vec<u8> {
        let names = self.held.iter().map(|(name, _)| name).chain(&self.rest);
        names.fold(Vec::new(), |way, name| [&way[..], b"/", name].concat())
    }
    /// The last folder on the way, and the name in it.
    pub fn split(self) -> io::Result<(File, Vec<u8>)> {
        let base = self.rest.first().map_or(b".".to_vec(), Vec::clone);
        Ok((self.here().try_clone()?, base))
    }
    /// The last folder on the way, and its path, if the path ends with it.
    fn folder(self) -> io::Result<(File, Vec<u8>)> {
        if !self.rest.is_empty() {
            let number = if self.entry().status().is_ok() { NO_FOLDER } else { NOTHING };
            return Err(io::Error::from_raw_os_error(number));
        }
        let way = self.way();
        let file = self.held.into_iter().next_back().map_or_else(|| self.top.try_clone(), |(_, file)| Ok(file))?;
        Ok((file, way))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum To {
    /// What the path says, and a link itself.
    Name,
    /// What a link at the end leads to.
    End,
    /// The same, and the path can be one that is not there yet. A folder at its end is on the way.
    Far,
}
/// Follow NAME behind the wall. CHECKED says that a link is followed only if root or this user made it, and ALL that
/// nothing is hidden.
fn go(name: &[u8], to: To, checked: bool, all: bool) -> io::Result<Spot> {
    let error = |number| Err(io::Error::from_raw_os_error(number));
    let Some(wall) = WALL.get() else { return error(NOTHING) };
    let mut spot = Spot { top: wall.top.clone(), held: Vec::new(), rest: Vec::new() };
    let mut left = parts(&absolute(name));
    // A slash behind a name says that it has to be a folder.
    let slash = name.ends_with(b"/") && to != To::Far;
    let to = if slash { To::End } else { to };
    let mut links = 0;
    while let Some(part) = left.pop() {
        let last = left.is_empty();
        if !spot.rest.is_empty() {
            match &part[..] {
                b".." => drop(spot.rest.pop()),
                _ => spot.rest.push(part),
            }
            continue;
        }
        if part == b".." {
            if spot.held.pop().is_none() && !wall.rooted {
                return error(bu_sys::errno::ELOOP);
            }
            continue;
        }
        let way = [&spot.way()[..], b"/", &part].concat();
        if !all && hides_both(&way) {
            return error(NOTHING);
        }
        let entry = Entry { parent: Some(spot.here()), name: crate::tree::path(&part) };
        let old = match entry.status() {
            Err(e) if e.kind() == ErrorKind::NotFound && (last || to == To::Far) => {
                spot.rest.push(part);
                continue;
            }
            old => old?,
        };
        match Look::from(old).kind() {
            kind if !all && hides(&way, kind == FOLDER) => return error(NOTHING),
            LINK if !last || to != To::Name => {
                let target = target(&entry, &old, &mut links, checked)?;
                if target.starts_with(b"/") {
                    if !wall.rooted {
                        // One that was changed when it came leads nowhere.
                        return error(if target.starts_with(crate::source::MUNGED) { NOTHING } else { bu_sys::errno::ELOOP });
                    }
                    spot.held.clear();
                }
                left.extend(parts(&target));
            }
            kind if last && !(to == To::Far && kind == FOLDER) => spot.rest.push(part),
            _ => {
                let next = folder(&entry, false)?;
                spot.held.push((part, next));
            }
        }
    }
    if slash && !spot.rest.is_empty() && spot.entry().status().is_ok_and(|it| Look::from(it).kind() != FOLDER) {
        return error(NO_FOLDER);
    }
    Ok(spot)
}

/// Where NAME is, and with FOLLOW where it leads to.
pub fn find(name: &[u8], follow: bool, checked: bool) -> io::Result<Spot> {
    go(name, if follow { To::End } else { To::Name }, checked, false)
}
pub fn open_folder(name: &[u8], checked: bool) -> io::Result<(File, Vec<u8>)> {
    go(name, To::Far, checked, false)?.folder()
}
/// The same as `trust::far`: the way from the folder START to NAME, as far as it is there.
pub fn far(start: &File, name: &[u8]) -> io::Result<trust::Way> {
    let look = |file: &File| file.metadata().map(Look::from);
    let spot = go(name, To::Far, true, false)?;
    let begin = look(start)?;
    let mut inside = look(&spot.top)?.is_same(&begin).then_some(0);
    for (n, (_, file)) in spot.held.iter().enumerate() {
        if look(file)?.is_same(&begin) {
            inside = Some(n + 1);
        }
    }
    Ok(match inside {
        Some(at) => {
            let real = spot.held[..at].iter().fold(Vec::new(), |way, (name, _)| [&way[..], b"/", name].concat());
            let parts = spot.held.into_iter().skip(at).map(|(name, _)| name).chain(spot.rest).collect();
            trust::Way { from: start.try_clone()?, real, parts, inside: Some(Vec::new()) }
        }
        None => {
            let parts = spot.rest.clone();
            let (from, real) = Spot { rest: Vec::new(), ..spot }.folder()?;
            trust::Way { from, real, parts, inside: None }
        }
    })
}
