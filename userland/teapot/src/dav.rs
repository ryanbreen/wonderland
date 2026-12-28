//! Files that clients write and delete, as ngx_http_dav_module has it: a part of RFC 4918. It is
//! off for every method that dav_methods does not name.
use crate::{
    conf::{Level, Strip},
    log::{cause, failure, shown},
    request::{decode_path, encode, hex, host_name, Escaped, Length},
    serve::{as_path, is_unsafe, Exchange, Location, Outcome, Reply},
    spool::{new_file, unused, Held},
};
use std::{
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
    match depth_field(x) {
        Some(Depth::All) => (),
        Some(Depth::One) if !moves => (),
        _ if moves => return Err(x.refused(400, "\"Depth\" header must be infinity")),
        _ => return Err(x.refused(400, "\"Depth\" header must be 0 or infinity")),
    }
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
        moves,
    };
    let mut skipped = Vec::new();
    let result = match is_folder {
        true => ways.folder(&mut skipped),
        false => ways.file(),
    };
    for text in skipped {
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
        Err(error) => {
            let code = match error.kind() {
                ErrorKind::NotFound if is_folder => 404,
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
    moves: bool,
}
impl Ways<'_> {
    /// Copy or move a file. False means that both ends are the same one, where only a move that
    /// changes nothing is right.
    fn file(&self) -> io::Result<bool> {
        if self.moves && self.from == self.to {
            return Ok(true);
        }
        let of = |path| {
            fs::metadata(path)
                .ok()
                .map(|found| (found.dev(), found.ino()))
        };
        if of(self.from).is_some_and(|from| Some(from) == of(self.to)) {
            return Ok(false);
        }
        if self.moves {
            let to = self.to.as_os_str().as_bytes();
            make_parents(to, 0o700)?;
            match fs::rename(self.from, self.to) {
                Err(error) if error.kind() == ErrorKind::CrossesDevices => (),
                result => return result.map(|()| true),
            }
        }
        let name = Held(unused(&beside(self.to.as_os_str().as_bytes())));
        let mut tree = Tree::new(!self.moves);
        tree.copy(self.from, as_path(&name.0))?;
        // A copy has the rights that the file in its place had.
        if let Some(old) = self.old.filter(|old| !self.moves && old.is_file()) {
            fs::set_permissions(as_path(&name.0), Permissions::from_mode(old.mode() & 0o777))?;
        }
        name.become_file(self.to.as_os_str().as_bytes())?;
        if self.moves {
            fs::remove_file(self.from)?;
        }
        Ok(true)
    }
    /// The same for a folder. What was in its place goes only once the new one is there.
    fn folder(&self, skipped: &mut Vec<String>) -> io::Result<bool> {
        let place = |path: &Path| -> io::Result<PathBuf> {
            let folder = path.parent().filter(|folder| *folder != Path::new(""));
            let folder = fs::canonicalize(folder.unwrap_or(Path::new(".")))?;
            Ok(folder.join(path.file_name().unwrap_or_default()))
        };
        let to = place(self.to)?;
        let is_apart = |from: &Path| !from.starts_with(&to) && !to.starts_with(from);
        // A link is in a folder too, wherever it leads.
        if !is_apart(&fs::canonicalize(self.from)?) || !is_apart(&place(self.from)?) {
            return Ok(false);
        }
        if self.moves {
            match self.put_in_place(self.from) {
                Err(error) if error.kind() == ErrorKind::CrossesDevices => (),
                result => return result.map(|()| true),
            }
        }
        let new = unused(&beside(self.to.as_os_str().as_bytes()));
        let new = as_path(&new);
        let mut tree = Tree::new(!self.moves);
        let result = tree.copy(self.from, new);
        skipped.append(&mut tree.skipped);
        if let Err(error) = result.and_then(|()| self.put_in_place(new)) {
            let _ = remove(new);
            return Err(error);
        }
        if self.moves {
            remove(self.from)?;
        }
        Ok(true)
    }
    /// Give something the name that it is to have. What had that name goes, or stays as it is
    /// where this fails.
    fn put_in_place(&self, new: &Path) -> io::Result<()> {
        if self.old.is_none() {
            return fs::rename(new, self.to);
        }
        let old = unused(&beside(self.to.as_os_str().as_bytes()));
        let old = as_path(&old);
        fs::rename(self.to, old)?;
        if let Err(error) = fs::rename(new, self.to) {
            fs::rename(old, self.to)?;
            return Err(error);
        }
        // What cannot go has its name again.
        remove(old).or_else(|error| {
            fs::rename(self.to, new)?;
            fs::rename(old, self.to)?;
            Err(error)
        })
    }
}

/// A copy of files and folders.
struct Tree {
    /// Whether it has what links lead to, in place of the links.
    follows: bool,
    /// The folders around the present one, by which a link is found that leads back.
    around: Vec<(u64, u64)>,
    /// What there is to say of links that lead nowhere, which a copy goes without.
    skipped: Vec<String>,
}
impl Tree {
    fn new(follows: bool) -> Self {
        Self {
            follows,
            around: Vec::new(),
            skipped: Vec::new(),
        }
    }
    /// Copy to a name that nothing has.
    fn copy(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        let found = match self.follows {
            true => fs::metadata(from)?,
            false => fs::symlink_metadata(from)?,
        };
        if found.is_symlink() {
            return std::os::unix::fs::symlink(fs::read_link(from)?, to);
        }
        if found.is_dir() {
            return self.copy_folder(from, to, &found);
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
        for entry in fs::read_dir(from)? {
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
