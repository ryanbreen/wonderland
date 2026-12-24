//! file:// URLs, which read and write files of this computer.
use super::{
    address::Parts,
    meter,
    output::How,
    split, trace,
    transfer::{duration, Counted, Try, UNREAD},
    Result, BAD,
};
use bu_http::{date, Paced};
use std::{
    cell::Cell,
    ffi::OsStr,
    fs::{File, Metadata},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    time::SystemTime,
};

pub(crate) fn fetch(this: &mut Try, parts: &Parts) -> Result<()> {
    if !matches!(&parts.host[..], b"" | b"localhost" | b"127.0.0.1") {
        return Err((3, "URL rejected: Bad file:// URL"));
    }
    let _ = duration(this.opts.get("max-time"))?;
    this.info.effective = parts.whole(&parts.path);
    let id = this.shared.connection();
    trace::connection(id);
    let path = bu_http::url::decode(&parts.path);
    let name = OsStr::from_bytes(&path);
    let result = if this.put {
        put(this, name)
    } else {
        get(this, name)
    };
    if result.is_ok() {
        trace::info(&format!("shutting down connection #{id}"));
    } else {
        this.info.connection = Some(id);
    }
    result
}

fn put(this: &mut Try, name: &OsStr) -> Result<()> {
    const FAILED: super::Error = (23, "Failed writing body");
    let bytes = this.body.map_or(&b""[..], |body| &body.bytes);
    let offset = match this.sink.how {
        How::Resume(offset) => offset,
        _ => 0,
    };
    let bytes = bytes.get(offset as usize..).unwrap_or_default();
    let mut how = File::options();
    let more = offset > 0;
    how.write(true).create(true).append(more).truncate(!more);
    let Ok(mut file) = how.open(name) else {
        let name = name.to_string_lossy();
        return Err(super::message(
            26,
            format!("cannot open {name} for writing"),
        ));
    };
    this.begin();
    meter::upload(Some(bytes.len() as u64));
    this.info.reached = true;
    file.write_all(bytes).map_err(|_| FAILED)?;
    meter::sent(bytes.len());
    this.info.uploaded = bytes.len() as u64;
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
    let unwanted = this.job.plan.since.zip(modified);
    if unwanted.is_some_and(|(since, at)| since.excludes(200, Some(at))) {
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
    if opts.has("head") || opts.has("include") {
        let mut text = Vec::new();
        if meta.is_file() {
            text.extend(format!("Content-Length: {}\r\n", meta.len()).bytes());
        }
        text.extend(b"Accept-ranges: bytes\r\n");
        if let Some(at) = modified {
            text.extend(format!("Last-Modified: {}\r\n", date::format(at)).bytes());
        }
        text.extend(b"\r\n");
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
        this.put(&text)?;
        meter::got(text.len());
        return this.sink.finish();
    }
    let (start, count) = span(this, meta.len())?;
    file.seek(SeekFrom::Start(start)).map_err(|_| UNREAD)?;
    meter::expect(Some(count));
    let mut input = file.take(count);
    let written = Cell::new(0);
    let counted = Counted::new(&mut *this.sink, opts, &written);
    let mut out = Paced::new(counted, opts.size("limit-rate"), this.deadline);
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

/// The first byte to read, and how many.
fn span(this: &Try, length: u64) -> Result<(u64, u64)> {
    const RESUME: super::Error = (36, "Offset is beyond the end of the file");
    if let How::Resume(offset) = this.sink.how {
        let left = length.checked_sub(offset).ok_or(RESUME)?;
        return Ok((offset, left));
    }
    let Some(range) = this.opts.get("range") else {
        return Ok((0, length));
    };
    let number = |text: &[u8]| std::str::from_utf8(text).ok()?.parse::<u64>().ok();
    let (first, last) = split(range, b'-');
    if first.is_empty() {
        let count = number(last).ok_or(BAD)?.min(length);
        return Ok((length - count, count));
    }
    let first = number(first).ok_or(BAD)?;
    let left = length.checked_sub(first).ok_or(RESUME)?;
    if last.is_empty() {
        return Ok((first, left));
    }
    let count = number(last).ok_or(BAD)?.saturating_sub(first) + 1;
    Ok((first, count.min(left)))
}
