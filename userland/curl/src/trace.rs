//! What -v, --trace, and --trace-ascii tell about a transfer: what this side
//! does, and the bytes in both directions.
use super::console;
use bu_time::{Timestamp, Zone};
use std::{
    cell::Cell,
    fs::File,
    io::Write,
    os::unix::ffi::OsStrExt,
    sync::{Mutex, MutexGuard, PoisonError},
    time::SystemTime,
};

#[derive(Clone, Copy, PartialEq)]
enum Style {
    Off,
    /// -v: marks and lines.
    Lines,
    /// --trace: every byte in hexadecimal digits and as text.
    Bytes,
    /// --trace-ascii: only the text.
    Text,
}
struct Trace {
    style: Style,
    /// The file of --trace. None goes where the messages go.
    out: Option<Box<dyn Write + Send>>,
    time: bool,
    ids: bool,
    zone: Option<Zone>,
    /// Whether the last line of -v is about data. One line stands for all the
    /// data until something else happens.
    data: bool,
    /// Whether the last line has no end yet, which happens to headers that are
    /// not text. What follows goes on in it, as in the reference.
    open: bool,
}
static TRACE: Mutex<Trace> = Mutex::new(Trace {
    data: false,
    open: false,
    style: Style::Off,
    out: None,
    time: false,
    ids: false,
    zone: None,
});
fn trace() -> MutexGuard<'static, Trace> {
    TRACE.lock().unwrap_or_else(PoisonError::into_inner)
}

thread_local! {
    /// The transfer and the connection that this thread works on.
    static AT: Cell<(u64, Option<u64>)> = const { Cell::new((0, None)) };
    static SHOWN: Cell<bool> = const { Cell::new(false) };
    /// How many connections with TLS are about to close, one below the other.
    static HUSH: Cell<u32> = const { Cell::new(0) };
    static MUTE: Cell<bool> = const { Cell::new(false) };
}
/// What this thread works on, for another one to join.
pub(crate) fn here() -> (u64, Option<u64>) {
    AT.get()
}
pub(crate) fn join(at: (u64, Option<u64>)) {
    AT.set(at);
}
/// Say which transfer comes next in this thread.
pub(crate) fn transfer(id: u64) {
    AT.set((id, None));
}
pub(crate) fn connection(id: u64) {
    AT.set((AT.get().0, Some(id)));
}

pub(crate) fn verbose(on: bool) {
    let mut trace = trace();
    if matches!(trace.style, Style::Bytes | Style::Text) && on {
        drop(trace);
        console::warn("-v, --verbose overrides an earlier trace option");
        self::trace().style = Style::Lines;
        return;
    }
    trace.style = if on { Style::Lines } else { Style::Off };
    (trace.time, trace.ids) = (false, false);
}
/// Take the file of --trace or of --trace-ascii, where "-" is standard output
/// and "%" is standard error.
pub(crate) fn file(text: bool, name: &[u8]) {
    let earlier = trace().style != Style::Off;
    if earlier {
        let own = if text { "--trace-ascii" } else { "--trace" };
        console::warn(&format!("{own} overrides an earlier trace/verbose option"));
    }
    let out: Option<Box<dyn Write + Send>> = match name {
        b"-" => Some(Box::new(crate::output::Page::now())),
        b"%" => None,
        _ => match File::create(std::ffi::OsStr::from_bytes(name)) {
            Ok(file) => Some(Box::new(file)),
            Err(_) => {
                console::warn("Failed to create/open output");
                None
            }
        },
    };
    let mut trace = trace();
    trace.out = out;
    trace.style = if text { Style::Text } else { Style::Bytes };
}
/// The parts that --trace-config names. Only "time" and "ids" change what this
/// curl prints.
pub(crate) fn config(names: &[u8]) {
    for name in names.split(|b| matches!(b, b',' | b' ')) {
        let on = !name.starts_with(b"-");
        let name = name.strip_prefix(b"-").unwrap_or(name);
        let name = name.strip_prefix(b"+").unwrap_or(name);
        if name.eq_ignore_ascii_case(b"time") || name.eq_ignore_ascii_case(b"all") {
            time(on);
        }
        if name.eq_ignore_ascii_case(b"ids") || name.eq_ignore_ascii_case(b"all") {
            ids(on);
        }
    }
}
pub(crate) fn time(on: bool) {
    trace().time = on;
}
pub(crate) fn ids(on: bool) {
    trace().ids = on;
}
/// What -vv and -vvv add to -v.
pub(crate) fn more(count: usize) {
    let mut trace = trace();
    trace.time = true;
    trace.ids = true;
    if count > 2 {
        trace.style = Style::Text;
    }
}
/// Whether the bytes of this transfer go to the terminal, next to the trace.
pub(crate) fn shown(on: bool) {
    SHOWN.set(on);
}
/// Tell nothing about what this thread does from here on.
pub(crate) fn mute() {
    MUTE.set(true);
}
/// Whether anyone reads what the functions below tell.
pub(crate) fn on() -> bool {
    !MUTE.get() && trace().style != Style::Off
}
/// Whether the records show the bytes themselves, and not only that there are some.
pub(crate) fn dumps() -> bool {
    !MUTE.get() && matches!(trace().style, Style::Bytes | Style::Text)
}

/// Leave the records of TLS out while a connection closes.
pub(crate) fn hush(on: bool) {
    let count = HUSH.get();
    HUSH.set(if on { count + 1 } else { count - 1 });
}
/// Whether no one reads about the records of TLS.
pub(crate) fn hushed() -> bool {
    HUSH.get() > 0 || !on()
}

impl Trace {
    /// What --trace-time and --trace-ids put before a record.
    fn mark(&mut self) -> String {
        let mut mark = String::new();
        if self.time {
            let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
            let since = since.unwrap_or_default();
            let zone = self.zone.get_or_insert_with(|| {
                let own = std::env::var("TZ").ok();
                Zone::load(own.as_deref()).unwrap_or_else(|_| Zone::utc())
            });
            let at = Timestamp::new(since.as_secs() as i64, 0);
            let text = at.and_then(|at| zone.format(at, "%H:%M:%S"));
            let text = text.unwrap_or_default();
            mark += &format!("{text}.{:06} ", since.subsec_micros());
        }
        if self.ids {
            let (transfer, connection) = AT.get();
            let connection = connection.map_or("x".into(), |id| id.to_string());
            mark += &format!("[{transfer}-{connection}] ");
        }
        mark
    }
    fn write(&mut self, text: &[u8]) {
        if MUTE.get() {
            return;
        }
        self.data = false;
        let _ = match &mut self.out {
            Some(out) => out.write_all(text).and_then(|()| out.flush()),
            None => {
                console::say(text);
                Ok(())
            }
        };
    }
    /// Lines with this mark at the start of each.
    fn lines(&mut self, sign: &str, text: &[u8]) {
        let mark = self.mark();
        let mut out = Vec::new();
        for line in text.split_inclusive(|b| *b == b'\n') {
            if !std::mem::replace(&mut self.open, !line.ends_with(b"\n")) {
                out.extend(mark.bytes());
                out.extend(sign.bytes());
            }
            out.extend(line);
        }
        self.write(&out);
    }
    /// The record of --trace for some bytes.
    fn dump(&mut self, what: &str, data: &[u8]) {
        let mark = self.mark();
        let count = data.len();
        let head = format!("{mark}{what}, {count} bytes (0x{count:x})\n");
        let mut out = head.into_bytes();
        let shown = |b: u8| if matches!(b, 32..127) { b } else { b'.' };
        if self.style == Style::Bytes {
            for (at, row) in data.chunks(16).enumerate() {
                out.extend(format!("{:04x}: ", at * 16).bytes());
                for column in 0..16 {
                    match row.get(column) {
                        Some(byte) => out.extend(format!("{byte:02x} ").bytes()),
                        None => out.extend(b"   "),
                    }
                }
                out.extend(row.iter().map(|b| shown(*b)));
                out.push(b'\n');
            }
        } else {
            let mut at = 0;
            while at < data.len() {
                out.extend(format!("{at:04x}: ").bytes());
                let row = &data[at..data.len().min(at + 64)];
                // A line of the data ends the row, and its end is not shown.
                let end = row.windows(2).position(|pair| pair == b"\r\n");
                out.extend(row[..end.unwrap_or(row.len())].iter().map(|b| shown(*b)));
                out.push(b'\n');
                at += end.map_or(row.len(), |end| end + 2);
            }
        }
        self.write(&out);
    }
    fn data(&mut self, sign: &str, what: &str, data: &[u8]) {
        match self.style {
            Style::Off => {}
            Style::Lines => {
                if SHOWN.get() || self.data || MUTE.get() {
                    return;
                }
                let text = format!("{sign} [{} bytes data]\n", data.len());
                let mark = self.mark();
                self.write((mark + &text).as_bytes());
                self.open = false;
                self.data = true;
            }
            _ => self.dump(what, data),
        }
    }
}

/// Something that this side does or finds.
pub(crate) fn info(text: &str) {
    note(text.as_bytes());
}
/// The same with bytes that need not be text.
pub(crate) fn note(text: &[u8]) {
    let mut trace = trace();
    let sign = match trace.style {
        Style::Off => return,
        Style::Lines => "* ",
        _ => "== Info: ",
    };
    let text = &console::tame(text)[..];
    let line = match std::mem::take(&mut trace.open) {
        true => [text, b"\n"].concat(),
        false => [trace.mark().as_bytes(), sign.as_bytes(), text, b"\n"].concat(),
    };
    trace.write(&line);
}
/// A part of a record of TLS.
pub(crate) fn sealed(out: bool, data: &[u8]) {
    let (sign, what) = match out {
        true => ("}", "=> Send SSL data"),
        false => ("{", "<= Recv SSL data"),
    };
    trace().data(sign, what, data);
}
/// The header of a request, as it goes out.
pub(crate) fn asked(header: &[u8]) {
    let mut trace = trace();
    match trace.style {
        Style::Off => {}
        Style::Lines => trace.lines("> ", header),
        _ => trace.dump("=> Send header", header),
    }
}
/// A line of the header of a reply.
pub(crate) fn answered(line: &[u8]) {
    let mut trace = trace();
    match trace.style {
        Style::Off => {}
        Style::Lines => trace.lines("< ", line),
        _ => trace.dump("<= Recv header", line),
    }
}
/// A part of the body of a request.
pub(crate) fn sent(data: &[u8]) {
    trace().data("}", "=> Send data", data);
}
/// A part of the body of a reply, with its framing.
pub(crate) fn got(data: &[u8]) {
    trace().data("{", "<= Recv data", data);
}

#[test]
fn rows_of_the_dumps() {
    use std::sync::Arc;
    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Vec<u8>>>);
    impl Write for Shared {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let text = |style| {
        let out = Shared::default();
        let mut trace = Trace {
            data: false,
            open: false,
            style,
            out: Some(Box::new(out.clone())),
            time: false,
            ids: false,
            zone: None,
        };
        trace.dump("<= Recv data", b"GET / HTTP/1.1\r\nA: \x01\r\n\r\n");
        let text = out.0.lock().unwrap().clone();
        String::from_utf8(text).unwrap()
    };
    assert_eq!(
        text(Style::Bytes),
        "<= Recv data, 24 bytes (0x18)\n\
         0000: 47 45 54 20 2f 20 48 54 54 50 2f 31 2e 31 0d 0a GET / HTTP/1.1..\n\
         0010: 41 3a 20 01 0d 0a 0d 0a                         A: .....\n"
    );
    assert_eq!(
        text(Style::Text),
        "<= Recv data, 24 bytes (0x18)\n0000: GET / HTTP/1.1\n0010: A: .\n0016: \n"
    );
}
