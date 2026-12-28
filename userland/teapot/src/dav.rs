//! Files that clients write and delete, as ngx_http_dav_module has it: a part of RFC 4918. It is
//! off for every method that dav_methods does not name.
use crate::{
    conf::{Level, Strip},
    log::{cause, failure, shown},
    request::{decode_path, encode, hex, host_name, Escaped, Length},
    serve::{as_path, is_unsafe, Exchange, Location, Outcome, Reply},
    spool::{new_file, unused, Held},
};
#[cfg(not(test))]
use bu_sys::server::rename_exclusive;
#[cfg(not(test))]
use std::fs::hard_link;
use std::{
    collections::HashMap,
    fs::{self, DirBuilder, File, OpenOptions, Permissions},
    io::{self, ErrorKind},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

/// The methods as bits.
pub mod methods {
    pub const PUT: u8 = 1;
    pub const DELETE: u8 = 2;
    pub const MKCOL: u8 = 4;
    pub const COPY: u8 = 8;
    pub const MOVE: u8 = 16;
}
use methods::*;
pub const METHODS: [(&str, u8); 6] = [
    ("off", 0),
    ("put", PUT),
    ("delete", DELETE),
    ("mkcol", MKCOL),
    ("copy", COPY),
    ("move", MOVE),
];

/// What a method leads to. The error is a code.
type Result<T> = std::result::Result<T, u16>;

/// The answer to a method that dav_methods names, or nothing for others.
pub fn answer(x: &mut Exchange) -> Option<Outcome> {
    let is_same = |(name, _): &&(&str, _)| name.to_ascii_uppercase().as_bytes() == x.method;
    let method = METHODS.iter().find(is_same)?.1 & x.settings().dav_methods;
    let result = match method {
        PUT => put(x),
        DELETE => delete(x),
        MKCOL => make_folder(x),
        COPY => transfer(x, false),
        MOVE => transfer(x, true),
        _ => return None,
    };
    Some(result.unwrap_or_else(Outcome::Status))
}

fn put(x: &mut Exchange) -> Result<Outcome> {
    let path = x.path.clone();
    if path.ends_with(b"/") {
        return Err(x.refused(409, "cannot PUT to a collection"));
    }
    if x.request.field("content-range").is_some() {
        return Err(x.refused(501, "PUT with range is unsupported"));
    }
    if x.request.body == Length::Nothing || x.has_lost_body() {
        return Err(x.refused(500, "PUT request without its body"));
    }
    if !x.is_uploaded {
        return Ok(x.await_upload());
    }
    let file = file(x, &path)?;
    let found = fs::metadata(as_path(&file));
    let result = match &found {
        Ok(found) if found.is_dir() => Err(is_folder()),
        _ => store(x, &file),
    };
    if let Err(error) = result {
        let code = match error.kind() {
            ErrorKind::IsADirectory => 409,
            _ => 500,
        };
        return Err(not_created(x, &file, &error, code));
    }
    Ok(match found {
        Ok(_) => Outcome::Reply(empty(204)),
        Err(_) => created(x, &path),
    })
}
/// Have the body of the request in place of a file, at once and as a whole.
fn store(x: &mut Exchange, file: &[u8]) -> io::Result<()> {
    let settings = x.settings();
    let mode = settings.dav_access;
    if settings.create_full_put_path {
        make_parents(file, folder_mode(mode))?;
    }
    let date = x.request.field("date").and_then(bu_http::date::parse);
    let time = date.and_then(|date| u64::try_from(date).ok());
    let time = time.map(|seconds| SystemTime::UNIX_EPOCH + Duration::from_secs(seconds));
    if let Some((from, name)) = x.upload.take_name()? {
        dress(from, mode, time)?;
        match name.become_file(file) {
            // The folder for bodies is on another disk.
            Err(error) if error.kind() == ErrorKind::CrossesDevices => (),
            result => return result,
        }
    }
    let (new, name) = new_file(&beside(file))?;
    x.upload.write_to(&new)?;
    dress(&new, mode, time)?;
    name.become_file(file)
}

fn delete(x: &mut Exchange) -> Result<Outcome> {
    have_no_body(x, "DELETE with body is unsupported")?;
    let path = x.path.clone();
    let is_folder = path.ends_with(b"/");
    let depth = path.iter().filter(|byte| **byte == b'/').count();
    if depth - usize::from(is_folder) < x.settings().min_delete_depth {
        return Err(x.refused(409, &format!("insufficient URI depth:{depth} to DELETE")));
    }
    let file = file(x, &path)?;
    let found = fs::symlink_metadata(as_path(&file));
    let found = found.map_err(|error| not_found(x, &file, &error, 409))?;
    if found.is_dir() && !is_folder {
        let text = failure("DELETE", &file, &self::is_folder());
        return Err(x.refused(409, &text));
    }
    match (is_folder, depth_field(x)) {
        (_, Some(Depth::All)) | (false, Some(Depth::One)) => (),
        (true, _) => return Err(x.refused(400, "\"Depth\" header must be infinity")),
        (false, _) => return Err(x.refused(400, "\"Depth\" header must be 0 or infinity")),
    }
    if is_folder && x.is_root(&path) {
        return Err(is_root(x, &file));
    }
    remove(as_path(bare(&file))).map_err(|error| {
        let (code, level): (u16, _) = match error.kind() {
            ErrorKind::PermissionDenied if !is_folder => (403, Level::Error),
            ErrorKind::NotFound => (404, Level::Error),
            _ => (500, Level::Crit),
        };
        x.log(level, &failure("unlink()", bare(&file), &error));
        code
    })?;
    Ok(Outcome::Reply(empty(204)))
}

fn make_folder(x: &mut Exchange) -> Result<Outcome> {
    have_no_body(x, "MKCOL with body is unsupported")?;
    let path = x.path.clone();
    if !path.ends_with(b"/") {
        return Err(x.refused(409, "MKCOL can create a collection only"));
    }
    let file = file(x, &path)?;
    let mode = folder_mode(x.settings().dav_access);
    let made = DirBuilder::new().mode(mode).create(as_path(bare(&file)));
    made.map_err(|error| {
        let (code, level): (u16, _) = match error.kind() {
            ErrorKind::AlreadyExists => (405, Level::Error),
            ErrorKind::NotFound | ErrorKind::NotADirectory => (409, Level::Error),
            ErrorKind::PermissionDenied => (403, Level::Error),
            _ => (500, Level::Crit),
        };
        x.log(level, &failure("mkdir()", bare(&file), &error));
        code
    })?;
    Ok(created(x, &path))
}

/// COPY and MOVE.
fn transfer(x: &mut Exchange, moves: bool) -> Result<Outcome> {
    have_no_body(x, "COPY and MOVE with body are unsupported")?;
    let to = destination(x)?;
    let path = x.path.clone();
    let is_folder = path.ends_with(b"/");
    if is_folder != to.ends_with(b"/") {
        let (path, to) = (shown(&path), shown(&to));
        let text = "should be either collections or non-collections";
        let text = format!("both URI \"{path}\" and \"Destination\" URI \"{to}\" {text}");
        return Err(x.refused(409, &text));
    }
    let is_bare = match depth_field(x) {
        Some(Depth::All) => false,
        Some(Depth::One) if !moves => true,
        _ if moves => return Err(x.refused(400, "\"Depth\" header must be infinity")),
        _ => return Err(x.refused(400, "\"Depth\" header must be 0 or infinity")),
    };
    let overwrites = match x.request.field("overwrite") {
        None | Some(b"T" | b"t") => true,
        Some(b"F" | b"f") => false,
        Some(word) => {
            let text = format!(
                "client sent invalid \"Overwrite\" header: \"{}\"",
                shown(word)
            );
            return Err(x.refused(400, &text));
        }
    };
    let (file, target) = (file(x, &path)?, file(x, &to)?);
    let verb = if moves { "MOVE" } else { "COPY" };
    let old = match fs::symlink_metadata(as_path(bare(&target))) {
        Ok(old) => Some(old),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(not_found(x, &target, &error, 404)),
    };
    if let Some(old) = &old {
        if old.is_dir() && !is_folder {
            let (path, to) = (shown(&path), shown(&to));
            let text = format!("\"{path}\" could not be {verb}ed to collection \"{to}\"");
            return Err(x.refused(409, &text));
        }
        if !overwrites {
            let error = io::Error::from_raw_os_error(17);
            return Err(not_created(x, bare(&target), &error, 412));
        }
    }
    let found = fs::symlink_metadata(as_path(&file));
    let found = found.map_err(|error| not_found(x, &file, &error, 404))?;
    // A copy is one of what a link leads to.
    let is_dir = found.is_dir() || !moves && as_path(&file).is_dir();
    if is_dir && !is_folder {
        return Err(x.refused(400, &format!("\"{}\" is collection", shown(&path))));
    }
    if is_folder {
        if moves && x.is_root(&path) {
            return Err(is_root(x, &file));
        }
        if x.is_root(&to) {
            return Err(is_root(x, &target));
        }
    }
    let ways = Ways {
        from: as_path(bare(&file)),
        to: as_path(bare(&target)),
        old: old.as_ref(),
        is_folder,
        is_bare,
        moves,
        overwrites,
    };
    let mut notes = Vec::new();
    let result = ways.go(&mut notes);
    for text in notes {
        x.log(Level::Crit, &text);
    }
    match result {
        Ok(true) if is_folder => Ok(Outcome::Reply(empty(201))),
        Ok(true) => Ok(Outcome::Reply(empty(204))),
        Ok(false) => {
            let (file, target) = (shown(&file), shown(&target));
            let text = format!("\"{file}\" and \"{target}\" are the same, or one is in the other");
            Err(x.refused(403, &text))
        }
        Err(error) if !overwrites && error.kind() == ErrorKind::AlreadyExists => {
            Err(not_created(x, bare(&target), &error, 412))
        }
        Err(error) => {
            let code = match error.kind() {
                ErrorKind::NotFound | ErrorKind::NotADirectory if is_folder => 404,
                ErrorKind::PermissionDenied if is_folder => 403,
                _ => 500,
            };
            let level = if code == 500 {
                Level::Crit
            } else {
                Level::Error
            };
            let (file, target) = (shown(bare(&file)), shown(bare(&target)));
            let text = format!(
                "{verb} \"{file}\" to \"{target}\" failed ({})",
                cause(&error)
            );
            x.log(level, &text);
            Err(code)
        }
    }
}
/// The path that the client names as the other end. It is one on this server, and in the
/// location that the request is in: another one can have other rules, or files that another
/// server runs.
fn destination(x: &mut Exchange) -> Result<Vec<u8>> {
    let Some(field) = x.request.field("destination").map(<[u8]>::to_vec) else {
        return Err(x.refused(400, "client sent no \"Destination\" header"));
    };
    let name = shown(&field);
    let invalid = format!("client sent invalid \"Destination\" header: \"{name}\"");
    let path = match field.starts_with(b"/") {
        true => &field[..],
        false => {
            let scheme = [x.link.scheme(), b"://"].concat();
            let rest = field.strip_prefix(&scheme[..]).unwrap_or_default();
            let Some(slash) = rest.iter().position(|byte| *byte == b'/') else {
                return Err(x.refused(400, &invalid));
            };
            // The port is that of whoever stands before this server.
            let host = host_name(&rest[..slash]);
            if host.is_none() || host != x.request.host {
                let text = "is handled by different repository than the source URI";
                return Err(x.refused(400, &format!("\"Destination\" URI \"{name}\" {text}")));
            }
            &rest[slash..]
        }
    };
    let path = path.split(|byte| *byte == b'?').next().unwrap_or_default();
    let is_encoded = |at: usize| path[at] != b'%' || hex(&path[at + 1..]).is_some();
    let mut to = Vec::new();
    let is_whole = (0..path.len()).all(is_encoded);
    if is_whole && is_unsafe(&crate::request::decode(path)) {
        x.log(Level::Error, &format!("unsafe URI \"{name}\" was detected"));
        return Err(x.refused(400, &invalid));
    }
    if !is_whole || !decode_path(path, x.settings().merge_slashes, &mut to) {
        return Err(x.refused(400, &invalid));
    }
    if matches!(x.settings().root.strip, Strip::Whole) {
        let text = "COPY and MOVE have no other end in a location with a pattern and an alias";
        return Err(x.refused(403, text));
    }
    if !x.is_beside(&to) {
        let text = format!("\"Destination\" URI \"{name}\" is in another location");
        return Err(x.refused(403, &text));
    }
    Ok(to)
}

/// How much below a folder a request is about.
enum Depth {
    One,
    Children,
    All,
}
fn depth_field(x: &Exchange) -> Option<Depth> {
    Some(match x.request.field("depth") {
        None | Some(b"infinity") => Depth::All,
        Some(b"0") => Depth::One,
        Some(b"1") => Depth::Children,
        Some(word) => {
            let word = shown(word);
            let text = format!("client sent invalid \"Depth\" header: \"{word}\"");
            x.log(Level::Error, &text);
            return None;
        }
    })
}
fn have_no_body(x: &Exchange, text: &str) -> Result<()> {
    match x.request.body {
        Length::Nothing | Length::Bytes(0) => Ok(()),
        _ => Err(x.refused(415, text)),
    }
}
/// The file of a path, which is never one that the configuration does not have in mind.
fn file(x: &mut Exchange, path: &[u8]) -> Result<Vec<u8>> {
    let file = x.file_path(path);
    if x.is_outside(&file, path) {
        x.log_outside(&file);
        return Err(404);
    }
    Ok(file)
}
/// The name of a folder without the slashes behind it. A link by that name is the link itself.
fn bare(file: &[u8]) -> &[u8] {
    let slashes = file.iter().rev().take_while(|byte| **byte == b'/').count();
    &file[..file.len() - slashes]
}
fn folder_mode(mode: u32) -> u32 {
    // Whoever can read a folder can also go through it.
    mode | (mode & 0o444) >> 2
}
fn empty(status: u16) -> Reply {
    Reply {
        status,
        length: Some(0),
        ..Reply::default()
    }
}
fn created(x: &mut Exchange, path: &[u8]) -> Outcome {
    x.location = Some(Location::new(encode(path, Escaped::Path)));
    Outcome::Reply(empty(201))
}
fn is_folder() -> io::Error {
    io::Error::from_raw_os_error(21)
}
fn is_root(x: &Exchange, file: &[u8]) -> u16 {
    let file = shown(file);
    x.refused(
        403,
        &format!("\"{file}\" is what root or alias names, and stays"),
    )
}
/// The code for a file that is not there. A path through something that is no folder has its own.
fn not_found(x: &Exchange, file: &[u8], error: &io::Error, no_folder: u16) -> u16 {
    x.log(Level::Error, &failure("lstat()", file, error));
    match error.kind() {
        ErrorKind::NotADirectory => no_folder,
        ErrorKind::PermissionDenied => 403,
        _ => 404,
    }
}
fn not_created(x: &Exchange, file: &[u8], error: &io::Error, code: u16) -> u16 {
    let level = if code == 500 {
        Level::Crit
    } else {
        Level::Error
    };
    let text = format!(
        "\"{}\" could not be created ({})",
        shown(file),
        cause(error)
    );
    x.log(level, &text);
    code
}

/// The beginning of a name for something that is not done yet, in the folder of a file. It takes
/// the place of the file in one step then.
fn beside(file: &[u8]) -> Vec<u8> {
    let slash = file.iter().rposition(|byte| *byte == b'/');
    [&file[..slash.map_or(0, |slash| slash + 1)], b".teapot-"].concat()
}
fn make_parents(file: &[u8], mode: u32) -> io::Result<()> {
    match as_path(file).parent() {
        Some(folder) if !folder.is_dir() => {
            DirBuilder::new().recursive(true).mode(mode).create(folder)
        }
        _ => Ok(()),
    }
}
/// Give a new file its mode and its time.
fn dress(file: &File, mode: u32, time: Option<SystemTime>) -> io::Result<()> {
    if let Some(time) = time {
        file.set_modified(time)?;
    }
    file.set_permissions(Permissions::from_mode(mode & 0o777))
}
/// Remove a file or a folder with all that is in it. A link goes, and what it leads to stays.
fn remove(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path)?.is_dir() {
        true => fs::remove_dir_all(path),
        false => fs::remove_file(path),
    }
}

/// From where to where COPY or MOVE goes, and what is there.
struct Ways<'a> {
    from: &'a Path,
    to: &'a Path,
    old: Option<&'a fs::Metadata>,
    is_folder: bool,
    /// Whether a folder goes without what is in it.
    is_bare: bool,
    moves: bool,
    /// Whether it may take the place of something, which can be there only since a moment ago.
    overwrites: bool,
}
impl Ways<'_> {
    /// Copy or move. False means that both ends are the same one, where only a move of a file that
    /// changes nothing is right, or that one is in the other. The notes are what else there is to
    /// say.
    fn go(&self, notes: &mut Vec<String>) -> io::Result<bool> {
        if self.moves && !self.is_folder && self.from == self.to {
            return Ok(true);
        }
        if !self.is_apart()? {
            return Ok(false);
        }
        if self.moves {
            if !self.is_folder {
                make_parents(self.to.as_os_str().as_bytes(), 0o700)?;
            }
            self.is_still_right(self.from)?;
            // By a name with a slash, only a folder goes, whatever has that name by now. A link to
            // one does not, and on macOS its folder would go.
            let is_real = self.is_folder && !fs::symlink_metadata(self.from)?.is_symlink();
            let from = match is_real && !cfg!(target_os = "macos") {
                true => &self.from.join(""),
                false => self.from,
            };
            let result = match self.overwrites {
                true => self.put(from, notes),
                false => rename_new(from, self.to),
            };
            match result.as_ref().map_err(io::Error::kind) {
                Err(ErrorKind::CrossesDevices | ErrorKind::Unsupported) => (),
                _ => return result.map(|()| true),
            }
        }
        self.copy(notes).map(|()| true)
    }
    fn is_apart(&self) -> io::Result<bool> {
        if !self.is_folder {
            let of = |path| {
                let found = fs::metadata(path).ok()?;
                Some((found.dev(), found.ino()))
            };
            return Ok(of(self.from).is_none_or(|from| Some(from) != of(self.to)));
        }
        let place = |path: &Path| -> io::Result<PathBuf> {
            let folder = path.parent().filter(|folder| *folder != Path::new(""));
            let folder = fs::canonicalize(folder.unwrap_or(Path::new(".")))?;
            Ok(folder.join(path.file_name().unwrap_or_default()))
        };
        let to = place(self.to)?;
        let is_apart = |from: &Path| !from.starts_with(&to) && !to.starts_with(from);
        // A link is in a folder too, wherever it leads.
        Ok(is_apart(&fs::canonicalize(self.from)?) && is_apart(&place(self.from)?))
    }
    /// See whether something is a folder if the request is about one, and only then. A client can
    /// have put another thing in the place of the source.
    fn is_still_right(&self, path: &Path) -> io::Result<()> {
        match self.is_folder {
            true if !path.is_dir() => Err(ErrorKind::NotADirectory.into()),
            false if fs::symlink_metadata(path)?.is_dir() => Err(is_folder()),
            _ => Ok(()),
        }
    }
    /// See whether a source with another name could have its own again: a file can where its file
    /// system has a rename that replaces nothing, or a link.
    fn can_come_back(&self) -> io::Result<()> {
        let start = beside(self.from.as_os_str().as_bytes());
        let (_, file) = new_file(&start)?;
        let (file, other) = (as_path(&file.0), Held(unused(&start)));
        let result = match rename_new(file, as_path(&other.0)) {
            Err(error) if error.kind() == ErrorKind::Unsupported => {
                // Not every file may have a link. A folder needs none, but what a client puts in
                // its place can be a file.
                let from = if self.is_folder { file } else { self.from };
                match hard_link(from, as_path(&other.0)) {
                    // An upload took its place right now, which is a file of this server too.
                    Err(error) if error.kind() == ErrorKind::NotFound => {
                        hard_link(file, as_path(&other.0))
                    }
                    result => result,
                }
            }
            result => result,
        };
        result.map_err(|error| {
            let text = "the source could not come back if this failed";
            io::Error::other(format!("{text}: {}", cause(&error)))
        })
    }
    /// Make a copy, which gets its name once it is whole. A move then takes the source away.
    fn copy(&self, notes: &mut Vec<String>) -> io::Result<()> {
        if self.moves {
            can_go(self.from)?;
            self.can_come_back()?;
        }
        let new = unused(&beside(self.to.as_os_str().as_bytes()));
        let new = as_path(&new);
        let mut tree = Tree::new(self, self.from);
        let mut result = tree.copy(self.from, new);
        notes.append(&mut tree.skipped);
        // A copy has the rights that the file in its place had.
        let old = self.old.filter(|old| old.is_file());
        if let Some(old) = old.filter(|_| !self.moves && !self.is_folder) {
            let mode = Permissions::from_mode(old.mode() & 0o777);
            result = result.and_then(|()| fs::set_permissions(new, mode));
        }
        let result = result.and_then(|()| match self.moves {
            false => self.is_still_right(new).and_then(|()| self.put(new, notes)),
            true => self.trade(tree, new, notes),
        });
        if result.is_err() {
            let _ = remove(new);
        }
        result
    }
    /// Have a copy in place of the source. No client knows the name that the source has meanwhile, and
    /// only by that name is it removed: what a client puts in its place stays.
    fn trade(&self, mut tree: Tree, new: &Path, notes: &mut Vec<String>) -> io::Result<()> {
        if !self.overwrites {
            // Where nothing can get a name like this, the copy could not either.
            let other = unused(&beside(self.to.as_os_str().as_bytes()));
            give_name(new, as_path(&other), notes)?;
            fs::rename(as_path(&other), new)?;
            if fs::symlink_metadata(self.to).is_ok() {
                return Err(io::Error::from_raw_os_error(17));
            }
        }
        let aside = unused(&beside(self.from.as_os_str().as_bytes()));
        let aside = as_path(&aside);
        fs::rename(self.from, aside)?;
        let mut is_same = self
            .is_still_right(aside)
            .and_then(|()| tree.is_copy_of(aside));
        if matches!(is_same, Ok(false)) {
            // A client changed it before it had this name.
            tree = Tree::new(self, aside);
            is_same = remove(new)
                .and_then(|()| tree.copy(aside, new))
                .and_then(|()| tree.is_copy_of(aside));
        }
        let result = is_same.and_then(|is_same| match is_same {
            true => self.put(new, notes),
            false => Err(io::Error::other("it changed while it was copied")),
        });
        match result {
            Ok(()) => discard(aside, notes),
            Err(_) => put_back(aside, self.from, notes),
        }
        result
    }
    /// Give something the name that it is to have. What had that name goes once this is done, and
    /// stays as it is where this fails.
    fn put(&self, new: &Path, notes: &mut Vec<String>) -> io::Result<()> {
        if !self.overwrites {
            return give_name(new, self.to, notes);
        }
        let result = fs::rename(new, self.to);
        match result.as_ref().map_err(io::Error::kind) {
            // Something is there, and possibly only since a moment ago.
            Err(
                ErrorKind::DirectoryNotEmpty
                | ErrorKind::AlreadyExists
                | ErrorKind::NotADirectory
                | ErrorKind::IsADirectory,
            ) if self.is_folder => (),
            _ => return result,
        }
        // Nothing brings back what is removed of a folder whose rest cannot go.
        can_go(self.to)?;
        let old = unused(&beside(self.to.as_os_str().as_bytes()));
        let old = as_path(&old);
        fs::rename(self.to, old)?;
        let result = self.put(new, notes);
        match result {
            Ok(()) => discard(old, notes),
            Err(_) => put_back(old, self.to, notes),
        }
        result
    }
}

/// Rename to a name that nothing has. The error is AlreadyExists where something has it, even if
/// that is so only since a moment ago, and Unsupported where the file system cannot do this.
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let error = match rename_exclusive(from, to) {
        Err(error) => error,
        done => return done,
    };
    // ENOTSUP of macOS, intro(2), has no kind.
    let is_missing = matches!(
        error.kind(),
        ErrorKind::Unsupported | ErrorKind::InvalidInput
    ) || cfg!(target_os = "macos") && error.raw_os_error() == Some(45);
    if !is_missing {
        return Err(error);
    }
    if !fs::symlink_metadata(from)?.is_dir() {
        return Err(ErrorKind::Unsupported.into());
    }
    // A folder takes the place of an empty one, and of no other.
    fs::create_dir(to)?;
    fs::rename(from, to).inspect_err(|_| {
        let _ = fs::remove_dir(to);
    })
}
/// The same for something whose name no client knows, also where only a link can do it.
fn give_name(from: &Path, to: &Path, notes: &mut Vec<String>) -> io::Result<()> {
    match rename_new(from, to) {
        Err(error) if error.kind() == ErrorKind::Unsupported => hard_link(from, to)?,
        result => return result,
    }
    discard(from, notes);
    Ok(())
}
/// Give something its name again, unless a client has another there by now.
fn put_back(aside: &Path, name: &Path, notes: &mut Vec<String>) {
    if let Err(error) = give_name(aside, name, notes) {
        let (aside, name) = (aside.as_os_str().as_bytes(), name.as_os_str().as_bytes());
        let text = format!("\"{}\" stays as \"{}\"", shown(name), shown(aside));
        notes.push(format!("{text} ({})", cause(&error)));
    }
}
/// Remove what has another in its place already.
fn discard(path: &Path, notes: &mut Vec<String>) {
    if let Err(error) = remove(path) {
        notes.push(failure("unlink()", path.as_os_str().as_bytes(), &error));
    }
}
/// See whether a folder can go with all that is in it, as far as its rights say.
fn can_go(path: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return Ok(());
    }
    let mut is_empty = true;
    for entry in fs::read_dir(path)? {
        can_go(&entry?.path())?;
        is_empty = false;
    }
    let entry = bu_sys::Entry {
        parent: None,
        name: path,
    };
    match is_empty || entry.is_writable() {
        true => Ok(()),
        false => Err(ErrorKind::PermissionDenied.into()),
    }
}

/// What tells whether something is still the same as before: its number, for a file also its size
/// and its times, and for a link where it leads.
#[derive(PartialEq)]
struct Mark {
    number: (u64, u64),
    content: Option<(u64, i64, i64, Option<SystemTime>)>,
    leads_to: Option<PathBuf>,
}
impl Mark {
    /// That of something whose name no client knows, so that all of this is of one thing.
    fn of(path: &Path, found: &fs::Metadata) -> io::Result<Self> {
        let leads_to = found.is_symlink().then(|| fs::read_link(path));
        Ok(Self::new(found, leads_to.transpose()?))
    }
    fn new(found: &fs::Metadata, leads_to: Option<PathBuf>) -> Self {
        let times = (found.mtime(), found.mtime_nsec(), found.created().ok());
        Self {
            number: (found.dev(), found.ino()),
            content: (!found.is_dir()).then_some((found.len(), times.0, times.1, times.2)),
            leads_to,
        }
    }
}

/// A copy of files and folders.
struct Tree {
    from: PathBuf,
    /// Whether it has what links lead to, in place of the links.
    follows: bool,
    is_bare: bool,
    /// The folders around the present one, by which a link is found that leads back.
    around: Vec<(u64, u64)>,
    /// What there is to say of links that lead nowhere, which a copy goes without.
    skipped: Vec<String>,
    /// What a move copied, by its path below the source.
    copied: HashMap<PathBuf, Mark>,
}
impl Tree {
    fn new(ways: &Ways, from: &Path) -> Self {
        Self {
            from: from.into(),
            follows: !ways.moves,
            is_bare: ways.is_bare,
            around: Vec::new(),
            skipped: Vec::new(),
            copied: HashMap::new(),
        }
    }
    fn note(&mut self, from: &Path, mark: Mark) {
        if let Some(path) = from.strip_prefix(&self.from).ok().filter(|_| !self.follows) {
            self.copied.insert(path.into(), mark);
        }
    }
    /// Whether a source that has another name now is what was copied, with nothing more in it.
    fn is_copy_of(&self, from: &Path) -> io::Result<bool> {
        let mut count = 0;
        let mut left = vec![(from.to_path_buf(), PathBuf::new())];
        while let Some((path, below)) = left.pop() {
            let found = fs::symlink_metadata(&path)?;
            if self.copied.get(&below) != Some(&Mark::of(&path, &found)?) {
                return Ok(false);
            }
            count += 1;
            if found.is_dir() {
                for entry in fs::read_dir(&path)? {
                    let entry = entry?;
                    left.push((entry.path(), below.join(entry.file_name())));
                }
            }
        }
        Ok(count == self.copied.len())
    }
    /// Copy to a name that nothing has.
    fn copy(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        let found = match self.follows {
            true => fs::metadata(from)?,
            false => fs::symlink_metadata(from)?,
        };
        if found.is_symlink() {
            let leads_to = fs::read_link(from)?;
            self.note(from, Mark::new(&found, Some(leads_to.clone())));
            return std::os::unix::fs::symlink(leads_to, to);
        }
        if found.is_dir() {
            return self.copy_folder(from, to, &found);
        }
        if !self.follows && hard_link(from, to).is_ok() {
            // It stays on its file system. What has the link now need not be what was found above.
            self.note(from, Mark::of(to, &fs::symlink_metadata(to)?)?);
            return Ok(());
        }
        let mut options = OpenOptions::new();
        // One that has become a pipe meanwhile does not hold the server up.
        options
            .read(true)
            .custom_flags(bu_sys::OpenFlags::NONBLOCK as i32);
        let file = options.open(from)?;
        let found = file.metadata()?;
        if !found.is_file() {
            return Err(io::Error::other(format!("{from:?} is not a regular file")));
        }
        self.note(from, Mark::new(&found, None));
        let mut options = OpenOptions::new();
        let new = options.write(true).create_new(true).mode(0o600).open(to)?;
        io::copy(&mut &file, &mut &new)?;
        dress(&new, found.mode(), found.modified().ok())
    }
    fn copy_folder(&mut self, from: &Path, to: &Path, found: &fs::Metadata) -> io::Result<()> {
        let number = (found.dev(), found.ino());
        if self.around.contains(&number) {
            return Err(io::Error::other(format!(
                "{from:?} leads back to a folder around it"
            )));
        }
        DirBuilder::new().mode(0o700).create(to)?;
        let new = File::open(to)?;
        if self.around.is_empty() {
            // The copy has no part in itself, by whatever link.
            let new = new.metadata()?;
            self.around.push((new.dev(), new.ino()));
        }
        self.around.push(number);
        self.note(from, Mark::new(found, None));
        let most = if self.is_bare { 0 } else { usize::MAX };
        for entry in fs::read_dir(from)?.take(most) {
            let entry = entry?;
            let path = entry.path();
            match self.copy(&path, &to.join(entry.file_name())) {
                Err(error)
                    if error.kind() == ErrorKind::NotFound && entry.file_type()?.is_symlink() =>
                {
                    self.skipped
                        .push(failure("stat()", path.as_os_str().as_bytes(), &error));
                }
                result => result?,
            }
        }
        self.around.pop();
        dress(&new, found.mode(), found.modified().ok())
    }
}

/// What another client does while a copy or a move is under way is not lost.
#[test]
fn what_came_meanwhile_stays() {
    let folder = std::env::temp_dir().join(format!("teapot-meanwhile-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    let (from, to) = (folder.join("from"), folder.join("to"));
    let write = |path: &Path, text: &str| fs::write(path, text).unwrap();
    let read = |path: &Path| fs::read_to_string(path).unwrap();
    for is_folder in [false, true] {
        let inner = |path: &Path| match is_folder {
            true => path.join("x"),
            false => path.to_path_buf(),
        };
        fs::create_dir_all(if is_folder { &from } else { &folder }).unwrap();
        write(&inner(&from), "from");
        let mut ways = Ways {
            from: &from,
            to: &to,
            old: None,
            is_folder,
            is_bare: false,
            moves: false,
            overwrites: false,
        };
        // The other end came behind the look at what is there.
        fs::create_dir_all(if is_folder { &to } else { &folder }).unwrap();
        write(&inner(&to), "to");
        for moves in [false, true] {
            ways.moves = moves;
            let error = ways.go(&mut Vec::new()).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::AlreadyExists);
            // The way of a move to another file system puts the source back.
            let error = ways.copy(&mut Vec::new()).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::AlreadyExists);
            assert_eq!([read(&inner(&from)), read(&inner(&to))], ["from", "to"]);
            assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
        }
        // A source that is another one by now, or has more in it.
        let copy = folder.join("copy");
        let mut tree = Tree::new(&ways, &from);
        tree.copy(&from, &copy).unwrap();
        assert!(tree.is_copy_of(&from).unwrap());
        write(&folder.join("new"), "from");
        fs::rename(folder.join("new"), inner(&from)).unwrap();
        assert!(!tree.is_copy_of(&from).unwrap());
        remove(&copy).unwrap();
        if is_folder {
            let mut tree = Tree::new(&ways, &from);
            tree.copy(&from, &copy).unwrap();
            write(&from.join("more"), "");
            assert!(!tree.is_copy_of(&from).unwrap());
            remove(&copy).unwrap();
        }
        remove(&to).unwrap();
        ways.copy(&mut Vec::new()).unwrap();
        assert_eq!(read(&inner(&to)), "from");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        remove(&to).unwrap();
    }
    fs::remove_dir_all(folder).unwrap();
}

#[cfg(test)]
type Meanwhile = Box<dyn Fn()>;
#[cfg(test)]
thread_local! {
    /// What another client does at each such rename, on a file system that has none.
    static MEANWHILE: std::cell::RefCell<Option<Meanwhile>> = const { std::cell::RefCell::new(None) };
}
#[cfg(test)]
fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    MEANWHILE.with_borrow(|meanwhile| match meanwhile {
        None => bu_sys::server::rename_exclusive(from, to),
        Some(act) => {
            act();
            Err(ErrorKind::Unsupported.into())
        }
    })
}
#[cfg(test)]
type Link = Box<dyn Fn(&Path, &Path) -> io::Result<()>>;
#[cfg(test)]
thread_local! {
    /// What happens in place of a link.
    static LINK: std::cell::RefCell<Option<Link>> = const { std::cell::RefCell::new(None) };
}
#[cfg(test)]
fn hard_link(from: &Path, to: &Path) -> io::Result<()> {
    LINK.with_borrow(|link| match link {
        None => fs::hard_link(from, to),
        Some(link) => link(from, to),
    })
}
/// What a client puts in the place of a source for a moment, or for good, is neither lost nor taken
/// for the source.
#[test]
fn another_source_is_not_taken_for_it() {
    let folder = std::env::temp_dir().join(format!("teapot-another-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    let (left, right) = (folder.join("left"), folder.join("right"));
    let (from, kept, to) = (left.join("from"), left.join("kept"), right.join("to"));
    fs::create_dir_all(&left).unwrap();
    fs::create_dir_all(&right).unwrap();
    let ways = |is_folder, moves, overwrites| Ways {
        from: &from,
        to: &to,
        old: None,
        is_folder,
        is_bare: false,
        moves,
        overwrites,
    };
    let names = |path: &Path| {
        let entries = fs::read_dir(path).unwrap();
        let mut names: Vec<_> = entries.map(|entry| entry.unwrap().file_name()).collect();
        names.sort();
        names
    };
    let write = |path: &Path, text: &str| fs::write(path, text).unwrap();
    let read = |path: &Path| fs::read_to_string(path).unwrap();
    let nothing = Vec::<String>::new();

    // Another file has the name only while it gets the link, and the source is back then.
    let swap = {
        let (from, kept) = (from.clone(), kept.clone());
        move |source: &Path, link: &Path| {
            if link.starts_with(&left) {
                // What Linux says of a file that another one replaces at this moment.
                return match *source == *from {
                    true => Err(ErrorKind::NotFound.into()),
                    false => fs::hard_link(source, link),
                };
            }
            if *source != *from {
                return fs::hard_link(source, link);
            }
            fs::rename(&from, &kept)?;
            fs::write(&from, "another")?;
            let result = fs::hard_link(&from, link);
            fs::rename(&kept, &from)?;
            result
        }
    };
    let left = folder.join("left");
    for overwrites in [false, true] {
        write(&from, "source");
        MEANWHILE.set(Some(Box::new(|| ())));
        LINK.set(Some(Box::new(swap.clone())));
        let mut notes = Vec::new();
        ways(false, true, overwrites).copy(&mut notes).unwrap();
        assert_eq!((read(&to), &notes), ("source".into(), &nothing));
        assert_eq!((names(&left).len(), names(&right).len()), (0, 1));
        remove(&to).unwrap();
    }
    MEANWHILE.set(None);
    LINK.set(None);

    // The same for a link, which is there and back between a look at it and a look into it.
    let link = std::os::unix::fs::symlink::<&str, &Path>;
    link("source", &from).unwrap();
    let mut tree = Tree::new(&ways(false, true, true), &from);
    let found = fs::symlink_metadata(&from).unwrap();
    tree.note(&from, Mark::new(&found, Some("another".into())));
    assert!(!tree.is_copy_of(&from).unwrap());
    tree.note(&from, Mark::of(&from, &found).unwrap());
    assert!(tree.is_copy_of(&from).unwrap());
    remove(&from).unwrap();

    // A file has the name of the folder by now, or a folder that of the file.
    for (is_folder, kind) in [
        (true, ErrorKind::NotADirectory),
        (false, ErrorKind::IsADirectory),
    ] {
        let make = |is_folder| match is_folder {
            true => fs::create_dir(&from).unwrap(),
            false => write(&from, "upload"),
        };
        let is_as_it_was = |notes: &Vec<String>| {
            assert_eq!(from.is_dir(), !is_folder);
            assert_eq!((names(&left).len(), names(&right).len()), (1, 0));
            assert_eq!(*notes, nothing);
        };
        for overwrites in [false, true] {
            let mut notes = Vec::new();
            // Between the copy and the end of the source.
            make(is_folder);
            let moved = ways(is_folder, true, overwrites);
            let new = folder.join("new");
            let mut tree = Tree::new(&moved, &from);
            tree.copy(&from, &new).unwrap();
            remove(&from).unwrap();
            make(!is_folder);
            let error = moved.trade(tree, &new, &mut notes).unwrap_err();
            assert_eq!(error.kind(), kind);
            is_as_it_was(&notes);
            remove(&new).unwrap();
            // Before all of it.
            for moves in [false, true] {
                let ways = ways(is_folder, moves, overwrites);
                assert_eq!(ways.go(&mut notes).unwrap_err().kind(), kind);
                assert_eq!(ways.copy(&mut notes).unwrap_err().kind(), kind);
                is_as_it_was(&notes);
            }
            remove(&from).unwrap();
        }
    }
    // Between the look at a folder and the rename.
    fs::create_dir(&from).unwrap();
    let name = from.clone();
    MEANWHILE.set(Some(Box::new(move || {
        if name.is_dir() {
            fs::remove_dir(&name).unwrap();
            fs::write(&name, "upload").unwrap();
        }
    })));
    let error = ways(true, true, false).go(&mut Vec::new()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotADirectory);
    assert_eq!((read(&from), names(&right).len()), ("upload".into(), 0));
    remove(&from).unwrap();

    // No source gets another name where it could not have its own again.
    let side = left.clone();
    MEANWHILE.set(Some(Box::new(|| ())));
    LINK.set(Some(Box::new(move |from, to| {
        match from.starts_with(&side) || to.starts_with(&side) {
            true => Err(ErrorKind::PermissionDenied.into()),
            false => fs::hard_link(from, to),
        }
    })));
    for (is_folder, overwrites) in [(false, false), (false, true), (true, false), (true, true)] {
        match is_folder {
            true => fs::create_dir(&from).unwrap(),
            false => write(&from, "source"),
        }
        let mut notes = Vec::new();
        let error = ways(is_folder, true, overwrites).copy(&mut notes);
        let error = error.unwrap_err().to_string();
        assert!(error.starts_with("the source could not come"), "{error}");
        assert_eq!(
            (names(&left), names(&right).len()),
            (vec!["from".into()], 0)
        );
        assert_eq!((from.is_dir(), &notes), (is_folder, &nothing));
        remove(&from).unwrap();
    }
    MEANWHILE.set(None);
    LINK.set(None);
    fs::remove_dir_all(folder).unwrap();
}
/// A move takes its source away by a name that no client knows, on every file system.
#[test]
fn a_source_goes_by_a_name_of_its_own() {
    let folder = std::env::temp_dir().join(format!("teapot-aside-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    let (left, to) = (folder.join("left"), folder.join("to"));
    let from = left.join("from");
    let read = |path: &Path| fs::read_to_string(path).unwrap_or_default();
    let count = || fs::read_dir(&left).unwrap().count();
    for is_folder in [false, true] {
        let inner = move |path: &Path| match is_folder {
            true => path.join("x"),
            false => path.to_path_buf(),
        };
        let write = move |path: &Path, text: &str| {
            fs::create_dir_all(inner(path).parent().unwrap()).unwrap();
            fs::write(inner(path), text).unwrap();
        };
        let ways = Ways {
            from: &from,
            to: &to,
            old: None,
            is_folder,
            is_bare: false,
            moves: true,
            overwrites: false,
        };
        let upload = {
            let from = from.clone();
            move |other: Option<PathBuf>| {
                let from = from.clone();
                move || {
                    if !from.exists() {
                        write(&from, "upload");
                        other.iter().for_each(|other| write(other, "came"));
                    }
                }
            }
        };
        // An upload between the copy and the end of the source goes along.
        write(&from, "old");
        let new = folder.join("new");
        let mut tree = Tree::new(&ways, &from);
        tree.copy(&from, &new).unwrap();
        remove(&from).unwrap();
        write(&from, "newer");
        ways.trade(tree, &new, &mut Vec::new()).unwrap();
        assert_eq!((read(&inner(&to)), count()), ("newer".into(), 0));
        remove(&to).unwrap();

        // One behind that stays.
        MEANWHILE.set(Some(Box::new(upload(None))));
        let mut notes = Vec::new();
        write(&from, "from");
        ways.copy(&mut notes).unwrap();
        assert_eq!([read(&inner(&to)), read(&inner(&from))], ["from", "upload"]);
        assert_eq!((count(), &notes), (1, &Vec::new()));
        remove(&from).unwrap();

        // A folder that came to the other end only by now gives way too, if it may.
        write(&from, "from");
        write(&to, "came");
        let forced = Ways {
            overwrites: true,
            ..ways
        };
        forced.copy(&mut notes).unwrap();
        assert_eq!(
            (read(&inner(&to)), count(), notes.len()),
            ("from".into(), 0, 0)
        );

        // Without Overwrite it does not, and the source stays where it is.
        write(&from, "source");
        let error = ways.copy(&mut notes).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::AlreadyExists);
        assert_eq!([read(&inner(&to)), read(&inner(&from))], ["from", "source"]);
        assert_eq!((count(), notes.len()), (1, 0));
        remove(&to).unwrap();

        // Uploads at both ends stay, and then the source has nowhere to go.
        MEANWHILE.set(Some(Box::new(upload(Some(to.clone())))));
        let error = ways.copy(&mut notes).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::AlreadyExists);
        assert_eq!([read(&inner(&to)), read(&inner(&from))], ["came", "upload"]);
        assert_eq!((count(), notes.len()), (2, 1));
        assert!(notes[0].contains("/from\" stays as \""), "{notes:?}");
        remove(&left).unwrap();
        remove(&to).unwrap();

        // Nothing changes where the source cannot go. Only root can take it away here.
        MEANWHILE.set(Some(Box::new(|| ())));
        write(&from, "from");
        fs::set_permissions(&left, Permissions::from_mode(0o555)).unwrap();
        let is_done = ways.go(&mut Vec::new()).is_ok();
        fs::set_permissions(&left, Permissions::from_mode(0o755)).unwrap();
        assert_eq!((to.exists(), from.exists()), (is_done, !is_done));
        assert_eq!(
            (count(), fs::read_dir(&folder).unwrap().count()),
            (usize::from(!is_done), 1 + usize::from(is_done))
        );
        MEANWHILE.set(None);
        remove(&folder).unwrap();
    }
}
