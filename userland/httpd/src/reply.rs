//! What goes back to a client: a file, a redirect, or a page that says why not.
use crate::{request::Request, Client, Failure, Server};
use bu_time::{Timestamp, Zone};
use std::{
    fs::{self, File, Metadata},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const NOT_FOUND: &str = "The requested URL was not found";
const TYPES: &[(&str, &str)] = &[
    ("avi", "video/x-msvideo"),
    ("c", "text/plain"),
    ("css", "text/css"),
    ("gif", "image/gif"),
    ("h", "text/plain"),
    ("htm", "text/html"),
    ("html", "text/html"),
    ("jpeg", "image/jpeg"),
    ("jpg", "image/jpeg"),
    ("js", "application/javascript"),
    ("mid", "audio/midi"),
    ("midi", "audio/midi"),
    ("mov", "video/quicktime"),
    ("mp3", "audio/mpeg"),
    ("mpe", "video/mpeg"),
    ("mpeg", "video/mpeg"),
    ("png", "image/png"),
    ("qt", "video/quicktime"),
    ("svg", "image/svg+xml"),
    ("txt", "text/plain"),
    ("wav", "audio/wav"),
];

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        206 => "Partial Content",
        302 => "Found",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        501 => "Not Implemented",
        _ => "Bad Gateway",
    }
}

fn date(time: SystemTime) -> io::Result<String> {
    // A file from before 1970 is as old as one from then.
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let format = "%a, %d %b %Y %H:%M:%S GMT";
    i64::try_from(seconds)
        .ok()
        .and_then(|seconds| Timestamp::new(seconds, 0).ok())
        .and_then(|time| Zone::utc().format(time, format).ok())
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

fn head(status: u16, fields: &[(&str, &[u8])]) -> io::Result<Vec<u8>> {
    let mut head = format!("HTTP/1.1 {status} {}\r\n", reason(status)).into_bytes();
    let now = date(SystemTime::now())?;
    let first: [(&str, &[u8]); 2] = [("Date", now.as_bytes()), ("Connection", b"close")];
    for (name, value) in first.iter().chain(fields) {
        head.extend([name.as_bytes(), b": ", value, b"\r\n"].concat());
    }
    head.extend(b"\r\n");
    Ok(head)
}

/// `bytes=FIRST-LAST` or `bytes=FIRST-`, when the file has them. Anything
/// else gets the whole file, as RFC 9110 lets a server do.
fn range(text: &[u8], size: u64) -> Option<(u64, u64)> {
    let text = std::str::from_utf8(text).ok()?.strip_prefix("bytes=")?;
    let (first, last) = text.split_once('-')?;
    let number = |text: &str| {
        let digits = text.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| text.parse::<u64>().ok()).flatten()
    };
    let first = number(first)?;
    let last = match last {
        "" => size.checked_sub(1)?,
        last => number(last)?.min(size.checked_sub(1)?),
    };
    (first <= last).then_some((first, last))
}

fn takes_gzip(request: &Request) -> bool {
    let accepted = request.field("accept-encoding").unwrap_or_default();
    accepted.split(|&b| b == b',').any(|coding| {
        let mut words = coding.split(|&b| b == b';').map(<[u8]>::trim_ascii);
        let gzip = words
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case(b"gzip"));
        // A weight of zero is a no.
        gzip && !words.any(|word| {
            let weight = word
                .strip_prefix(b"q=")
                .or_else(|| word.strip_prefix(b"Q="));
            weight.is_some_and(|w| w.iter().all(|&b| matches!(b, b'0' | b'.')))
        })
    })
}

fn open(path: &Path) -> Option<(File, Metadata)> {
    // Look first: opening a FIFO would wait for its writer.
    fs::metadata(path).ok().filter(Metadata::is_file)?;
    let file = File::open(path).ok()?;
    let data = file.metadata().ok().filter(Metadata::is_file)?;
    Some((file, data))
}

impl Server {
    /// Send the page for an error, or for a redirect, which has none.
    pub fn refuse(
        &self,
        client: &mut Client,
        status: u16,
        text: &str,
        headers_only: bool,
    ) -> io::Result<()> {
        let challenge = format!("Basic realm=\"{}\"", self.realm);
        let mut fields: Vec<(&str, &[u8])> = vec![("Content-type", b"text/html")];
        if status == 401 {
            fields.push(("WWW-Authenticate", challenge.as_bytes()));
        }
        self.log(client, 1, format_args!("response:{status}"));
        client.output.write_all(&head(status, &fields)?)?;
        if headers_only {
            return Ok(());
        }
        let own = self.pages.iter().find(|(code, _)| *code == status);
        let page = match own {
            Some((_, page)) => page.clone(),
            None => {
                let title = format!("{status} {}", reason(status));
                format!(
                    "<HTML><HEAD><TITLE>{title}</TITLE></HEAD>\n\
                     <BODY><H1>{title}</H1>\n{text}\n</BODY></HTML>\n"
                )
                .into_bytes()
            }
        };
        client.output.write_all(&page)
    }

    pub fn redirect(&self, client: &mut Client, request: &Request) -> io::Result<()> {
        // Made from the path that was looked up, so it can't name another host.
        let mut place = request.path.encode();
        place.push(b'/');
        if let Some(query) = &request.query {
            place.extend([b"?", &query[..]].concat());
        }
        self.log(client, 1, "response:302");
        let fields: [(&str, &[u8]); 2] = [("Content-type", b"text/html"), ("Location", &place)];
        client.output.write_all(&head(302, &fields)?)
    }

    pub fn file(
        &self,
        client: &mut Client,
        request: &Request,
        path: &Path,
        types: &[(Vec<u8>, Vec<u8>)],
    ) -> Result<(), Failure> {
        let mut zipped = path.as_os_str().to_owned().into_vec();
        zipped.extend(b".gz");
        let zipped = PathBuf::from(std::ffi::OsString::from_vec(zipped));
        let zipped = takes_gzip(request).then(|| open(&zipped)).flatten();
        let packed = zipped.is_some();
        let found = zipped.or_else(|| open(path));
        let (mut file, data) = found.ok_or(Failure::Refused(404, NOT_FOUND))?;

        let changed = data.modified()?;
        let seconds = changed
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let size = data.len();
        let tag = format!("\"{seconds:x}-{size:x}\"");
        let known = request.field("if-none-match").unwrap_or_default();
        if known
            .split(|&b| b == b',')
            .any(|known| known.trim_ascii() == tag.as_bytes())
        {
            self.log(client, 1, "response:304");
            let fields: [(&str, &[u8]); 1] = [("Content-type", b"text/html")];
            return Ok(client.output.write_all(&head(304, &fields)?)?);
        }

        // Part of a file that has changed since is no use to the client.
        let same = request
            .field("if-range")
            .is_none_or(|known| known == tag.as_bytes());
        let part = request
            .field("range")
            .filter(|_| same)
            .and_then(|text| range(text, size));
        let (first, length) = part.map_or((0, size), |(first, last)| (first, last - first + 1));
        let extension = path.extension().unwrap_or_default().as_bytes();
        let own = types
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(extension));
        let known = TYPES
            .iter()
            .find(|(name, _)| name.as_bytes().eq_ignore_ascii_case(extension));
        let kind = own
            .map(|(_, kind)| &kind[..])
            .or(known.map(|(_, kind)| kind.as_bytes()));

        let (changed, sent) = (date(changed)?, length.to_string());
        let place = format!(
            "bytes {first}-{}/{size}",
            (first + length).saturating_sub(1)
        );
        let mut fields: Vec<(&str, &[u8])> = Vec::new();
        if let Some(kind) = kind {
            fields.push(("Content-type", kind));
        }
        if part.is_some() {
            fields.push(("Content-Range", place.as_bytes()));
        }
        fields.push(("Accept-Ranges", b"bytes"));
        fields.push(("Last-Modified", changed.as_bytes()));
        fields.push(("ETag", tag.as_bytes()));
        fields.push(("Content-Length", sent.as_bytes()));
        if packed {
            fields.push(("Content-Encoding", b"gzip"));
        }
        let status = if part.is_some() { 206 } else { 200 };
        self.log(client, 1, format_args!("response:{status}"));
        client.output.write_all(&head(status, &fields)?)?;
        if request.method != b"HEAD" {
            file.seek(SeekFrom::Start(first))?;
            io::copy(&mut file.take(length), &mut client.output)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        for (text, expected) in [
            ("bytes=1-3", Some((1, 3))),
            ("bytes=2-", Some((2, 5))),
            ("bytes=4-99", Some((4, 5))),
            ("bytes=-2", None),
            ("bytes=6-", None),
            ("bytes=3-2", None),
            ("bytes=0-1,3-4", None),
            ("lines=1-2", None),
        ] {
            assert_eq!(range(text.as_bytes(), 6), expected, "{text}");
        }
        assert_eq!(range(b"bytes=0-", 0), None);
    }
}
