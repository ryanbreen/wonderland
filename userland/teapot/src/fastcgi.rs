//! What goes to a FastCGI application and what comes back: the records of the FastCGI
//! Specification, version 1.0 (<https://fastcgi-archives.github.io/FastCGI_Specification.html>),
//! whose sections are named here. Each connection has one request at a time, with the number 1.
use crate::{caching::Caching, conf::Settings, serve::Exchange};

/// The types of records: section 8.
const BEGIN_REQUEST: u8 = 1;
const END_REQUEST: u8 = 3;
const PARAMS: u8 = 4;
pub const STDIN: u8 = 5;
const STDOUT: u8 = 6;
const STDERR: u8 = 7;
const VERSION: u8 = 1;
const RESPONDER: u8 = 1;
const KEEP_CONN: u8 = 1;
const HEADER: usize = 8;
/// The largest content of a record that is written here. It is a multiple of 8 bytes, as section
/// 3.3 recommends, so that only the last one of a stream needs padding.
const LARGEST: usize = 0x8000;

fn record(out: &mut Vec<u8>, kind: u8, content: &[u8]) {
    let padding = content.len().wrapping_neg() % 8;
    let [high, low] = (content.len() as u16).to_be_bytes();
    out.extend([VERSION, kind, 0, 1, high, low, padding as u8, 0]);
    out.extend(content);
    out.resize(out.len() + padding, 0);
}
/// A part of a stream, in as many records as it needs. Nothing in it ends the stream.
pub fn stream(out: &mut Vec<u8>, kind: u8, content: &[u8]) {
    for part in content.chunks(LARGEST) {
        record(out, kind, part);
    }
}
pub fn end_stream(out: &mut Vec<u8>, kind: u8) {
    record(out, kind, b"");
}
/// A name and its value: section 3.4.
fn pair(out: &mut Vec<u8>, name: &[u8], value: &[u8]) {
    for size in [name.len(), value.len()] {
        match size {
            0..=127 => out.push(size as u8),
            _ => out.extend((size as u32 | 1 << 31).to_be_bytes()),
        }
    }
    out.extend(name);
    out.extend(value);
}

/// Follows the records of an answer.
#[derive(Default)]
pub struct Records {
    /// The bytes that came, up to the beginning of a record or of a part of its content.
    input: Vec<u8>,
    /// The type of the present record, and how much of its content and of its padding follows.
    kind: u8,
    left: usize,
    padding: usize,
    /// What the present record of STDERR has so far.
    error: Vec<u8>,
    /// Whether STDOUT is over, and whether the request is.
    has_all: bool,
    is_over: bool,
    /// What is wrong with a record. Nothing behind it counts.
    fault: Option<String>,
}
impl Records {
    /// Where more bytes of the connection go.
    pub fn end(&mut self) -> &mut Vec<u8> {
        &mut self.input
    }
    /// Take what came apart. The content of STDOUT goes to `out`, and the texts of STDERR come
    /// back, each with the size that `out` had by then.
    pub fn take(&mut self, out: &mut Vec<u8>) -> Vec<(usize, Vec<u8>)> {
        let mut errors = Vec::new();
        let mut at = 0;
        while self.fault.is_none() && !self.is_over {
            let rest = &self.input[at..];
            if self.left > 0 {
                let count = self.left.min(rest.len());
                match self.kind {
                    STDOUT => out.extend(&rest[..count]),
                    STDERR => self.error.extend(&rest[..count]),
                    _ => (),
                }
                self.left -= count;
                at += count;
                if self.left > 0 {
                    break;
                }
                if self.kind == STDERR {
                    errors.push((out.len(), std::mem::take(&mut self.error)));
                }
                continue;
            }
            if self.padding > 0 {
                let count = self.padding.min(rest.len());
                self.padding -= count;
                at += count;
                if self.padding > 0 {
                    break;
                }
                continue;
            }
            // An end of the request counts once all of its record is here.
            if self.kind == END_REQUEST {
                self.is_over = true;
                break;
            }
            let Some((header, _)) = rest.split_first_chunk::<HEADER>() else {
                break;
            };
            at += HEADER;
            self.begin(*header);
        }
        self.input.drain(..at);
        errors
    }
    /// Look at the header of a record: section 3.3.
    fn begin(&mut self, header: [u8; HEADER]) {
        let [version, kind, id_high, id_low, high, low, padding, _] = header;
        let size = usize::from(u16::from_be_bytes([high, low]));
        let fault = match () {
            () if version != VERSION => {
                format!("upstream sent unsupported FastCGI protocol version: {version}")
            }
            () if !matches!(kind, STDOUT | STDERR | END_REQUEST) => {
                format!("upstream sent invalid FastCGI record type: {kind}")
            }
            () if id_high != 0 => {
                format!("upstream sent unexpected FastCGI request id high byte: {id_high}")
            }
            () if id_low != 1 => {
                format!("upstream sent unexpected FastCGI request id low byte: {id_low}")
            }
            () => {
                (self.kind, self.left, self.padding) = (kind, size, usize::from(padding));
                self.has_all |= kind == STDOUT && size == 0;
                return;
            }
        };
        self.fault = Some(fault);
    }
    /// Whether the application has said all: at the end of its output or of the request.
    pub fn has_all(&self) -> bool {
        self.has_all || self.is_over
    }
    /// Whether it has said that the request is over, too.
    pub fn is_over(&self) -> bool {
        self.is_over
    }
    /// Whether another request can have the connection.
    pub fn is_free(&self) -> bool {
        self.is_over && self.input.is_empty()
    }
    /// Why no head comes, if what is here has no whole one.
    pub fn no_head(&self) -> Option<String> {
        match self.fault.clone() {
            None if self.has_all => Some("upstream prematurely closed FastCGI stdout".into()),
            None if self.is_over => {
                let kind = END_REQUEST;
                Some(format!("upstream sent unexpected FastCGI record: {kind}"))
            }
            fault => fault,
        }
    }
    pub fn fault(&self) -> Option<&str> {
        self.fault.as_deref()
    }
}

impl Exchange {
    /// All that goes to an application before the body of the request: the beginning, and the
    /// parameters.
    pub fn fastcgi_head(&mut self, settings: &Settings, cache: Option<&Caching>) -> Vec<u8> {
        let mut content = Vec::with_capacity(1024);
        for (name, value) in self.params(&settings.fastcgi, cache) {
            pair(&mut content, &name, &value);
        }
        let mut out = Vec::with_capacity(content.len() + 64);
        let flags = if settings.fastcgi_keep_conn {
            KEEP_CONN
        } else {
            0
        };
        record(
            &mut out,
            BEGIN_REQUEST,
            &[0, RESPONDER, flags, 0, 0, 0, 0, 0],
        );
        stream(&mut out, PARAMS, &content);
        end_stream(&mut out, PARAMS);
        out
    }
}

#[test]
fn records_of_an_answer() {
    let mut whole = Vec::new();
    record(&mut whole, STDERR, b"a warning");
    record(&mut whole, STDOUT, b"Status: 404\n\nab");
    record(&mut whole, STDOUT, b"c");
    record(&mut whole, STDERR, b"another");
    end_stream(&mut whole, STDOUT);
    record(&mut whole, END_REQUEST, &[0; 8]);
    // Whole, and one byte after the other.
    for step in [whole.len(), 1] {
        let (mut records, mut out, mut errors) = (Records::default(), Vec::new(), Vec::new());
        for part in whole.chunks(step) {
            assert!(!records.is_over && records.no_head().is_none() || records.has_all);
            records.end().extend(part);
            errors.extend(records.take(&mut out));
        }
        assert_eq!(
            (&out[..], &errors[..]),
            (
                &b"Status: 404\n\nabc"[..],
                &[(0, b"a warning".to_vec()), (16, b"another".to_vec())][..]
            )
        );
        assert!(records.is_free() && records.fault().is_none());
        let (head, size) = crate::proxy::Head::of_cgi(&out, false).unwrap().unwrap();
        assert_eq!((head.status, size), (404, 13));
        assert_eq!(head.reason, b"Not Found");
    }
    // What comes behind the end is for nobody, and neither is an answer to another request.
    let mut records = Records::default();
    records.end().extend([&whole[..], b"x"].concat());
    records.take(&mut Vec::new());
    assert!(records.has_all() && !records.is_free());
    for (place, value) in [(0, 2), (1, 10), (2, 1), (3, 2)] {
        let mut other = whole.clone();
        other[place] = value;
        let (mut records, mut out) = (Records::default(), Vec::new());
        records.end().extend(other);
        records.take(&mut out);
        assert!(records.fault().is_some() && out.is_empty() && !records.has_all());
    }
}
#[test]
fn sizes_of_parameters() {
    let mut out = Vec::new();
    pair(&mut out, b"a", &[b'v'; 128]);
    assert_eq!(out[..7], [1, 128, 0, 0, 128, b'a', b'v']);
    out.clear();
    stream(&mut out, STDIN, &vec![1; LARGEST + 1]);
    assert_eq!(out.len(), LARGEST + 3 * HEADER);
    assert_eq!(out[HEADER + LARGEST..][..HEADER], [1, 5, 0, 1, 0, 1, 7, 0]);
}
