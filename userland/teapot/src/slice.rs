//! A body that comes in slices, each the answer to a request of its own: `slice`.
use crate::{
    conf::Level,
    relay::Pulled,
    serve::{Body, Exchange, Outcome, Reply},
};
use std::io;

/// Where a slice is, and what its answer has to say to be one of the same file as the first.
#[derive(Clone)]
pub struct Slice {
    pub at: u64,
    size: u64,
    /// The size of the file, once an answer said it.
    total: u64,
    etag: Option<Vec<u8>>,
    modified: Option<Vec<u8>>,
}

/// The body of a file whose slices come one after the other.
pub struct Slices {
    /// The slice under way.
    slice: Slice,
    /// What comes of the first, which the request of the client got itself.
    first: Option<Body>,
    /// Where the next byte is in the file.
    at: u64,
    /// Whether the slice there is still to be asked for. The text of add_before_body, which goes
    /// ahead of it, can be the part that is under way.
    is_next: bool,
    /// The bytes that the client gets.
    from: u64,
    to: u64,
}

impl Slice {
    /// The one with the first byte that the client asks for. Several ranges, and those that come
    /// with a condition, can need the whole file.
    fn first(x: &Exchange, size: u64) -> Self {
        let field = x.request.field("range").unwrap_or_default();
        let is_sure = x.request.field("if-range").is_none()
            && !field.contains(&b',')
            && x.settings().max_ranges != 0;
        let digits = field
            .split_at_checked(6)
            .filter(|(unit, _)| is_sure && unit.eq_ignore_ascii_case(b"bytes="))
            .map(|(_, range)| range.split(|byte| *byte == b'-').next().unwrap_or_default());
        let start = digits.and_then(|digits| std::str::from_utf8(digits).ok()?.parse().ok());
        Self {
            at: start.unwrap_or(0_u64) / size * size,
            size,
            total: 0,
            etag: None,
            modified: None,
        }
    }
    /// What $slice_range says.
    pub fn range(&self) -> Vec<u8> {
        let end = self.at.saturating_add(self.size - 1);
        format!("bytes={}-{end}", self.at).into_bytes()
    }
    fn end(&self) -> u64 {
        self.total.min(self.at.saturating_add(self.size))
    }
    /// See whether an answer is this slice. The error says why it is not.
    pub fn check(&mut self, x: &Exchange, status: u16) -> Result<(), String> {
        if status != 206 {
            return Err(format!("unexpected status code {status} in slice response"));
        }
        let field = |name: &str| {
            let mut all = x.upstream_fields.iter();
            let field = all.find(|(known, _)| known.eq_ignore_ascii_case(name.as_bytes()));
            field.map(|(_, value)| value.clone())
        };
        let range = field("content-range").and_then(|range| content_range(&range));
        let (start, end, total) = range.ok_or("invalid range in slice response")?;
        let total = total.ok_or("no complete length in slice response")?;
        let (etag, modified) = (field("etag"), field("last-modified"));
        if self.total == 0 {
            (self.total, self.etag, self.modified) = (total, etag, modified);
        } else if self.etag.is_some() && self.etag != etag {
            return Err("etag mismatch in slice response".into());
        } else if self.etag.is_none() && self.modified != modified {
            return Err("last modified time mismatch in slice response".into());
        } else if self.total != total {
            let text = "size mismatch in slice response";
            return Err(format!("{text}: {} and {total}", self.total));
        }
        match start == self.at && end == self.end() {
            true => Ok(()),
            false => Err(format!("unexpected range in slice response: {start}-{end}")),
        }
    }
}
/// The start of a range, its end, which is the byte behind it, and the size of the file, unless
/// that is a star.
fn content_range(value: &[u8]) -> Option<(u64, u64, Option<u64>)> {
    let (unit, range) = value.split_at_checked(5)?;
    let range = std::str::from_utf8(range).ok()?.strip_prefix(' ')?;
    let (range, total) = range.split_once('/')?;
    let (start, last) = range.split_once('-')?;
    let number = |text: &str| {
        let is_number = text.bytes().all(|byte| byte.is_ascii_digit());
        text.trim().parse::<u64>().ok().filter(|_| is_number)
    };
    let (start, end) = (number(start)?, number(last)?.checked_add(1)?);
    let total = match total {
        "*" => None,
        total => Some(number(total)?),
    };
    let holds = start < end && total.is_none_or(|total| end <= total);
    (unit.eq_ignore_ascii_case(b"bytes") && holds).then_some((start, end, total))
}

impl Slices {
    /// Send only these bytes.
    pub fn cut(&mut self, from: u64, to: u64) {
        (self.from, self.to) = (from, to);
    }
    /// Go on without the first slice, if nothing in it is for the client. It is elsewhere than
    /// the first byte where the client gets more than it asked for.
    pub fn settle(&mut self, x: &mut Exchange) {
        if self.first.is_none() || (self.slice.at..self.slice.end()).contains(&self.from) {
            return;
        }
        x.end_upstream();
        self.first = None;
        self.at = self.from / self.slice.size * self.slice.size;
        self.is_next = true;
    }
    /// Ask for the slice that the next byte begins.
    fn ask(&mut self, x: &mut Exchange) {
        self.slice.at = self.at;
        x.slice = Some(Box::new(self.slice.clone()));
        x.begin_slice(self.slice.clone());
    }
    pub fn is_over(&self) -> bool {
        self.at >= self.to
    }
    /// Append at most so many bytes of what is here.
    pub fn read(&mut self, x: &mut Exchange, out: &mut Vec<u8>, most: usize) -> io::Result<Pulled> {
        while !self.is_over() {
            if std::mem::take(&mut self.is_next) {
                self.ask(x);
            }
            let start = out.len();
            let pulled = match &mut self.first {
                Some(first) => first.read(x, out, most)?,
                None => x.read_part(out, most)?,
            };
            let count = (out.len() - start) as u64;
            let end = self.slice.end();
            match pulled {
                Pulled::Some if self.at + count > end => {
                    x.log(Level::Error, "a slice is longer than its range");
                    return Ok(Pulled::Broken);
                }
                Pulled::Some => {
                    let ahead = self.from.saturating_sub(self.at).min(count);
                    let behind = (self.at + count).saturating_sub(self.to);
                    self.at += count;
                    // Both are at most as large as what was read.
                    out.truncate(out.len() - behind as usize);
                    out.drain(start..start + ahead as usize);
                    if out.len() > start {
                        break;
                    }
                }
                Pulled::End if self.at < end => {
                    x.log(Level::Error, "a slice is shorter than its range");
                    return Ok(Pulled::Broken);
                }
                Pulled::End => {
                    self.first = None;
                    self.is_next = true;
                }
                pulled => return Ok(pulled),
            }
        }
        if self.is_over() {
            // What is left of the last slice is for a cache.
            x.slice = None;
            x.end_upstream();
            x.end_part();
            return Ok(match out.is_empty() {
                true => Pulled::End,
                false => Pulled::Some,
            });
        }
        Ok(Pulled::Some)
    }
}

impl Exchange {
    /// The value of $slice_range, which makes this request the one for the first slice. No other
    /// than that of the client is one for slices.
    pub fn slice_range(&mut self) -> Option<Vec<u8>> {
        let size = self.settings().slice;
        if self.slice.is_none() && !self.is_inner && self.status == 0 && size != 0 {
            self.slice = Some(Box::new(Slice::first(self, size)));
        }
        self.slice.as_deref().map(Slice::range)
    }
    /// Have the answer to the request for the first slice stand for the whole file. The answer
    /// says itself where it is no slice.
    pub fn have_slices(&mut self, mut reply: Reply) -> Outcome {
        if self.is_inner || self.is_alone {
            return Outcome::Reply(reply);
        }
        let Some(mut slice) = self.slice.take() else {
            return Outcome::Reply(reply);
        };
        if reply.status != 206 {
            return Outcome::Reply(reply);
        }
        let checked = slice.check(self, 206);
        self.slice = Some(slice.clone());
        if let Err(text) = checked {
            let text = format!("{text} while reading response header from upstream");
            self.log(Level::Error, &text);
            return Outcome::Reply(Reply {
                status: 206,
                is_silent: true,
                ..Reply::default()
            });
        }
        (reply.status, reply.length, reply.has_ranges) = (200, Some(slice.total), true);
        if let Some(theirs) = &mut reply.theirs {
            theirs.reason = b"OK".into();
            theirs.remove("content-range");
            theirs.remove("accept-ranges");
        }
        reply.body = Body {
            is_open: true,
            slices: Some(Box::new(Slices {
                first: Some(std::mem::take(&mut reply.body)),
                at: slice.at,
                is_next: false,
                from: 0,
                to: slice.total,
                slice: *slice,
            })),
            ..Body::default()
        };
        Outcome::Reply(reply)
    }
}

#[test]
fn ranges_of_answers() {
    let of = |text: &str| content_range(text.as_bytes());
    assert_eq!(of("bytes 0-9/26"), Some((0, 10, Some(26))));
    assert_eq!(of("Bytes 5-5/*"), Some((5, 6, None)));
    for wrong in [
        "bytes",
        "bytes 0-9",
        "bytes=0-9/26",
        "items 0-9/26",
        "bytes 9-0/26",
        "bytes 0-26/26",
        "bytes +0-9/26",
        "bytes 0-9/",
        "bytes 0-18446744073709551615/26",
        "bytes */26",
    ] {
        assert_eq!(of(wrong), None, "{wrong}");
    }
}
