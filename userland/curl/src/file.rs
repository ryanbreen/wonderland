//! file:// URLs, which read and write files of this computer.
use super::{
    address::{self, Parts},
    body::{self, Cursor},
    connect, login, meter,
    output::{How, FULL},
    split, trace,
    transfer::{duration, held, sending, Counted, Try, UNREAD},
    Result,
};
use bu_http::{date, Paced};
use std::{
    cell::Cell,
    ffi::OsStr,
    fs::{File, Metadata},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
    },
    time::SystemTime,
};

/// The file of an upload takes no more bytes.
pub(crate) const UNSENT: super::Error = (55, "Failed sending data to the peer");
const BEYOND: super::Error = (36, "failed to resume file:// transfer");
const RANGE: super::Error = (33, "Requested range was not delivered by the server");

pub(crate) fn fetch(this: &mut Try, parts: &Parts) -> Result<()> {
    let _ = duration(this.opts.get("max-time"))?;
    connect::check(this.opts)?;
    let mut parts = parts.clone();
    let target = address::local(this.opts, &mut parts)?;
    if !this.opts.has("user") {
        login::asked(this.opts)?;
    }
    this.info.effective = parts.whole(&target);
    let id = this.shared.connection();
    trace::connection(id);
    let path = bu_http::url::decode(split(&target, b'?').0);
    if path.contains(&0) {
        return Err((3, "URL using bad/illegal format or missing URL"));
    }
    let name = OsStr::from_bytes(&path);
    let result = if this.put {
        put(this, name)
    } else {
        get(this, name)
    };
    this.info.connection = Some(id);
    if result.is_ok() {
        trace::info(&format!("shutting down connection #{id}"));
    }
    result
}

fn put(this: &mut Try, name: &OsStr) -> Result<()> {
    let offset = match this.sink.how {
        How::Resume(offset) => offset,
        _ => 0,
    };
    let body = this.body.map(|body| body.bytes.after(offset));
    let body = body.unwrap_or_else(|| Vec::new().into());
    let source = body.clone();
    let mut body = Cursor::new(body);
    let mut how = File::options();
    let more = offset > 0;
    let mode = this
        .opts
        .get("create-file-mode")
        .map(String::from_utf8_lossy);
    let mode = mode.and_then(|mode| u32::from_str_radix(&mode, 8).ok());
    how.write(true).create(true).append(more).truncate(false);
    how.mode(mode.unwrap_or(0o644));
    let opened = how.open(name).and_then(|file| {
        let meta = file.metadata()?;
        // A file that goes to itself, perhaps by another name, still has to be read. Each of
        // its bytes stays where it is. One that goes behind itself would have no end.
        if meta.is_file() && (more || !source.within(&meta)) {
            if !more || source.flow().is_some() {
                body::save(name.as_ref(), &meta)?;
            }
            if !more {
                file.set_len(0)?;
            }
        }
        Ok(file)
    });
    let Ok(mut file) = opened else {
        let name = name.to_string_lossy();
        return Err(super::message(
            23,
            format!("cannot open {name} for writing"),
        ));
    };
    this.begin();
    meter::upload(body.left());
    this.info.reached = true;
    while !body.over() {
        let bytes = body.next(1 << 16).map_err(sending)?;
        file.write_all(bytes).map_err(|_| UNSENT)?;
        let count = bytes.len();
        meter::sent(count);
        this.info.uploaded += count as u64;
        body.consume(count);
    }
    Ok(())
}

fn get(this: &mut Try, name: &OsStr) -> Result<()> {
    let opened = File::open(name).and_then(|file| {
        let meta = file.metadata()?;
        Ok((file, meta))
    });
    let Ok((mut file, meta)) = opened else {
        let name = name.to_string_lossy();
        return Err(super::message(37, format!("Couldn't open file {name}")));
    };
    this.begin();
    this.info.reached = true;
    let modified = seconds(&meta);
    this.info.modified = modified;
    let opts = this.opts;
    let part = opts.has("range") || matches!(this.sink.how, How::Resume(1..));
    let since = this.job.plan.since;
    if since.is_some_and(|since| since.passes_over(modified, part)) {
        // Leave the file that this one would have replaced.
        return Ok(());
    }
    if this.sink.empties(&meta) {
        let name = name.to_string_lossy();
        return Err(super::message(
            23,
            format!("{name} is the output too, which would destroy it"),
        ));
    }
    let mut text = Vec::new();
    if meta.is_file() {
        text.extend(format!("Content-Length: {}\r\n", meta.len()).bytes());
        text.extend(b"Accept-ranges: bytes\r\n");
    }
    if let Some(at) = modified {
        text.extend(format!("Last-Modified: {}\r\n", date::format(at)).bytes());
    }
    text.extend(b"\r\n");
    // There is no status line.
    this.info.header = [b"\n", &text[..]].concat();
    if let Some(file) = &mut *held(&this.job.plan.dump) {
        file.write_all(&text).map_err(|_| FULL)?;
    }
    if opts.has("head") || opts.has("include") {
        this.put(&text)?;
        if opts.has("head") {
            meter::expect(Some(meta.len()));
            return this.sink.finish();
        }
    }
    if meta.is_dir() {
        let names = std::fs::read_dir(name).and_then(Iterator::collect::<io::Result<Vec<_>>>);
        let names = names.map_err(|_| UNREAD)?.into_iter();
        let mut names: Vec<_> = names.map(|entry| entry.file_name().into_vec()).collect();
        names.retain(|name| !name.starts_with(b"."));
        names.sort();
        let mut text = Vec::new();
        for name in names {
            text.extend([&name[..], b"\n"].concat());
        }
        trace::got(&text);
        this.put(&text)?;
        this.info.size = text.len() as u64;
        meter::got(text.len());
        return this.sink.finish();
    }
    let (start, count) = span(this, meta.len())?;
    file.seek(SeekFrom::Start(start)).map_err(|_| UNREAD)?;
    meter::expect(Some(count));
    let mut input = file.take(count);
    let written = Cell::new(0);
    let counted = Counted::new(&mut *this.sink, opts, &written);
    let mut out = Paced::new(counted, opts.size("limit-rate"), this.deadline)
        .since(this.info.start)
        .whole();
    let mut held = vec![0; 1 << 16];
    loop {
        let n = input.read(&mut held).map_err(|_| UNREAD)?;
        if n == 0 {
            break;
        }
        trace::got(&held[..n]);
        let done = out.write_all(&held[..n]);
        this.info.size = written.get();
        if let Err(error) = done {
            let other = super::transfer::transport(error);
            return Err(this.sink.cause(other));
        }
        meter::got(n);
    }
    this.sink.finish()
}
fn seconds(meta: &Metadata) -> Option<i64> {
    let after = meta.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH);
    i64::try_from(after.ok()?.as_secs()).ok()
}

/// The first byte to read, and how many. Only the first range counts, and no more of it than what
/// is a number: "3-x" goes to the end.
fn span(this: &Try, length: u64) -> Result<(u64, u64)> {
    if let How::Resume(offset) = this.sink.how {
        let left = length.checked_sub(offset).ok_or(BEYOND)?;
        return Ok((offset, left));
    }
    let Some(range) = this.opts.get("range") else {
        return Ok((0, length));
    };
    let number = |text: &[u8]| -> (Option<u64>, usize) {
        let digits = text.iter().take_while(|b| b.is_ascii_digit()).count();
        let text = std::str::from_utf8(&text[..digits]).unwrap_or_default();
        (text.parse().ok(), digits)
    };
    if let Some(last) = range.strip_prefix(b"-") {
        return match number(last).0.map(|count| count.min(length)) {
            Some(0) if length > 0 => Err(RANGE),
            count => Ok((length - count.unwrap_or(length), count.unwrap_or(length))),
        };
    }
    let (first, digits) = number(range);
    let first = first.ok_or(RANGE)?;
    let last = range[digits..]
        .strip_prefix(b"-")
        .and_then(|rest| number(rest).0);
    if last.is_some_and(|last| last < first) {
        return Err(RANGE);
    }
    let left = length.checked_sub(first).ok_or(BEYOND)?;
    let count = last.map_or(left, |last| (last - first).saturating_add(1));
    Ok((first, count.min(left)))
}
