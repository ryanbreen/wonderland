//! The functions of the script language for files, folders, programs, and the time: Vim's
//! reference manual, builtin.txt.
use super::{
    builtin::{number, path_of, texts_of},
    expression::own_script,
    files::{expanded, IS_FOLDER},
    folders::Reach,
    pieces::{self, Pieces},
    script::environment,
    texts::{number_at, simplified, text_at},
    value::{blob, fits_items, room, still_wanted, Special, Value, PIECE},
    Editor, Result,
};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs::{self, File, Metadata},
    io::{self, Seek, SeekFrom, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{symlink, DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::Stdio,
};
use Value::{Float, Number, Text};

pub(crate) const NO_FOLDER: &str = "E739: Cannot create directory:";
const BAD_ARGUMENT: &str = "E475: Invalid argument:";
const NO_READING: &str = "E484: Can't open file %s";
const UNREADABLE: &str = "E485: Can't read file %s";
pub(crate) const NO_CURRENT: &str =
    "E499: Empty file name for '%' or '#', only works with \":p:h\"";
const NO_WRITING: &str = "E482: Can't create file %s";
const INVALID: &str = "E474: Invalid argument";
const NOT_FOUND: &str = "E344: Can't find directory \"%s\" in cdpath";
const NO_SUCH_BUFFER: &str = "E86: Buffer %s does not exist";
/// How many links a name can have. Measured.
const MOST_LINKS: usize = 100;

/// The folder of the files that tempname() names, which goes away at the end.
#[derive(Default)]
pub(crate) struct Scratch {
    folder: Option<PathBuf>,
    count: usize,
}
impl Scratch {
    fn next(&mut self) -> io::Result<Vec<u8>> {
        let folder = match &self.folder {
            Some(folder) => folder.clone(),
            None => {
                let mut tries = 0;
                loop {
                    let mut random = [0; 6];
                    bu_sys::random_bytes(&mut random)?;
                    let name: String = random
                        .iter()
                        .map(|b| {
                            char::from(b"abcdefghijklmnopqrstuvwxyz234567"[usize::from(b % 32)])
                        })
                        .collect();
                    let folder = std::env::temp_dir().join(format!("v{name}"));
                    match fs::DirBuilder::new().mode(0o700).create(&folder) {
                        Ok(()) => {
                            self.folder = Some(folder.clone());
                            break folder;
                        }
                        Err(error)
                            if error.kind() == io::ErrorKind::AlreadyExists && tries < 100 =>
                        {
                            tries += 1;
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
        };
        let name = folder.join(self.count.to_string());
        self.count += 1;
        Ok(name.into_os_string().as_bytes().to_vec())
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        if let Some(folder) = &self.folder {
            let _ = fs::remove_dir_all(folder);
        }
    }
}

fn permissions(meta: &Metadata) -> Vec<u8> {
    let bits = (0..9).rev().zip("rwxrwxrwx".bytes());
    let bit = |(at, letter): (u32, u8)| match meta.mode() >> at & 1 {
        1 => letter,
        _ => b'-',
    };
    bits.map(bit).collect()
}
fn size(meta: &Metadata) -> i64 {
    if meta.is_dir() {
        0
    } else {
        meta.len() as i64
    }
}
fn kind(path: &Path) -> &'static str {
    match fs::symlink_metadata(path).map(|meta| meta.file_type()) {
        Err(_) => "",
        Ok(kind) if kind.is_file() => "file",
        Ok(kind) if kind.is_dir() => "dir",
        Ok(kind) if kind.is_symlink() => "link",
        Ok(kind) if kind.is_block_device() => "bdev",
        Ok(kind) if kind.is_char_device() => "cdev",
        Ok(kind) if kind.is_socket() => "socket",
        Ok(kind) if kind.is_fifo() => "fifo",
        Ok(_) => "other",
    }
}
/// What readdirex() says of a file.
fn entry(folder: &Path, name: &[u8]) -> Value {
    let path = folder.join(path_of(name));
    let meta = fs::metadata(&path).ok();
    let known =
        |name: Option<std::ffi::OsString>| Text(name.unwrap_or_default().as_bytes().to_vec());
    let kind = match kind(&path) {
        "link" if meta.as_ref().is_some_and(Metadata::is_dir) => "linkd",
        kind => kind,
    };
    let meta = meta.as_ref();
    let all = [
        ("name", Text(name.to_vec())),
        ("type", Text(kind.into())),
        ("perm", Text(meta.map_or(Vec::new(), permissions))),
        ("size", Number(meta.map_or(-1, size))),
        ("time", Number(meta.map_or(-1, MetadataExt::mtime))),
        (
            "user",
            known(meta.and_then(|meta| bu_sys::owner_name(meta.uid()))),
        ),
        (
            "group",
            known(meta.and_then(|meta| bu_sys::group_name(meta.gid()))),
        ),
    ];
    let all = all
        .into_iter()
        .map(|(name, value)| (name.as_bytes().to_vec(), value));
    all.collect::<BTreeMap<_, _>>().into()
}
/// A name without the links in it: Vim's reference manual, resolve().
fn resolved(name: &[u8]) -> Result<Vec<u8>> {
    let parts = |text: &[u8]| -> Vec<Vec<u8>> {
        let parts = text.rsplit(|&b| b == b'/');
        parts
            .filter(|part| !part.is_empty())
            .map(<[u8]>::to_vec)
            .collect()
    };
    let (mut left, mut links) = (parts(name), 0);
    let mut done = if name.starts_with(b"/") {
        b"/".to_vec()
    } else {
        Vec::new()
    };
    let whole = name.strip_suffix(b"/").filter(|name| !name.is_empty());
    let last_links = whole.is_some_and(|name| path_of(name).is_symlink());
    while let Some(part) = left.pop() {
        if done == b"." {
            done.clear();
        }
        let mut next = done.clone();
        if !next.is_empty() && !next.ends_with(b"/") {
            next.push(b'/');
        }
        next.extend(&part);
        let Ok(target) = fs::read_link(path_of(&next)) else {
            done = simplified(&next);
            continue;
        };
        links += 1;
        if links > MOST_LINKS {
            return Err("E655: Too many symbolic links (cycle?)");
        }
        let target = target.as_os_str().as_bytes();
        if target.starts_with(b"/") {
            done = b"/".to_vec();
        }
        left.extend(parts(target));
    }
    let mut out = simplified(&done);
    // Measured: two slashes in front stay, but not three.
    if name.starts_with(b"//") && name.get(2) != Some(&b'/') && !out.starts_with(b"//") {
        out.insert(0, b'/');
    }
    // Measured: a name that starts with ./ still does, and a slash after a link stays.
    if name.starts_with(b"./") && !out.starts_with(b"/") && !out.starts_with(b".") {
        out.splice(..0, *b"./");
    }
    if out.len() > 1 && out.ends_with(b"/") {
        out.pop();
    }
    // Measured: one of several slashes at the end stays.
    let last_links = last_links || !out.is_empty() && name.ends_with(b"//");
    if last_links && !out.ends_with(b"/") {
        out.push(b'/');
    }
    Ok(out)
}
/// The seconds and the nanoseconds of what reltime() gave. Measured: anything else is no time,
/// and nobody hears of it.
fn span(value: &Value) -> Option<(i64, i64)> {
    let Value::List(list) = value else {
        return None;
    };
    match &list.items.borrow()[..] {
        [seconds, rest] => Some((seconds.number().ok()?, rest.number().ok()?)),
        _ => None,
    }
}
/// The name that a message shows for a file, which can have none.
fn shown_name(name: &[u8]) -> &[u8] {
    if name.is_empty() {
        b"<empty>"
    } else {
        name
    }
}

impl Editor {
    /// Those with files, folders, programs, and the time.
    pub(crate) fn on_files(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        let first = given
            .first()
            .and_then(|value| value.text().ok())
            .unwrap_or_default();
        let file = path_of(&first);
        Ok(Some(match name {
            b"filereadable" => {
                // A pipe would wait for somebody to write to it.
                (file.is_file() && File::open(file).is_ok()).into()
            }
            b"filewritable" => {
                let entry = bu_sys::Entry {
                    parent: None,
                    name: file,
                };
                let writes = entry.is_writable();
                match (writes, file.is_dir()) {
                    (false, _) => Number(0),
                    (true, dir) => Number(1 + i64::from(dir)),
                }
            }
            b"isdirectory" => file.is_dir().into(),
            b"executable" => self.program(&first).is_some().into(),
            b"exepath" => Text(self.program(&first).unwrap_or_default()),
            b"getfsize" => Number(fs::metadata(file).map_or(-1, |meta| size(&meta))),
            b"getftime" => Number(fs::metadata(file).map_or(-1, |meta| meta.mtime())),
            b"getfperm" => Text(fs::metadata(file).map_or(Vec::new(), |meta| permissions(&meta))),
            b"getftype" => Text(kind(file).into()),
            b"readdir" | b"readdirex" => {
                self.folder_read(name == b"readdirex", &first, given, out)?
            }
            b"readfile" => self.file_read(&first, given)?,
            b"readblob" => {
                let (from, count) = (number_at(given, 1, 0)?, number_at(given, 2, -1)?);
                blob(self.bytes_read(&first, from, count)?)
            }
            b"writefile" => self.file_written(given)?,
            b"filecopy" => {
                self.unrestricted()?;
                copied(file, path_of(&given[1].text()?))?.is_ok().into()
            }
            b"setfperm" => {
                self.unrestricted()?;
                let wanted = given[1].text()?;
                if wanted.len() != 9 {
                    return Err(self.blame(&wanted, BAD_ARGUMENT));
                }
                let mode = wanted
                    .iter()
                    .fold(0, |mode, b| mode << 1 | u32::from(*b != b'-'));
                fs::set_permissions(file, fs::Permissions::from_mode(mode))
                    .is_ok()
                    .into()
            }
            b"delete" => {
                self.unrestricted()?;
                if first.is_empty() {
                    return Err(INVALID);
                }
                let how = text_at(given, 1)?;
                let done = match &how[..] {
                    b"" => fs::remove_file(file),
                    b"d" => fs::remove_dir(file),
                    b"rf" => match fs::symlink_metadata(file) {
                        Ok(meta) if meta.is_dir() => fs::remove_dir_all(file),
                        _ => fs::remove_file(file),
                    },
                    _ => return Err(self.blame(&how, "E15: Invalid expression: \"%s\"")),
                };
                Number(if done.is_ok() { 0 } else { -1 })
            }
            b"rename" => {
                self.unrestricted()?;
                let to = given[1].text()?;
                let done = fs::rename(file, path_of(&to));
                Number(if done.is_ok() { 0 } else { -1 })
            }
            b"mkdir" => self.folder_made(&first, given)?,
            b"tempname" => {
                self.unrestricted()?;
                Text(self.scratch.next().map_err(|_| NO_WRITING)?)
            }
            b"resolve" => Text(resolved(&first)?),
            b"fnamemodify" => {
                let changes = given[1].text()?;
                let (name, quoted) = self.changed(first, &mut &changes[..])?;
                Text(match quoted {
                    true => super::names::quoted_for_shell(&name),
                    false => name,
                })
            }
            b"expand" => self.made_name(&first, given)?,
            b"expandcmd" => {
                let how = given.get(1);
                let tells = match how {
                    Some(Value::Dict(how)) => {
                        let how = how.items.borrow();
                        how.get(&b"errmsg"[..]).is_some_and(Value::is_something)
                    }
                    _ => false,
                };
                Text(self.command_expanded(&first, tells)?)
            }
            b"glob" => {
                let files = self.files_named(&first, given, 1)?;
                match number_at(given, 2, 0)? {
                    0 => Text(files.join(&b'\n')),
                    _ => texts_of(files),
                }
            }
            b"globpath" => {
                let pattern = given[1].text()?;
                let mut files = Vec::new();
                let mut rest = &first[..];
                while !rest.is_empty() {
                    // Measured: nothing between two commas is the current folder.
                    let mut folder = Vec::new();
                    while let Some((&b, tail)) = rest.split_first() {
                        rest = tail;
                        match (b, tail) {
                            (b'\\', [b',', tail @ ..]) => {
                                folder.push(b',');
                                rest = tail;
                            }
                            (b',', _) => break,
                            _ => folder.push(b),
                        }
                    }
                    let mut whole = expanded(&folder);
                    if !whole.is_empty() && !whole.ends_with(b"/") {
                        whole.push(b'/');
                    }
                    whole.extend(&pattern);
                    files.extend(self.files_named(&whole, given, 2)?);
                }
                match number_at(given, 3, 0)? {
                    0 => Text(files.join(&b'\n')),
                    _ => texts_of(files),
                }
            }
            b"getcwd" => {
                let (folder, _) = self.folder_of(given, out)?;
                Text(folder.map_or(Vec::new(), |path| path.into_os_string().as_bytes().to_vec()))
            }
            b"haslocaldir" => match self.folder_of(given, out)?.1 {
                None => Number(0),
                Some(Reach::Window) => Number(1),
                Some(_) => Number(2),
            },
            b"chdir" => {
                let Text(wanted) = &given[0] else {
                    return Ok(Some(Text(Vec::new())));
                };
                let before = std::env::current_dir().unwrap_or_default();
                let path = match &wanted[..] {
                    b"" => environment(b"HOME"),
                    wanted => expanded(wanted),
                };
                let reach = self.folder_reach().unwrap_or(Reach::All);
                if self
                    .enter_folder(reach, OsStr::from_bytes(&path), true)
                    .is_err()
                {
                    return Err(self.blame(wanted, NOT_FOUND));
                }
                Text(before.into_os_string().as_bytes().to_vec())
            }
            b"environ" => {
                let all = std::env::vars_os();
                let all = all.map(|(name, value)| {
                    (name.as_bytes().to_vec(), Text(value.as_bytes().to_vec()))
                });
                all.collect::<BTreeMap<_, _>>().into()
            }
            b"getenv" => match std::env::var_os(OsStr::from_bytes(&first)) {
                Some(value) => Text(value.as_bytes().to_vec()),
                None => Value::Special(Special::Null),
            },
            b"setenv" => {
                // Measured: a name that cannot be one changes nothing.
                if !super::script::is_environment_name(&first) {
                    return Ok(Some(Number(0)));
                }
                let value = match &given[1] {
                    Value::Special(Special::Null) => None,
                    value => Some(value.text()?).filter(|value| !value.contains(&0)),
                };
                let name = OsStr::from_bytes(&first);
                match value {
                    Some(value) => std::env::set_var(name, OsStr::from_bytes(&value)),
                    None => std::env::remove_var(name),
                }
                Number(0)
            }
            b"getpid" => Number(std::process::id().into()),
            b"hostname" => {
                let fields = bu_sys::system_fields().map_err(|_| BAD_ARGUMENT)?;
                Text(fields[1].as_bytes().to_vec())
            }
            b"localtime" => number(super::buffer::history::now() as usize),
            b"strftime" => {
                let time = given.get(1).map(Value::number).transpose()?;
                Text(super::messages::clock(&first, time, &self.times()))
            }
            b"reltime" => {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
                let now = now.unwrap_or_default();
                let now = (now.as_secs() as i64, i64::from(now.subsec_nanos()));
                let from = given.first().map_or(Some((0, 0)), span);
                let to = given.get(1).map_or(Some(now), span);
                let (Some(from), Some(to)) = (from, to) else {
                    return Ok(Some(Vec::new().into()));
                };
                let rest = to.1.saturating_sub(from.1);
                let seconds = to.0.saturating_sub(from.0);
                vec![
                    Number(seconds.saturating_add(rest.div_euclid(1_000_000_000))),
                    Number(rest.rem_euclid(1_000_000_000)),
                ]
                .into()
            }
            b"reltimefloat" => {
                Float(span(&given[0]).map_or(0.0, |(whole, rest)| whole as f64 + rest as f64 / 1e9))
            }
            b"reltimestr" => {
                let text =
                    span(&given[0]).map(|(whole, rest)| format!("{whole:>3}.{:06}", rest / 1000));
                Text(text.unwrap_or_default().into_bytes())
            }
            b"system" | b"systemlist" => {
                let input = self.input_for(given.get(1))?;
                let data = self.output_of(&first, &input)?;
                match name {
                    // Vim has no byte 0 in a text.
                    b"system" => Text(data.iter().map(|&b| if b == 0 { 1 } else { b }).collect()),
                    _ => {
                        let mut lines: Vec<_> = data
                            .split(|&b| b == b'\n')
                            .map(super::builtin::of_line)
                            .collect();
                        lines.pop_if(|last| last.is_empty());
                        texts_of(lines)
                    }
                }
            }
            _ => return Ok(None),
        }))
    }
    /// What the shell gets from system(): a text, the lines of a list, or those of a buffer.
    fn input_for(&mut self, value: Option<&Value>) -> Result<Vec<u8>> {
        match value {
            None => Ok(Vec::new()),
            Some(Value::List(list)) => {
                let lines: Result<Vec<_>> = list.items.borrow().iter().map(Value::text).collect();
                Ok(lines?
                    .iter()
                    .map(|line| of_text(line))
                    .collect::<Vec<_>>()
                    .join(&b'\n'))
            }
            Some(Number(n)) => {
                let file = usize::try_from(*n)
                    .ok()
                    .filter(|&n| self.name_of(n).is_some());
                let lines = |editor: &mut Self| {
                    let rows = 1..=editor.buffer.len().max(1);
                    let line = |row| {
                        let line = editor.buffer.line(row).unwrap_or_default();
                        [line, b"\n"].concat()
                    };
                    rows.flat_map(line).collect::<Vec<u8>>()
                };
                let text = match file {
                    Some(file) if file == self.number => Some(lines(self)),
                    Some(file) => self.within(file, lines),
                    None => None,
                };
                text.ok_or_else(|| self.blame(n.to_string().as_bytes(), NO_SUCH_BUFFER))
            }
            Some(text) => text.text(),
        }
    }
    fn folder_read(
        &mut self,
        whole: bool,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Value> {
        let any_case = match given.get(2) {
            Some(Value::Dict(how)) => match how.items.borrow().get(&b"sort"[..]) {
                Some(how) => how.text()? == b"icase",
                None => return Err("E857: Dictionary key \"sort\" required"),
            },
            _ => false,
        };
        let folder = path_of(name);
        let entries = fs::read_dir(folder).map_err(|_| self.blame(name, NO_READING))?;
        let names = entries
            .flatten()
            .map(|entry| entry.file_name().as_bytes().to_vec());
        let mut names: Vec<_> = names.collect();
        names.sort_unstable();
        if any_case {
            names.sort_by_cached_key(|name| name.to_ascii_lowercase());
        }
        let mut found = Vec::new();
        for name in names {
            self.checkpoint()?;
            let item = if whole {
                entry(folder, &name)
            } else {
                Text(name)
            };
            let wanted = match given.get(1) {
                None => 1,
                Some(how @ Value::Function(_)) => {
                    self.call_value(how, vec![item.clone()], out)?.number()?
                }
                Some(how) => {
                    let how = Text(how.text()?);
                    self.on_item(&how, Number(0), item.clone(), false, out)?
                        .number()?
                }
            };
            match wanted {
                -1 => break,
                0 => {}
                _ => found.push(item),
            }
        }
        Ok(found.into())
    }
    fn file_opened(&mut self, name: &[u8]) -> Result<Pieces> {
        if path_of(name).is_dir() {
            return Err(self.blame(name, IS_FOLDER));
        }
        Pieces::open(path_of(name))?.map_err(|_| self.blame(shown_name(name), NO_READING))
    }
    /// Fail for the first argument that says how to do something and says anything unknown.
    /// Nothing is done to a file before this.
    fn known_flags(&mut self, how: &[u8], known: &[u8]) -> Result<()> {
        match how.iter().all(|b| known.contains(b)) {
            true => Ok(()),
            false => Err(self.blame(how, BAD_ARGUMENT)),
        }
    }
    /// So many bytes of a file from a place on, or all of them: a place below 0 counts from its
    /// end.
    fn bytes_read(&mut self, name: &[u8], from: i64, count: i64) -> Result<Vec<u8>> {
        let mut open = self.file_opened(name)?;
        if from != 0 {
            let length = open
                .file
                .metadata()
                .ok()
                .filter(Metadata::is_file)
                .map(|meta| meta.len());
            let length = length.ok_or_else(|| self.blame(name, UNREADABLE))? as i64;
            let start = if from < 0 {
                from.saturating_add(length).max(0)
            } else {
                from
            };
            open.file
                .seek(SeekFrom::Start(start as u64))
                .map_err(|_| self.blame(name, UNREADABLE))?;
        }
        let most = match count {
            -1 => u64::MAX,
            count => u64::try_from(count).unwrap_or(0),
        };
        open.all(most)?.map_err(|_| self.blame(name, UNREADABLE))
    }
    fn file_read(&mut self, name: &[u8], given: &[Value]) -> Result<Value> {
        let how = text_at(given, 1)?;
        if !matches!(&how[..], b"" | b"b" | b"B") {
            return Err(self.blame(&how, BAD_ARGUMENT));
        }
        if how == b"B" {
            return Ok(blob(self.bytes_read(name, 0, -1)?));
        }
        let binary = how == b"b";
        let most = number_at(given, 2, i64::MAX)?;
        let count = usize::try_from(most.unsigned_abs()).unwrap_or(usize::MAX);
        let data = self.lines_read(name, most, count, !binary)?;
        let mut lines = Vec::new();
        for (at, line) in data.split(|&b| b == b'\n').enumerate() {
            if at % PIECE == 0 {
                fits_items(at)?;
                still_wanted()?;
            }
            lines.push(super::builtin::of_line(line));
        }
        drop(data);
        if !binary {
            lines.pop_if(|last| last.is_empty());
            for line in &mut lines {
                line.pop_if(|b| *b == b'\r');
            }
        }
        match most {
            0.. => lines.truncate(count),
            _ => drop(lines.drain(..lines.len().saturating_sub(count))),
        }
        Ok(texts_of(lines))
    }
    /// As much of a file as has its first lines, or below 0 its last ones. No more of it than
    /// that is kept, and after the first ones no more is read.
    fn lines_read(&mut self, name: &[u8], most: i64, count: usize, text: bool) -> Result<Vec<u8>> {
        const MARK: &[u8] = "\u{feff}".as_bytes();
        let mut open = self.file_opened(name)?;
        let mut data = Vec::new();
        // How many lines there are, and with how many bytes the first ones go.
        let (mut lines, mut full) = (0, 1 << 20);
        let mut starts = text;
        while most < 0 || lines < count {
            let piece = open.next(u64::MAX)?;
            let piece = piece.map_err(|_| self.blame(name, UNREADABLE))?;
            if piece.is_empty() {
                break;
            }
            room(&data, piece.len())?;
            data.extend_from_slice(piece);
            lines += piece.iter().filter(|b| **b == b'\n').count();
            if starts && data.len() >= MARK.len() {
                starts = false;
                if data.starts_with(MARK) {
                    data.drain(..MARK.len());
                }
            }
            if most < 0 && data.len() > full {
                // The last one may have only begun.
                let ends = data.iter().enumerate().rev().filter(|(_, b)| **b == b'\n');
                let start = ends.map(|(at, _)| at + 1).nth(count.saturating_add(1));
                data.drain(..start.unwrap_or(0));
                full = data.len().max(1 << 19) * 2;
            }
        }
        Ok(data)
    }
    fn file_written(&mut self, given: &[Value]) -> Result<Value> {
        self.unrestricted()?;
        let (name, how) = (given[1].text()?, text_at(given, 2)?);
        self.known_flags(&how, b"abDsS")?;
        let data = match &given[0] {
            Value::Blob(bytes) => bytes.items.borrow().clone(),
            Value::List(list) => {
                let mut data = Vec::new();
                for line in list.items.borrow().iter() {
                    let line = of_text(&line.text()?);
                    room(&data, line.len() + 1)?;
                    data.extend(line);
                    data.push(b'\n');
                }
                if how.contains(&b'b') {
                    data.pop();
                }
                data
            }
            _ => {
                let what = b"writefile() first argument must be a List or a Blob";
                return Err(self.blame(what, BAD_ARGUMENT));
            }
        };
        if how.contains(&b'D') {
            self.can_defer()?;
        }
        // Vim's reference manual, writefile(): S keeps the file from being synchronized.
        let syncs = how.contains(&b's') && !how.contains(&b'S');
        let done = pieces::write(path_of(&name), data, how.contains(&b'a'), syncs)?;
        done.map_err(|_| self.blame(shown_name(&name), NO_WRITING))?;
        if how.contains(&b'D') {
            self.defer_removal(&name, b"")?;
        }
        Ok(Number(0))
    }
    fn folder_made(&mut self, name: &[u8], given: &[Value]) -> Result<Value> {
        self.unrestricted()?;
        let how = text_at(given, 1)?;
        self.known_flags(&how, b"pDR")?;
        let mode = number_at(given, 2, 0o755)? as u32 & 0o7777;
        if name.is_empty() {
            return Ok(Number(0));
        }
        let removal = match () {
            () if how.contains(&b'R') => Some(&b"rf"[..]),
            () if how.contains(&b'D') => Some(&b"d"[..]),
            () => None,
        };
        if removal.is_some() {
            self.can_defer()?;
        }
        let whole = path_of(name);
        // The first folder that is not there yet, and what is in the way of it.
        let (mut new, mut blocked) = (None, whole);
        if how.contains(&b'p') {
            let mut above: Vec<_> = whole
                .ancestors()
                .filter(|path| *path != Path::new(""))
                .collect();
            above.reverse();
            if let Some(first) = above.into_iter().find(|path| !path.is_dir()) {
                (new, blocked) = (Some(first), first);
            }
        } else if !whole.exists() {
            new = Some(whole);
        }
        let mut builder = fs::DirBuilder::new();
        builder.recursive(how.contains(&b'p')).mode(mode);
        if builder.create(whole).is_err() {
            return Err(self.blame(blocked.as_os_str().as_bytes(), NO_FOLDER));
        }
        if let (Some(new), Some(removal)) = (new, removal) {
            self.defer_removal(new.as_os_str().as_bytes(), removal)?;
        }
        Ok(Number(1))
    }
    /// Take a file away at the end of the function that runs, wherever that goes.
    fn defer_removal(&mut self, name: &[u8], how: &[u8]) -> Result<()> {
        let given = vec![Text(super::names::absolute(name)), Text(how.to_vec())];
        self.keep_own_call(b"delete", given)
    }
    /// The files of glob() and globpath(), whose arguments after a place say which ones count.
    fn files_named(&self, pattern: &[u8], given: &[Value], at: usize) -> Result<Vec<Vec<u8>>> {
        let rules = match number_at(given, at, 0)? {
            0 => self.file_rules(),
            _ => Default::default(),
        };
        let mut files = self.pattern_of(pattern)?.files(&rules);
        // Vim's reference manual, glob(): links that lead nowhere only count with {alllinks}.
        if number_at(given, at + 2, 0)? == 0 {
            files.retain(|file| path_of(file).exists());
        }
        if !pattern.ends_with(b"/") {
            for file in files.iter_mut().filter(|file| file.len() > 1) {
                file.pop_if(|b| *b == b'/');
            }
        }
        Ok(files)
    }
    /// Which folder a window or a page has, and whether that is its own.
    fn folder_of(
        &mut self,
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<(Option<PathBuf>, Option<Reach>)> {
        let here = std::env::current_dir().ok();
        if given.is_empty() {
            return Ok((here, self.folder_reach()));
        }
        let (window, page) = (number_at(given, 0, 0)?, number_at(given, 1, 0)?);
        if !(0..=self.tabs.max(1) as i64).contains(&page) {
            return Ok((None, None));
        }
        let page = if page == 0 {
            self.tab.max(1)
        } else {
            page as usize
        };
        let shapes = self.windows_now(out)?;
        let common = self.common_folder.clone().or(here);
        // Measured: 0 is the window with the cursor, whatever the page is. Vim's reference
        // manual, getcwd(): -1 is no window, but the page, or the common folder without a page.
        let own = match window {
            -1 => None,
            0 => shapes.iter().find(|shape| shape.current),
            _ => {
                let there = |shape: &&super::Shape| {
                    let number = if window < 1000 {
                        shape.number
                    } else {
                        shape.id
                    };
                    shape.page == page && number as i64 == window
                };
                let Some(shape) = shapes.iter().find(there) else {
                    return Ok((None, None));
                };
                Some(shape)
            }
        };
        let own = own.and_then(|shape| shape.folder.own());
        if let Some(folder) = own {
            return Ok((Some(folder.clone()), Some(Reach::Window)));
        }
        let of_page = shapes.iter().find(|shape| shape.page == page);
        Ok(match of_page.and_then(|shape| shape.page_folder.own()) {
            Some(_) if window == -1 && given.len() == 1 => (common, Some(Reach::Page)),
            Some(folder) => (Some(folder.clone()), Some(Reach::Page)),
            None => (common, None),
        })
    }
    /// The name of a file for what a program says.
    pub(crate) fn scratch_name(&mut self) -> Result<Vec<u8>> {
        self.scratch.next().map_err(|_| NO_WRITING)
    }
    /// A text with the names of files that %, #, and the like stand for.
    pub(crate) fn with_names(&mut self, text: &[u8]) -> Result<Vec<u8>> {
        let mut made = Vec::new();
        let mut rest = text;
        while let Some((&b, tail)) = rest.split_first() {
            rest = tail;
            match (b, tail.first()) {
                (b'\\', Some(b @ (b'%' | b'#' | b'<'))) => {
                    made.push(*b);
                    rest = &tail[1..];
                }
                (b'%' | b'#', _) => made.extend(self.name_or_names(b, &mut rest)?),
                (b'<', _) if Self::is_special(tail) => {
                    made.extend(self.name_or_names(b, &mut rest)?)
                }
                _ => made.push(b),
            }
        }
        Ok(made)
    }
    fn name_or_names(&mut self, b: u8, rest: &mut &[u8]) -> Result<Vec<u8>> {
        Ok(match self.listed_names(b, rest)? {
            Some(listed) => listed.join(&b' '),
            None => self.name_for(b, rest)?,
        })
    }
    /// expandcmd(): what stands for names, variables, and what a program says. What cannot be
    /// worked out stays as it is, unless somebody wants to hear of it.
    pub(crate) fn command_expanded(&mut self, text: &[u8], tells: bool) -> Result<Vec<u8>> {
        let mut made = Vec::new();
        let mut rest = text;
        while let Some((&b, tail)) = rest.split_first() {
            let special = b"%#".contains(&b) || b == b'<' && Self::is_special(tail);
            rest = tail;
            match b {
                b'\\' if !rest.is_empty() => {
                    made.push(rest[0]);
                    rest = &rest[1..];
                }
                b'$' => match variable_after(&mut rest) {
                    Some(name) => made.extend(environment(name)),
                    None => made.push(b),
                },
                b'`' if rest.contains(&b'`') => {
                    let end = rest.iter().position(|&b| b == b'`').unwrap_or(0);
                    let command = &rest[..end];
                    rest = &rest[end + 1..];
                    if !command.starts_with(b"=") {
                        self.trusted()?;
                        let said = self.output_of(command, b"")?;
                        made.extend(said.trim_ascii_end());
                    }
                }
                _ if special => {
                    let before = rest;
                    let found = self.name_or_names(b, &mut rest);
                    match found {
                        Ok(name) if b != b'%' || !name.is_empty() => made.extend(name),
                        _ if tells && b == b'%' && self.name.is_empty() => return Err(NO_CURRENT),
                        Err(error) if tells => return Err(error),
                        _ => {
                            self.detail.clear();
                            rest = before;
                            made.push(b);
                            if rest.starts_with(b"#") {
                                made.push(b'#');
                                rest = &rest[1..];
                            }
                        }
                    }
                }
                _ => made.push(b),
            }
        }
        Ok(made)
    }
    /// What a command of the shell prints.
    fn output_of(&mut self, command: &[u8], input: &[u8]) -> Result<Vec<u8>> {
        self.unrestricted()?;
        // Measured: only :checktime, and what looks at a file, finds out what this changed.
        if let Some(asker) = &self.asker {
            asker.lend();
        }
        self.tell_pending();
        let (mut reader, writer) = io::pipe().map_err(|_| "Cannot open filter pipe")?;
        let errors = writer
            .try_clone()
            .map_err(|_| "Cannot duplicate filter pipe")?;
        let stdin = match input.is_empty() {
            true => Stdio::null(),
            false => Self::staged(input)?.into(),
        };
        let child = std::process::Command::new(OsStr::from_bytes(self.value("shell")))
            .arg("-c")
            .arg(OsStr::from_bytes(command))
            .stdin(stdin)
            .stdout(writer)
            .stderr(errors)
            .spawn();
        let mut child = child.map_err(|_| "Cannot execute shell")?;
        let read = super::interrupt::output_of(&mut reader);
        if read.is_err() {
            // It is still there after Ctrl-C, or when it writes more than fits.
            let _ = child.kill();
        }
        let status = child.wait().map_err(|_| "Cannot wait for filter")?;
        let data = read?;
        let status = Number(status.code().unwrap_or(-1).into());
        self.own_variables.insert(b"shell_error".to_vec(), status);
        Ok(data)
    }
    /// Where a program is that runs by its name.
    fn program(&self, name: &[u8]) -> Option<Vec<u8>> {
        let runs = |path: &Path| {
            let meta = fs::metadata(path);
            meta.is_ok_and(|meta| meta.is_file() && meta.mode() & 0o111 != 0)
        };
        if name.is_empty() {
            return None;
        }
        if name.contains(&b'/') {
            let name = expanded(name);
            return runs(path_of(&name)).then(|| super::names::absolute(&name));
        }
        let folders = std::env::var_os("PATH")?;
        let mut all = std::env::split_paths(&folders).map(|folder| folder.join(path_of(name)));
        all.find(|path| runs(path))
            .map(|path| path.into_os_string().as_bytes().to_vec())
    }
    /// expand(): a name that stands for nothing now is an empty text, without a message.
    fn made_name(&mut self, text: &[u8], given: &[Value]) -> Result<Value> {
        let listed = number_at(given, 2, 0)? != 0;
        let give = |names: Vec<Vec<u8>>| match listed {
            true => texts_of(names),
            false => Text(names.join(&b'\n')),
        };
        if own_script(text) {
            return Ok(give(vec![self.function_name(text)]));
        }
        let (sign, mut rest) = match text {
            [sign @ (b'%' | b'#'), rest @ ..] => (*sign, rest),
            [b'<', rest @ ..] if Self::is_special(rest) => (b'<', rest),
            _ => {
                if !text.iter().any(|b| b"*?[".contains(b)) {
                    return Ok(give(vec![expanded(text)]));
                }
                let files = self.pattern_of(text)?.files(&self.file_rules());
                return Ok(give(if files.is_empty() {
                    vec![expanded(text)]
                } else {
                    files
                }));
            }
        };
        Ok(give(match self.changed_name(sign, &mut rest) {
            Ok((name, _)) if name.is_empty() => Vec::new(),
            // Measured: nothing after the name and its changes counts.
            Ok((name, _)) => vec![name],
            Err(_) => Vec::new(),
        }))
    }
}

/// The name of a variable after a $, with or without braces.
fn variable_after<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let letter = |b: &&u8| b.is_ascii_alphanumeric() || **b == b'_';
    let braces = rest.starts_with(b"{");
    let start = usize::from(braces);
    let count = rest[start..].iter().take_while(letter).count();
    let end = start + count;
    if count == 0 || braces && rest.get(end) != Some(&b'}') {
        return None;
    }
    let name = &rest[start..end];
    *rest = &rest[end + start..];
    Some(name)
}
/// A line of a file from a text of a script: a newline in it stands for a byte 0.
fn of_text(text: &[u8]) -> Vec<u8> {
    text.iter()
        .map(|&b| if b == b'\n' { 0 } else { b })
        .collect()
}
/// Copy a file to a name that nothing has yet. A link is copied as one. The outer error is that
/// of Ctrl-C, after which there is no copy.
fn copied(from: &Path, to: &Path) -> Result<io::Result<()>> {
    let start = || {
        let meta = fs::symlink_metadata(from)?;
        if meta.is_symlink() {
            symlink(fs::read_link(from)?, to)?;
            return Ok(None);
        }
        match meta.is_file() {
            true => Ok(Some(meta.permissions())),
            false => Err(io::Error::from(io::ErrorKind::InvalidInput)),
        }
    };
    let rights = match start() {
        Ok(Some(rights)) => rights,
        done => return Ok(done.map(drop)),
    };
    let mut source = match Pieces::open(from)? {
        Ok(source) => source,
        Err(e) => return Ok(Err(e)),
    };
    let target = fs::OpenOptions::new().write(true).create_new(true).open(to);
    let mut target = match target {
        Ok(target) => target,
        Err(e) => return Ok(Err(e)),
    };
    loop {
        let piece = source.next(u64::MAX).inspect_err(|_| {
            let _ = fs::remove_file(to);
        })?;
        match piece.and_then(|piece| target.write_all(piece).map(|()| piece.is_empty())) {
            Ok(true) => return Ok(target.set_permissions(rights)),
            Ok(false) => {}
            Err(e) => return Ok(Err(e)),
        }
    }
}
