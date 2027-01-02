//! Turn one operand into its description.
use crate::{inside, Inside, Settings};
use bu_magic::{patterns, Input, Report};
use bu_sys::OpenFlags;
use std::{
    ffi::OsStr,
    fs::{self, File, FileTimes, Metadata},
    io::{self, Read, Seek},
    os::{
        fd::AsFd,
        unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::{FileExt, FileTypeExt, MetadataExt, OpenOptionsExt},
        },
    },
};

/// The text, and whether this operand makes the command fail. Bytes from inside
/// a file are escaped, and names are not.
pub fn describe(settings: &Settings, name: &OsStr) -> (Vec<u8>, bool) {
    let shown: &[u8] = if name == "-" {
        b"/dev/stdin"
    } else {
        name.as_bytes()
    };
    let failure = |before: &str, e: &io::Error| {
        let after = format!("' ({})", bu_diag::file_error(e));
        [before.as_bytes(), b" `", shown, after.as_bytes()].concat()
    };
    if name == "-" {
        return match standard_input(settings) {
            Ok(result) => settings.outcome(result),
            Err(e) => (failure("ERROR: cannot read", &e), true),
        };
    }
    let metadata = if settings.follow {
        fs::metadata(name)
    } else {
        fs::symlink_metadata(name)
    };
    let metadata = match metadata {
        Ok(metadata) => metadata,
        Err(e) if settings.strict => return (failure("ERROR: cannot stat", &e), true),
        Err(e) => return (failure("cannot open", &e), false),
    };
    if metadata.is_dir() && no_code(settings).is_some() && !(settings.mime_type || settings.charset)
    {
        // Such a code is in the contents, and a folder has none to read.
        let error = io::Error::from_raw_os_error(bu_sys::errno::EISDIR);
        return (failure("ERROR: cannot read", &error), true);
    }
    if let Some(text) = special(settings, name, &metadata) {
        return (text, false);
    }
    let (file, metadata) = match open(settings, name, &metadata) {
        Ok(Opened::File(file, metadata)) => (file, metadata),
        Ok(Opened::Special(text)) => return (text, false),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            return (unreadable(name, &metadata), false)
        }
        Err(e) => return (failure("cannot open", &e), false),
    };
    let result = head(&file, settings).map(|head| {
        // A generated file can have contents and still report no size.
        if head.is_empty() && metadata.is_file() && metadata.len() == 0 {
            return Ok(entry(settings, &metadata, "empty", "inode/x-empty"));
        }
        contents(settings, &file, &head, &metadata)
    });
    // Reading moved the access time. Putting it back is a courtesy that a
    // read-only file system or another owner can refuse.
    if settings.keep_time {
        if let Ok(time) = metadata.accessed() {
            let _ = file.set_times(FileTimes::new().set_accessed(time));
        }
    }
    match result {
        Ok(result) => settings.outcome(result),
        Err(e) => (failure("ERROR: cannot read", &e), true),
    }
}

enum Opened {
    File(File, Metadata),
    Special(Vec<u8>),
}

/// Another process can replace the path after `checked` was read, so the file
/// that opens is checked again. A link in its place is described, not followed,
/// and a pipe in its place does not block.
fn open(settings: &Settings, name: &OsStr, checked: &Metadata) -> io::Result<Opened> {
    let mut flags = 0;
    if !settings.follow {
        flags |= OpenFlags::NOFOLLOW;
    }
    if checked.is_file() {
        flags |= OpenFlags::NONBLOCK;
    }
    let mut options = File::options();
    let (file, metadata) = match options.read(true).custom_flags(flags as i32).open(name) {
        Ok(file) => {
            let metadata = file.metadata()?;
            (Some(file), metadata)
        }
        // Systems disagree about the error for a link, so look at the path.
        Err(e) if !settings.follow => match fs::symlink_metadata(name) {
            Ok(metadata) if metadata.is_symlink() => (None, metadata),
            _ => return Err(e),
        },
        Err(e) => return Err(e),
    };
    Ok(match (special(settings, name, &metadata), file) {
        (None, Some(file)) => Opened::File(file, metadata),
        (text, _) => Opened::Special(text.unwrap_or_default()),
    })
}

fn standard_input(settings: &Settings) -> io::Result<Answer> {
    let mut file = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let metadata = file.metadata()?;
    // Offsets count from the start of the file, so a reader that begins later
    // is a stream.
    if metadata.is_file() && file.stream_position()? == 0 {
        // A second - describes the same file again.
        let head = head(&file, settings)?;
        file.rewind()?;
        return Ok(contents(settings, &file, &head, &metadata));
    }
    let head = head(&file, settings)?;
    Ok(identify(settings, &head, None, None, None))
}

fn head(file: &File, settings: &Settings) -> io::Result<Vec<u8>> {
    let mut head = Vec::new();
    file.take(settings.limits.bytes as u64)
        .read_to_end(&mut head)?;
    Ok(head)
}

fn contents(settings: &Settings, file: &File, head: &[u8], metadata: &Metadata) -> Answer {
    // Generated files report no size.
    let size = Some(metadata.len()).filter(|&n| metadata.is_file() && n != 0);
    let read_at = |offset, buffer: &mut [u8]| file.read_exact_at(buffer, offset);
    identify(settings, head, size, Some(&read_at), Some(metadata))
}

/// What a file is, or why the caller's patterns cannot tell.
type Answer = Result<Vec<u8>, Vec<u8>>;
type ReadAt<'a> = dyn Fn(u64, &mut [u8]) -> io::Result<()> + 'a;

fn identify(
    settings: &Settings,
    head: &[u8],
    size: Option<u64>,
    read_at: Option<&ReadAt>,
    metadata: Option<&Metadata>,
) -> Answer {
    let report = |head: &[u8], size, read_at| {
        let input = Input {
            head,
            size,
            read_at,
            executable: metadata.is_some_and(|m| m.mode() & 0o111 != 0),
        };
        inspect(settings, &input)
    };
    let look = settings.inside != Inside::No && settings.compressed;
    let several = || {
        let mut end = Vec::new();
        if let (Some(size), Some(read_at)) = (size, read_at) {
            let length = size.min(inside::ZIP_END as u64);
            end.resize(length as usize, 0);
            if read_at(size - length, &mut end).is_err() {
                end.clear();
            }
        }
        let end = if end.is_empty() { head } else { &end };
        inside::several(end)
    };
    let unpack = || match head.starts_with(b"PK\x03\x04") && several() {
        true => Some(Err(inside::SEVERAL.into())),
        false => inside::unpack(head, settings.limits.bytes),
    };
    let Some(unpacked) = look.then(unpack).flatten() else {
        let outer = report(head, size, read_at)?;
        return Ok(prefixed(
            settings,
            metadata,
            &outer,
            render(settings, &outer),
        ));
    };
    let mut text = match unpacked {
        Ok(bytes) => {
            let inner = report(&bytes, None, None)?;
            prefixed(settings, metadata, &inner, render(settings, &inner))
        }
        Err(reason) if settings.mime_type => {
            let reason = reason.replace(": ", "-").replace(' ', "-");
            format!("application/x-decompression-error-{reason}").into_bytes()
        }
        Err(_) if settings.charset => b"binary".to_vec(),
        Err(reason) => format!("ERROR:[{reason}]").into_bytes(),
    };
    if settings.inside == Inside::Report {
        let outer = render(settings, &report(head, None, None)?);
        match (settings.mime_type, settings.charset) {
            (true, true) => text.extend([b" compressed-encoding=", &outer[..]].concat()),
            (false, false) => text.extend([b" (", &outer[..], b")"].concat()),
            _ => {}
        }
    }
    Ok(text)
}

/// The caller's patterns, or the formats of this program.
fn inspect(settings: &Settings, input: &Input) -> Result<Report, Vec<u8>> {
    let trace = |text: String| bu_sys::eprintln!("{text}");
    let Some(sets) = &settings.patterns else {
        let report = bu_magic::identify(input, settings.tests, &settings.limits);
        if settings.trace {
            for found in &report.matches {
                let shown = settings.escaped(found.description.clone());
                trace(format!("format: {}", String::from_utf8_lossy(&shown)));
            }
        }
        return Ok(report);
    };
    let kinds = settings.mime_type;
    let search = patterns::Options {
        wanted: match settings {
            Settings {
                mime_type: true, ..
            } => |found| !found.mime.is_empty(),
            Settings { apple: true, .. } => |found| !found.apple.is_empty(),
            Settings {
                extension: true, ..
            } => |found| !found.extensions.is_empty(),
            _ => |found| found.said,
        },
        all: settings.keep_going,
        kinds,
        // Known once the text is classified.
        readable: false,
        raw: settings.raw,
        bounds: settings.limits.patterns,
        trace: settings.trace.then_some(&trace),
    };
    bu_magic::identify_with(sets, &search, input, settings.tests, &settings.limits)
}

fn mime(settings: &Settings, kind: &[u8], charset: &str) -> Vec<u8> {
    match (settings.mime_type, settings.charset) {
        (true, true) => [kind, b"; charset=", charset.as_bytes()].concat(),
        (true, false) => kind.to_vec(),
        _ => charset.as_bytes().to_vec(),
    }
}

fn render(settings: &Settings, report: &Report) -> Vec<u8> {
    let first = &report.matches[0];
    let shown = if settings.keep_going {
        &report.matches[..]
    } else {
        std::slice::from_ref(first)
    };
    if settings.mime_type || settings.charset {
        let kinds = shown.iter().map(|found| &found.mime[..]);
        let kinds: Vec<_> = kinds.filter(|kind| !kind.is_empty()).collect();
        return mime(settings, &kinds.join(&b"\n- "[..]), report.charset);
    }
    if settings.apple {
        return Some(&first.apple[..])
            .filter(|s| !s.is_empty())
            .unwrap_or(b"UNKNUNKN")
            .into();
    }
    if settings.extension {
        return Some(&first.extensions[..])
            .filter(|s| !s.is_empty())
            .unwrap_or(b"???")
            .into();
    }
    let texts = shown.iter().map(|found| &found.description[..]);
    let texts: Vec<_> = texts.filter(|text| !text.is_empty()).collect();
    texts.join(&b"\n- "[..])
}

impl Settings {
    /// The text to print, and whether it is a failure.
    fn outcome(&self, answer: Answer) -> (Vec<u8>, bool) {
        match answer {
            Ok(text) => (self.escaped(text), false),
            Err(text) => ([b"ERROR: ", &self.escaped(text)[..]].concat(), true),
        }
    }
    /// Whether answers are sentences. The other forms have no room for modes.
    fn prose(&self) -> bool {
        !(self.mime_type || self.charset || self.apple || self.extension)
    }
}

/// The set-user-ID, set-group-ID, and sticky bits, as words.
fn modes(settings: &Settings, metadata: Option<&Metadata>) -> String {
    let mode = metadata
        .filter(|_| settings.prose())
        .map_or(0, |m| m.mode());
    let words = [(0o4000, "setuid"), (0o2000, "setgid"), (0o1000, "sticky")];
    let words = words.iter().filter(|(bit, _)| mode & bit != 0);
    words.map(|(_, word)| *word).collect::<Vec<_>>().join(", ")
}

fn prefixed(
    settings: &Settings,
    metadata: Option<&Metadata>,
    report: &Report,
    text: Vec<u8>,
) -> Vec<u8> {
    let modes = modes(settings, metadata);
    if modes.is_empty() {
        return text;
    }
    // The reference writes a comma before text, but not before a format.
    let join = if report.plain_text {
        " , "
    } else if report.matches[0].description == b"empty" {
        ", "
    } else {
        " "
    };
    [modes.as_bytes(), join.as_bytes(), &text].concat()
}

/// What the file system alone can tell. Otherwise the contents decide.
fn special(settings: &Settings, name: &OsStr, metadata: &Metadata) -> Option<Vec<u8>> {
    let kind = metadata.file_type();
    let device = |name| {
        let (major, minor) = bu_mount::device(metadata.rdev());
        format!("{name} special ({major}/{minor})")
    };
    let (text, mime_type) = if kind.is_dir() {
        ("directory".into(), "inode/directory")
    } else if kind.is_symlink() {
        return Some(link(settings, name));
    } else if kind.is_fifo() {
        ("fifo (named pipe)".into(), "inode/fifo")
    } else if kind.is_socket() {
        ("socket".into(), "inode/socket")
    } else if kind.is_char_device() && !settings.devices {
        (device("character"), "inode/chardevice")
    } else if kind.is_block_device() && !settings.devices {
        (device("block"), "inode/blockdevice")
    } else {
        return None;
    };
    Some(entry(settings, metadata, &text, mime_type))
}

fn entry(settings: &Settings, metadata: &Metadata, text: &str, mime_type: &str) -> Vec<u8> {
    if settings.mime_type || settings.charset {
        mime(settings, mime_type.as_bytes(), "binary")
    } else if let Some(unknown) = no_code(settings) {
        unknown
    } else {
        let mut modes = modes(settings, Some(metadata));
        if !modes.is_empty() {
            modes.push_str(", ");
        }
        (modes + text).into_bytes()
    }
}

fn no_code(settings: &Settings) -> Option<Vec<u8>> {
    match settings {
        Settings { apple: true, .. } => Some(b"UNKNUNKN".to_vec()),
        Settings {
            extension: true, ..
        } => Some(b"???".to_vec()),
        _ => None,
    }
}

fn link(settings: &Settings, name: &OsStr) -> Vec<u8> {
    let broken = fs::metadata(name).is_err();
    if settings.mime_type && broken {
        return b"inode/symlink".to_vec();
    }
    if settings.mime_type || settings.charset {
        return mime(settings, b"inode/symlink", "binary");
    }
    if let Some(unknown) = no_code(settings) {
        return unknown;
    }
    let target = match fs::read_link(name) {
        Ok(target) => target.into_os_string().into_vec(),
        Err(e) => return format!("unreadable symlink ({})", bu_diag::file_error(&e)).into(),
    };
    let words: &[u8] = if broken {
        b"broken symbolic link to "
    } else {
        b"symbolic link to "
    };
    [words, &target].concat()
}

fn unreadable(name: &OsStr, metadata: &Metadata) -> Vec<u8> {
    // access(2): 2 asks about writing, and 1 about execution.
    let allowed = |mode| bu_sys::check_access(name.as_bytes(), mode).is_ok();
    let mut text = String::new();
    for (holds, word) in [
        (allowed(2), "writable, "),
        (allowed(1), "executable, "),
        (metadata.is_file(), "regular file, "),
    ] {
        if holds {
            text.push_str(word);
        }
    }
    (text + "no read permission").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    /// An empty directory that goes away at the end of the test.
    struct Scratch(std::path::PathBuf);
    impl Scratch {
        fn new(name: &str) -> Self {
            let name = format!("file-{name}-{}", std::process::id());
            let path = std::env::temp_dir().join(name);
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_link_that_takes_the_place_of_a_file_is_not_followed() {
        let dir = Scratch::new("swap");
        let item = dir.0.join("item");
        fs::write(&item, "words\n").unwrap();
        let checked = fs::symlink_metadata(&item).unwrap();
        fs::remove_file(&item).unwrap();
        std::os::unix::fs::symlink("/dev/null", &item).unwrap();
        let settings = Settings::default();
        let Opened::Special(text) = open(&settings, item.as_os_str(), &checked).unwrap() else {
            panic!("the link was followed");
        };
        assert_eq!(text, b"symbolic link to /dev/null");
    }

    #[test]
    fn preserve_date_puts_the_access_time_back() {
        let dir = Scratch::new("atime");
        let item = dir.0.join("item");
        fs::write(&item, "words\n").unwrap();
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(946_684_800);
        let accessed = |keep_time| {
            let file = File::options().write(true).open(&item).unwrap();
            file.set_times(FileTimes::new().set_accessed(old)).unwrap();
            let settings = Settings {
                keep_time,
                ..Settings::default()
            };
            assert_eq!(describe(&settings, item.as_os_str()).0, b"ASCII text");
            fs::metadata(&item).unwrap().accessed().unwrap()
        };
        assert_ne!(accessed(false), old, "reading has to move the time here");
        assert_eq!(accessed(true), old);
    }
}
