//! What a location has to give: a file, its packed twin, an index, or a list of a folder.
use crate::{
    conf::*,
    log::{failure, shown},
    mp4::{Film, Wish},
    opened::{self, Opened},
    request::{encode, Escaped},
    serve::{as_path, is_unsafe, Body, Exchange, Location, Outcome, Piece, Reply},
    vars::argument,
};
use bu_time::{Timestamp, Zone};
use std::{collections::VecDeque, fs, io, os::unix::fs::MetadataExt};

/// The type of the answer: by the end of the URI, or the one for all others.
pub fn kind(x: &Exchange) -> Option<Vec<u8>> {
    let settings = x.settings();
    let name = x
        .path
        .rsplit(|byte| *byte == b'/')
        .next()
        .unwrap_or_default();
    let end = name
        .iter()
        .rposition(|byte| *byte == b'.')
        .map(|dot| &name[dot + 1..]);
    let known = end.and_then(|end| match settings.types.get(end) {
        Some(kind) => Some(kind),
        None => settings.types.get(&end.to_ascii_lowercase()),
    });
    let kind = known.unwrap_or(&settings.default_type);
    (!kind.is_empty()).then(|| kind.clone())
}

/// The code for a file that cannot be had, and how grave that is.
fn trouble(error: &io::Error) -> (u16, Level) {
    // ENOTDIR and ENAMETOOLONG have no names of their own in all versions of the library.
    let is_no_name = error.raw_os_error() == Some(20)
        || matches!(error.raw_os_error(), Some(36 | 63) if error.kind() == io::ErrorKind::InvalidFilename);
    match error.kind() {
        io::ErrorKind::NotFound => (404, Level::Error),
        io::ErrorKind::PermissionDenied => (403, Level::Error),
        _ if error.raw_os_error() == Some(opened::LOOP) => (403, Level::Error),
        _ if is_no_name => (404, Level::Error),
        _ => (500, Level::Crit),
    }
}
fn give_up(x: &Exchange, call: &str, path: &[u8], error: &io::Error) -> Outcome {
    let (code, level) = trouble(error);
    if code != 404 || x.settings().log_not_found {
        x.log(level, &failure(call, path, error));
    }
    Outcome::Status(code)
}

/// The content of the present URI.
pub fn find(x: &mut Exchange) -> Outcome {
    let is_folder = x.path.ends_with(b"/");
    let (reads, posts) = (x.method == b"GET" || x.is_head(), x.method == b"POST");
    if !reads && !posts {
        return Outcome::Status(405);
    }
    let path = x.path.clone();
    let file = x.file_path(&path);
    // A name like /images../secret would lead out of the folder of an alias.
    if x.is_outside(&file, &path) {
        x.log_outside(&file);
        return Outcome::Status(404);
    }
    if is_folder {
        if let Some(outcome) = random(x, &file).or_else(|| index(x, &file)) {
            return outcome;
        }
        if x.settings().autoindex && reads {
            return listing(x, &file);
        }
        let shown = shown(&file);
        x.log(
            Level::Error,
            &format!("directory index of \"{shown}\" is forbidden"),
        );
        return Outcome::Status(403);
    }
    let maker = x.config.nodes[x.node].maker;
    if reads && maker.is_none() && x.settings().gzip_static != Extent::Off {
        if let Some(outcome) = twin(x, &file) {
            return outcome;
        }
    }
    let found = match opened::find(x, &file, true) {
        Ok(found) => found,
        Err(missing) => return give_up(x, missing.call, &file, &missing.error),
    };
    if found.facts.is_folder {
        x.location = Some(Location::new(x.with_slash()));
        return Outcome::Status(301);
    }
    if !found.facts.is_file {
        let shown = shown(&file);
        x.log(Level::Crit, &format!("\"{shown}\" is not a regular file"));
        return Outcome::Status(404);
    }
    if posts {
        return Outcome::Status(405);
    }
    let pieces = match maker {
        Some(Maker::Mp4) => film(x, &found, &shown(&file)),
        Some(Maker::Flv) => Ok(flash(x, &found)),
        _ => Ok(None),
    };
    match pieces {
        Ok(pieces) => give(x, found, pieces, false),
        Err(text) => {
            x.log(Level::Error, &text);
            Outcome::Status(500)
        }
    }
}
/// The parts of a film in MP4 for the arguments start and end, which are in seconds.
fn film(x: &Exchange, found: &Opened, name: &str) -> Result<Option<[Piece; 2]>, String> {
    let time = |name| {
        let text = argument(x.args.as_deref()?, name)?;
        thousandths(text)
    };
    let (start, end) = (time(b"start"), time(b"end").filter(|end| *end > 0));
    let begin = start.unwrap_or(0);
    let length = end
        .and_then(|end| end.checked_sub(begin))
        .filter(|length| *length > 0);
    let Some(file) = found
        .file
        .as_ref()
        .filter(|_| start.is_some() || length.is_some())
    else {
        return Ok(None);
    };
    let settings = x.settings();
    let film = Film {
        file,
        align: match found.is_direct {
            true => settings.directio_alignment,
            false => 0,
        },
        size: found.facts.size,
        name,
        most: settings.mp4_max_buffer_size.max(settings.mp4_buffer_size),
    };
    let part = film.cut(&Wish {
        start: begin,
        length,
        from_key: settings.mp4_start_key_frame,
    })?;
    Ok(part.map(|part| [Piece::Bytes(part.head), Piece::File(part.from, part.to)]))
}
/// A number of seconds in thousandths, with up to three digits behind a point that count.
fn thousandths(text: &[u8]) -> Option<u64> {
    let point = text.iter().position(|byte| *byte == b'.');
    let (whole, part) = text.split_at(point.unwrap_or(text.len()));
    let part = part.get(1..).unwrap_or_default();
    let digits = [whole, part].concat();
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let count = whole.len() + 3;
    let digits = digits.iter().chain(b"000").take(count);
    digits.fold(Some(0u64), |all, digit| {
        all?.checked_mul(10)?.checked_add(u64::from(digit - b'0'))
    })
}
/// The parts of a film in FLV from the byte on that the argument start names: its usual head, and
/// the rest of the file.
fn flash(x: &Exchange, found: &Opened) -> Option<[Piece; 2]> {
    let start = argument(x.args.as_deref()?, b"start")?;
    let start = std::str::from_utf8(start)
        .ok()
        .filter(|text| !text.starts_with('+'))?;
    let start = start.parse().ok()?;
    // Sound and pictures, and the size of the head, which nothing is in front of.
    let head = b"FLV\x01\x05\0\0\0\x09\0\0\0\0".to_vec();
    let is_there = (1..found.facts.size).contains(&start);
    is_there.then(|| [Piece::Bytes(head), Piece::File(start, found.facts.size)])
}

/// Answer with a file, or with these pieces of it, or with less of an answer, as the conditions of
/// the client have it.
fn give(x: &mut Exchange, found: Opened, pieces: Option<[Piece; 2]>, is_packed: bool) -> Outcome {
    let settings = x.settings();
    let (size, modified) = (found.facts.size, found.facts.modified);
    let pieces: VecDeque<_> = match pieces {
        Some(pieces) => pieces.into(),
        None => [Piece::File(0, size)].into(),
    };
    let size = pieces.iter().map(Piece::size).sum();
    let etag = settings.etag.then(|| format!("\"{modified:x}-{size:x}\""));
    let reply = Reply {
        status: 200,
        kind: kind(x),
        length: Some(size),
        modified: Some(modified),
        etag,
        is_packed,
        has_ranges: true,
        is_silent: false,
        body: Body {
            file: found.file,
            align: match found.is_direct {
                true => settings.directio_alignment,
                false => 0,
            },
            pieces,
            ..Body::default()
        },
        may_have_trailer: false,
        theirs: None,
    };
    weigh(x, &settings, reply)
}
/// The answer, or less of it, as the conditions of the client have it.
pub fn weigh(x: &Exchange, settings: &Settings, mut reply: Reply) -> Outcome {
    if x.final_status(200) == 200 && reply.status == 200 {
        match condition(x, settings, reply.modified, reply.etag.as_deref()) {
            Some(304) => {
                if let Some(theirs) = &mut reply.theirs {
                    theirs.reason = crate::pages::reason(304).into();
                    // A client can have the body in another coding than the cache.
                    theirs.remove("content-encoding");
                }
                reply = Reply {
                    status: 304,
                    modified: reply.modified,
                    etag: reply.etag,
                    theirs: reply.theirs,
                    ..Reply::default()
                }
            }
            Some(code) => return Outcome::Status(code),
            None => (),
        }
    }
    Outcome::Reply(reply)
}
/// 412 or 304, if the conditions of the client say so: RFC 9110 section 13.2.2.
fn condition(
    x: &Exchange,
    settings: &Settings,
    modified: Option<i64>,
    etag: Option<&str>,
) -> Option<u16> {
    if x.is_inner || x.is_alone {
        return None;
    }
    let field = |name| x.request.field(name);
    // A length can follow the date.
    let date = |text: &[u8]| {
        bu_http::date::parse(text.split(|byte| *byte == b';').next().unwrap_or_default())
    };
    if let Some(list) = field("if-match") {
        if !has_tag(list, etag, false) {
            return Some(412);
        }
    } else if let Some(text) = field("if-unmodified-since") {
        if modified.is_some_and(|modified| date(text).is_none_or(|date| date < modified)) {
            return Some(412);
        }
    }
    if let Some(list) = field("if-none-match") {
        return has_tag(list, etag, true).then_some(304);
    }
    let (since, modified) = (date(field("if-modified-since")?)?, modified?);
    let is_same = match settings.if_modified_since {
        Since::Off => false,
        Since::Exact => since == modified,
        Since::Before => since >= modified,
    };
    is_same.then_some(304)
}
/// Whether a list of tags has this one. A weak comparison passes over the mark of weak ones.
pub fn has_tag(list: &[u8], etag: Option<&str>, is_weak: bool) -> bool {
    if list.trim_ascii() == b"*" {
        return true;
    }
    let Some(etag) = etag else {
        return false;
    };
    let etag = etag.strip_prefix("W/").filter(|_| is_weak).unwrap_or(etag);
    list.split(|byte| *byte == b',')
        .map(<[u8]>::trim_ascii)
        .any(|tag| {
            let bare = tag.strip_prefix(b"W/").filter(|_| is_weak).unwrap_or(tag);
            bare == etag.as_bytes()
        })
}

/// The packed file beside a file, if there is one and the client takes it.
fn twin(x: &mut Exchange, file: &[u8]) -> Option<Outcome> {
    let settings = x.settings();
    let is_taken = settings.gzip_static == Extent::Always || crate::reply::takes_gzip(x, &settings);
    if !is_taken && !settings.gzip_vary {
        return None;
    }
    let path = [file, b".gz"].concat();
    let found = opened::find(x, &path, true).ok();
    let found = found.filter(|found| found.facts.is_file)?;
    x.varies = settings.gzip_static == Extent::On;
    is_taken.then(|| give(x, found, None, true))
}

/// Go to any file of the folder, with random_index.
fn random(x: &mut Exchange, folder: &[u8]) -> Option<Outcome> {
    if !x.settings().random_index {
        return None;
    }
    let mut list = match entries(folder) {
        Ok(list) => list,
        Err(error) => {
            let folder = folder.strip_suffix(b"/").unwrap_or(folder);
            return Some(give_up(x, "opendir()", folder, &error));
        }
    };
    list.retain(|entry| entry.is_file);
    let mut bytes = [0; 8];
    let _ = bu_sys::random_bytes(&mut bytes);
    let place = u64::from_ne_bytes(bytes) % (list.len() as u64).max(1);
    let entry = list.get(place as usize)?;
    let path = [&x.path[..], &entry.name].concat();
    Some(Outcome::Uri(path, x.args.clone()))
}

/// The answer of empty_gif: a picture of one point that nobody sees.
pub fn pixel(x: &mut Exchange) -> Outcome {
    if x.method != b"GET" && !x.is_head() {
        return Outcome::Status(405);
    }
    let picture = [
        // The size, and two colors.
        &b"GIF89a\x01\0\x01\0\x80\x01\0\0\0\0\xff\xff\xff"[..],
        // The first color lets everything behind it through.
        b"!\xf9\x04\x01\0\0\x01\0",
        // The picture at the corner, and its only point.
        b",\0\0\0\0\x01\0\x01\0\0\x02\x02L\x01\0;",
    ];
    let reply = Reply {
        // Whoever has it already has the right one.
        modified: Some(PIXEL_TIME),
        ..Reply::text(200, Some(b"image/gif".into()), picture.concat())
    };
    let settings = x.settings();
    weigh(x, &settings, reply)
}
/// Mon, 28 Sep 1970 06:00:00 GMT, as the original has it.
const PIXEL_TIME: i64 = 23_349_600;

/// Go to the first index that is there.
fn index(x: &mut Exchange, folder: &[u8]) -> Option<Outcome> {
    let settings = x.settings();
    for (place, name) in settings.index.iter().enumerate() {
        let name = x.expand(name);
        if name.starts_with(b"/") {
            return Some(Outcome::Uri(name, x.args.clone()));
        }
        let file = [folder, &name].concat();
        if name.is_empty() || is_unsafe(&name) {
            continue;
        }
        let error = match opened::find(x, &file, true) {
            Ok(found) if found.facts.is_folder => continue,
            Ok(_) => return Some(Outcome::Uri([&x.path[..], &name].concat(), x.args.clone())),
            Err(missing) => missing.error,
        };
        let (code, level) = trouble(&error);
        // Without its folder no other index can be there either.
        let is_all = error.kind() != io::ErrorKind::NotFound
            || place == 0 && fs::metadata(as_path(folder)).is_err();
        if is_all {
            let what = if code == 403 {
                "is forbidden"
            } else {
                "is not found"
            };
            let shown = shown(&file);
            if code != 404 || settings.log_not_found {
                x.log(
                    level,
                    &format!("\"{shown}\" {what} ({})", crate::log::cause(&error)),
                );
            }
            return Some(Outcome::Status(code));
        }
    }
    None
}

struct Entry {
    name: Vec<u8>,
    is_folder: bool,
    is_file: bool,
    modified: i64,
    size: u64,
}
/// The entries of a folder, folders first, without those whose names begin with a dot.
fn entries(folder: &[u8]) -> io::Result<Vec<Entry>> {
    let mut list = Vec::new();
    for entry in fs::read_dir(as_path(folder))? {
        let entry = entry?;
        let name = std::os::unix::ffi::OsStringExt::into_vec(entry.file_name());
        if name.starts_with(b".") {
            continue;
        }
        // A link that leads nowhere is listed as the link that it is.
        let found = fs::metadata(entry.path()).or_else(|_| entry.metadata());
        let found = match found {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            found => found?,
        };
        list.push(Entry {
            name,
            is_folder: found.is_dir(),
            is_file: found.is_file(),
            modified: found.mtime(),
            size: found.len(),
        });
    }
    list.sort_by(|a, b| (b.is_folder, &a.name).cmp(&(a.is_folder, &b.name)));
    Ok(list)
}

fn listing(x: &mut Exchange, folder: &[u8]) -> Outcome {
    let settings = x.settings();
    let list = match entries(folder) {
        Ok(list) => list,
        Err(error) => return give_up(x, "opendir()", folder, &error),
    };
    let mut format = settings.autoindex_format;
    let mut callback = Vec::new();
    if format == Listing::Jsonp {
        callback = x
            .value(&crate::value::Var::Argument(b"callback".into()))
            .unwrap_or_default();
        // Nothing but a name may come in front of the list.
        let is_name = |byte: &u8| byte.is_ascii_alphanumeric() || b"_$.".contains(byte);
        if callback.is_empty() || !callback.iter().all(is_name) {
            format = Listing::Json;
        }
    }
    let (kind, text) = match format {
        Listing::Html => ("text/html", html(x, &settings, &list)),
        Listing::Xml => ("text/xml; charset=utf-8", xml(&list)),
        Listing::Json => ("application/json", json(&list)),
        Listing::Jsonp => {
            let start = [b"/* callback */\r\n", &callback[..], b"("].concat();
            (
                "application/javascript",
                [&start[..], &json(&list), b");"].concat(),
            )
        }
    };
    let mut reply = Reply::text(200, Some(kind.into()), text);
    reply.length = None;
    Outcome::Reply(reply)
}
/// Text within HTML or XML.
pub fn escape_html(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for &byte in text {
        match byte {
            b'<' => out.extend(b"&lt;"),
            b'>' => out.extend(b"&gt;"),
            b'&' => out.extend(b"&amp;"),
            b'"' => out.extend(b"&quot;"),
            byte => out.push(byte),
        }
    }
    out
}
fn html(x: &mut Exchange, settings: &Settings, list: &[Entry]) -> Vec<u8> {
    const WIDTH: usize = 50;
    let is_wide = match &settings.charset {
        Some(charset) => x.expand(charset).eq_ignore_ascii_case(b"utf-8"),
        None => false,
    };
    let title = escape_html(&x.path);
    let mut out = [
        b"<html>\r\n<head><title>Index of ",
        &title[..],
        b"</title></head>\r\n<body>\r\n<h1>Index of ",
        &title,
        b"</h1><hr><pre><a href=\"../\">../</a>\r\n",
    ]
    .concat();
    const DATE: &str = "%d-%b-%Y %H:%M";
    // Files that were written together share their date.
    let mut last = (None, String::new());
    for entry in list {
        let end: &[u8] = if entry.is_folder { b"/" } else { b"" };
        let mut shown = [&entry.name, end].concat();
        // The ends of the characters, or of the bytes where no character set is known.
        let is_start = |byte: &u8| !is_wide || *byte & 0xc0 != 0x80;
        let count = |text: &[u8]| text.iter().filter(|byte| is_start(byte)).count();
        let mut width = count(&shown);
        let mut tail: &[u8] = b"";
        if width > WIDTH {
            let starts = shown.iter().enumerate().filter(|(_, byte)| is_start(byte));
            let cut = starts
                .map(|(at, _)| at)
                .nth(WIDTH - 3)
                .unwrap_or(shown.len());
            shown.truncate(cut);
            (tail, width) = (b"..&gt;", WIDTH);
        }
        out.extend(b"<a href=\"");
        out.extend(encode(&entry.name, Escaped::Name));
        out.extend(end);
        out.extend(b"\">");
        out.extend(escape_html(&shown));
        out.extend(tail);
        out.extend(b"</a>");
        out.resize(out.len() + WIDTH + 1 - width, b' ');
        if last.0 != Some(entry.modified) {
            let date = match settings.autoindex_localtime {
                true => x.clock.local(entry.modified, DATE),
                false => utc(entry.modified, DATE),
            };
            last = (Some(entry.modified), date);
        }
        let size = match (entry.is_folder, settings.autoindex_exact_size) {
            (true, true) => format!("{:>19}", "-"),
            (false, true) => format!("{:>19}", entry.size),
            (true, false) => format!("{:>7}", "-"),
            (false, false) => format!("{:>7}", rounded(entry.size)),
        };
        out.extend_from_slice(last.1.as_bytes());
        out.push(b' ');
        out.extend_from_slice(size.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out.extend(b"</pre><hr></body>\r\n</html>\r\n");
    out
}
/// A size of four digits at most, in the greatest unit that it fills.
fn rounded(size: u64) -> String {
    let half = |unit: u64| (size + unit / 2) / unit;
    match size {
        0x4000_0000.. => format!("{}G", half(1 << 30)),
        0x10_0000.. => format!("{}M", half(1 << 20)),
        10_000.. => format!("{}K", half(1 << 10)),
        _ => size.to_string(),
    }
}
fn utc(second: i64, format: &str) -> String {
    Timestamp::new(second, 0)
        .and_then(|time| Zone::utc().format(time, format))
        .unwrap_or_default()
}
fn xml(list: &[Entry]) -> Vec<u8> {
    let mut out = b"<?xml version=\"1.0\"?>\r\n<list>\r\n".to_vec();
    for entry in list {
        let time = utc(entry.modified, "%Y-%m-%dT%H:%M:%SZ");
        let (kind, size) = match entry.is_folder {
            true => ("directory", String::new()),
            false => ("file", format!(" size=\"{}\"", entry.size)),
        };
        out.extend(format!("<{kind} mtime=\"{time}\"{size}>").as_bytes());
        out.extend(escape_html(&entry.name));
        out.extend(format!("</{kind}>\r\n").as_bytes());
    }
    out.extend(b"</list>\r\n");
    out
}
fn json(list: &[Entry]) -> Vec<u8> {
    let mut out = b"[".to_vec();
    for (place, entry) in list.iter().enumerate() {
        out.extend(if place == 0 {
            &b"\r\n{ \"name\":\""[..]
        } else {
            b",\r\n{ \"name\":\""
        });
        crate::log::escape(crate::log::Escape::Json, Some(&entry.name), &mut out);
        let date = bu_http::date::format(entry.modified);
        let (kind, size) = match entry.is_folder {
            true => ("directory", String::new()),
            false => ("file", format!(", \"size\":{}", entry.size)),
        };
        out.extend(format!("\", \"type\":\"{kind}\", \"mtime\":\"{date}\"{size} }}").as_bytes());
    }
    out.extend(b"\r\n]");
    out
}
