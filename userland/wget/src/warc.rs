//! --warc-file: an archive of what went over the connections, in the format of
//! ISO 28500 (WARC 1.0), and the index of it that --warc-cdx asks for.
use super::*;
use bu_hash::Digest;
use bu_uuid::Uuid;
use std::{cell::RefCell, net::IpAddr, os::unix::fs::OpenOptionsExt, path::PathBuf};

/// What the options say about the archive.
#[derive(Default)]
pub(super) struct Settings {
    /// The names of the files start with this.
    pub file: Option<OsString>,
    pub headers: Vec<Vec<u8>>,
    /// The size from which on another file begins, or 0 for one file.
    pub limit: u64,
    pub index: bool,
    /// --warc-dedup: the index of an earlier archive.
    pub known: Option<OsString>,
    /// --no-warc-compression, --no-warc-digests, and --no-warc-keep-log.
    pub plain: bool,
    pub undigested: bool,
    pub no_log: bool,
    pub temporary: Option<OsString>,
    /// The command line, as the archive tells it.
    pub arguments: Vec<u8>,
}
impl Settings {
    pub fn digest(&self) -> Option<Box<dyn Digest>> {
        bu_hash::new("sha1", None).filter(|_| !self.undigested)
    }
}

/// The text of a digest: its bits in base 32 (RFC 4648 section 6).
fn base32(bytes: &[u8]) -> String {
    let digit = |n: u8| char::from(b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"[usize::from(n & 31)]);
    let groups = bytes.chunks(5).map(|group| {
        let bits = (0..5).fold(0u64, |n, at| {
            n << 8 | u64::from(group.get(at).copied().unwrap_or(0))
        });
        let digits = (group.len() * 8).div_ceil(5);
        (0..digits).map(move |at| digit((bits >> (35 - 5 * at)) as u8))
    });
    groups.flatten().collect()
}
fn text(digest: Option<Box<dyn Digest>>) -> Option<String> {
    digest.map(|digest| base32(&digest.finish()))
}
fn name() -> Result<String> {
    let mut random = [0; 16];
    bu_sys::random_bytes(&mut random)?;
    Ok(format!("<urn:uuid:{}>", Uuid::v4(random)))
}
fn time(format: &str) -> String {
    let now = Timestamp::new(now(), 0);
    now.and_then(|time| Zone::utc().format(time, format))
        .unwrap_or_default()
}
/// A file without a name, for what is not in the archive yet.
fn scratch(opt: &Options) -> Result<File> {
    let given = opt.warc.temporary.as_ref().map(PathBuf::from);
    let places = [given, Some(std::env::temp_dir()), Some(PathBuf::from("."))];
    let mut last = io::ErrorKind::NotFound.into();
    for place in places.into_iter().flatten() {
        let mut random = [0; 16];
        bu_sys::random_bytes(&mut random)?;
        let path = place.join(format!(".wget-{}", Uuid::v4(random)));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path);
        match file {
            Ok(file) => {
                std::fs::remove_file(&path)?;
                return Ok(file);
            }
            Err(error) => last = error,
        }
    }
    Err(last)
}

/// The data of a record that is on its way.
pub(super) struct Spool {
    file: File,
    size: u64,
    digest: Option<Box<dyn Digest>>,
    failed: Option<io::Error>,
}
impl Spool {
    pub fn new(opt: &Options) -> Result<Self> {
        Ok(Self {
            file: scratch(opt)?,
            size: 0,
            digest: opt.warc.digest(),
            failed: None,
        })
    }
    pub fn add(&mut self, data: &[u8]) {
        if let Some(digest) = &mut self.digest {
            digest.update(data);
        }
        self.size += data.len() as u64;
        if self.failed.is_none() {
            self.failed = self.file.write_all(data).err();
        }
    }
    /// The data from its start.
    fn read(&mut self) -> Result<&mut File> {
        if let Some(error) = self.failed.take() {
            return Err(error);
        }
        self.file.rewind()?;
        Ok(&mut self.file)
    }
}
/// Writes to a file, and to the archive as well.
pub(super) struct Tee<'t, W>(pub W, pub &'t mut Option<Spool>);
impl<W: Write> Write for Tee<'_, W> {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        let n = self.0.write(data)?;
        if let Some(spool) = &mut self.1 {
            spool.add(&data[..n]);
        }
        Ok(n)
    }
    fn flush(&mut self) -> Result<()> {
        self.0.flush()
    }
}
/// A reply on its way into the archive, as it comes from the connection.
pub(super) struct Tape {
    pub url: String,
    /// The record of the request.
    pub request: String,
    /// The server, unless a proxy is in between.
    pub peer: Option<IpAddr>,
    pub head: Vec<u8>,
    pub status: u16,
    pub media: Option<String>,
    pub place: Option<Vec<u8>>,
    pub data: Spool,
    /// The digest of the header and the body.
    pub all: Option<Box<dyn Digest>>,
}
impl Tape {
    pub fn add(&mut self, data: &[u8]) {
        if let Some(digest) = &mut self.all {
            digest.update(data);
        }
        self.data.add(data);
    }
}

/// The records of an earlier archive, by their URLs and digests.
type Known = HashMap<(Vec<u8>, Vec<u8>), String>;
/// The archive.
pub(super) struct Archive(RefCell<State>);
struct State {
    file: Option<File>,
    path: OsString,
    size: u64,
    /// The record that describes the file, and those of all files.
    id: String,
    ids: Vec<String>,
    index: Option<File>,
    known: Known,
    failed: Option<io::Error>,
}

/// Read the index of an earlier archive.
fn load(opt: &Options, name: &OsStr) -> Option<Known> {
    let Ok(text) = std::fs::read(name) else {
        let name = bu_quote::locale(name);
        opt.note(format_args!(
            "Could not read CDX file {name} for deduplication.\n"
        ));
        return None;
    };
    let mut known = Known::new();
    let mut lines = text.split(|b| *b == b'\n');
    let first = lines.next().unwrap_or_default();
    let columns: Vec<&[u8]> = first.trim_ascii().split(|b| *b == b' ').collect();
    let column = |letter: &[u8]| {
        let columns = columns.strip_prefix(&[&b"CDX"[..]])?;
        columns.iter().position(|own| *own == letter)
    };
    let mut missing = false;
    let mut column = |letter: &str, what: &str| {
        let found = column(letter.as_bytes());
        if found.is_none() {
            missing = true;
            opt.note(format_args!(
                "CDX file does not list {what}. (Missing column '{letter}'.)\n"
            ));
        }
        found.unwrap_or(0)
    };
    let url = column("a", "original urls");
    let digest = column("k", "checksums");
    let id = column("u", "record ids");
    if missing {
        return Some(known);
    }
    for line in lines {
        let parts: Vec<&[u8]> = line.trim_ascii().split(|b| *b == b' ').collect();
        let part = |at: usize| parts.get(at).copied().unwrap_or_default();
        if part(digest).len() == 32 && !part(url).is_empty() && !part(id).is_empty() {
            let id = String::from_utf8_lossy(part(id)).into_owned();
            known.insert((part(url).to_vec(), part(digest).to_vec()), id);
        }
    }
    let count = known.len();
    let end = if count == 1 { "" } else { "s" };
    opt.say(format_args!("Loaded {count} record{end} from CDX.\n\n"));
    Some(known)
}
/// Start the archive, if there is to be one. What is wrong is in the log.
pub(super) fn begin(opt: &mut Options) -> std::result::Result<(), ()> {
    let Some(start) = opt.warc.file.clone() else {
        return Ok(());
    };
    let mut known = Known::new();
    if let Some(name) = &opt.warc.known {
        if opt.warc.undigested {
            opt.note(format_args!(
                "Digests are disabled; WARC deduplication will not find duplicate records.\n"
            ));
        }
        known = load(opt, name).ok_or(())?;
    }
    if !opt.warc.no_log {
        opt.log.copy = Some(scratch(opt).map_err(|error| {
            let reason = bu_inet::reason(&error);
            opt.note(format_args!(
                "Could not open temporary WARC file: {reason}.\n"
            ));
        })?);
    }
    let mut state = State {
        file: None,
        path: OsString::new(),
        size: 0,
        id: String::new(),
        ids: Vec::new(),
        index: None,
        known,
        failed: None,
    };
    state.volume(opt, false).map_err(|_| {
        opt.note(format_args!("Could not open WARC file.\n"));
    })?;
    if opt.warc.index {
        let mut name = start;
        name.push(".cdx");
        let head = |mut file: File| {
            file.write_all(b" CDX a b a m s k r M V g u\n")?;
            Ok(file)
        };
        let file: Result<File> = File::create(name).and_then(head);
        state.index = Some(file.map_err(|_| {
            opt.note(format_args!("Could not open CDX file for output.\n"));
        })?);
    }
    opt.archive = Some(Archive(RefCell::new(state)));
    Ok(())
}

/// Takes the header off a gzip member, and counts the bytes of the rest.
struct Headless<'f>(&'f mut File, usize, u64);
impl Write for Headless<'_> {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        let own = data.len().min(self.1);
        self.1 -= own;
        self.0.write_all(&data[own..])?;
        self.2 += (data.len() - own) as u64;
        Ok(data.len())
    }
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}

impl State {
    /// Start another file.
    fn volume(&mut self, opt: &Options, last: bool) -> Result<()> {
        let mut path = opt.warc.file.clone().unwrap_or_default();
        if last {
            path.push("-meta");
        } else if opt.warc.limit > 0 {
            path.push(format!("-{:05}", self.ids.len()));
        }
        path.push(if opt.warc.plain { ".warc" } else { ".warc.gz" });
        let shown = bu_quote::locale(&path);
        opt.say(format_args!("Opening WARC file {shown}.\n\n"));
        self.file = Some(File::create(&path).inspect_err(|_| {
            opt.note(format_args!("Error opening WARC file {shown}.\n"));
        })?);
        self.size = 0;
        self.id = name()?;
        self.ids.push(self.id.clone());
        let robots = if opt.no_robots { "off" } else { "classic" };
        let mut block = format!(
            "software: Wget/{} ({})\r\n\
             format: WARC File Format 1.0\r\n\
             conformsTo: http://bibnum.bnf.fr/WARC/WARC_ISO_28500_version1_latestdraft.pdf\r\n\
             robots: {robots}\r\n\
             wget-arguments: ",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
        )
        .into_bytes();
        block.extend([&opt.warc.arguments[..], b"\r\n"].concat());
        for header in &opt.warc.headers {
            block.extend([&header[..], b"\r\n"].concat());
        }
        block.extend(b"\r\n");
        let file = Path::new(&path).file_name().unwrap_or_default();
        let mut head = format!(
            "WARC-Type: warcinfo\r\n\
             Content-Type: application/warc-fields\r\n\
             WARC-Date: {}\r\n\
             WARC-Record-ID: {}\r\n\
             WARC-Filename: ",
            time(DATE),
            self.id
        )
        .into_bytes();
        head.extend([file.as_bytes(), b"\r\n"].concat());
        head.extend(block_digest(digest(opt, &[&block])).bytes());
        self.path = path;
        self.put(opt, &head, &mut &block[..], block.len() as u64)
    }
    /// Start another file if this one is long enough.
    fn room(&mut self, opt: &Options) -> Result<()> {
        if opt.warc.limit > 0 && self.size > opt.warc.limit {
            self.volume(opt, false)?;
        }
        Ok(())
    }
    /// Write a record.
    fn put(&mut self, opt: &Options, head: &[u8], block: &mut dyn Read, size: u64) -> Result<()> {
        let Some(file) = &mut self.file else {
            return Ok(());
        };
        let end = format!("Content-Length: {size}\r\n\r\n");
        let head = [b"WARC/1.0\r\n", head, end.as_bytes()].concat();
        let whole = head.len() as u64 + size + 4;
        let mut record = (&head[..]).chain(block).chain(&b"\r\n\r\n"[..]);
        if opt.warc.plain {
            io::copy(&mut record, file)?;
            self.size += whole;
            return Ok(());
        }
        // A member for each record, with its size and that of the text in a
        // field of its own (RFC 1952 section 2.3.1.1).
        file.write_all(b"\x1f\x8b\x08\x04\0\0\0\0\x02\x03\x0c\0sl\x08\0")?;
        file.write_all(&[0; 8])?;
        let mut out = io::BufWriter::new(Headless(file, 10, 24));
        let gzip = bu_flate::Format::Gzip;
        bu_flate::encode(&mut record, &mut out, gzip, 9, None, 0)?;
        out.flush()?;
        let member = out.get_ref().2;
        drop(out);
        file.seek(SeekFrom::Start(self.size + 16))?;
        file.write_all(&(member as u32).to_le_bytes())?;
        file.write_all(&(whole as u32).to_le_bytes())?;
        self.size += member;
        file.seek(SeekFrom::Start(self.size))?;
        Ok(())
    }
    /// Write a record about something that came with no HTTP.
    fn thing(
        &mut self,
        opt: &Options,
        (kind, uri, media): (&str, &str, &str),
        beside: Option<&str>,
        peer: Option<IpAddr>,
        block: &mut dyn Read,
        (size, digest): (u64, Option<String>),
    ) -> Result<String> {
        let id = name()?;
        let beside = beside.map(|id| format!("WARC-Concurrent-To: {id}\r\n"));
        let head = format!(
            "WARC-Type: {kind}\r\n\
             WARC-Record-ID: {id}\r\n\
             WARC-Warcinfo-ID: {}\r\n{}\
             WARC-Target-URI: <{uri}>\r\n\
             WARC-Date: {}\r\n{}{}\
             Content-Type: {media}\r\n",
            self.id,
            beside.unwrap_or_default(),
            time(DATE),
            address(peer),
            block_digest(digest)
        );
        self.put(opt, head.as_bytes(), block, size)?;
        Ok(id)
    }
    fn request(
        &mut self,
        opt: &Options,
        url: &str,
        peer: Option<IpAddr>,
        text: &[u8],
        body: Option<&[u8]>,
    ) -> Result<String> {
        self.room(opt)?;
        let id = name()?;
        let head = format!(
            "WARC-Type: request\r\n\
             WARC-Target-URI: <{url}>\r\n\
             Content-Type: application/http;msgtype=request\r\n\
             WARC-Date: {}\r\n\
             WARC-Record-ID: {id}\r\n{}\
             WARC-Warcinfo-ID: {}\r\n{}{}",
            time(DATE),
            address(peer),
            self.id,
            block_digest(digest(opt, &[text])),
            payload_digest(body.and_then(|body| digest(opt, &[body])).as_deref())
        );
        self.put(opt, head.as_bytes(), &mut &text[..], text.len() as u64)?;
        Ok(id)
    }
    fn response(&mut self, opt: &Options, mut tape: Tape) -> Result<()> {
        let payload = text(tape.data.digest.take());
        let found = payload.as_ref().and_then(|payload| {
            let key = (tape.url.clone().into_bytes(), payload.clone().into_bytes());
            self.known.get(&key).cloned()
        });
        if found.is_some() {
            opt.say(format_args!(
                "Found exact match in CDX file. Saving revisit record to WARC.\n"
            ));
        }
        self.room(opt)?;
        let id = name()?;
        let start = |kind: &str, own: &State| {
            format!(
                "WARC-Type: {kind}\r\n\
                 WARC-Record-ID: {id}\r\n\
                 WARC-Warcinfo-ID: {}\r\n\
                 WARC-Concurrent-To: {}\r\n",
                own.id, tape.request
            )
        };
        let about = format!(
            "WARC-Target-URI: <{}>\r\n\
             WARC-Date: {}\r\n{}",
            tape.url,
            time(DATE),
            address(tape.peer)
        );
        let media = "Content-Type: application/http;msgtype=response\r\n";
        let whole = payload_digest(payload.as_deref());
        if let Some(first) = found {
            let head = format!(
                "{}WARC-Refers-To: {first}\r\n\
                 WARC-Profile: \
                 http://netpreserve.org/warc/1.0/revisit/identical-payload-digest\r\n\
                 WARC-Truncated: length\r\n{about}{media}{}{whole}",
                start("revisit", self),
                block_digest(digest(opt, &[&tape.head]))
            );
            let size = tape.head.len() as u64;
            return self.put(opt, head.as_bytes(), &mut &tape.head[..], size);
        }
        let head = format!(
            "{}{about}{}{whole}{media}",
            start("response", self),
            block_digest(text(tape.all.take()))
        );
        let at = self.size;
        let size = tape.head.len() as u64 + tape.data.size;
        let mut block = (&tape.head[..]).chain(tape.data.read()?);
        self.put(opt, head.as_bytes(), &mut block, size)?;
        let Some(index) = &mut self.index else {
            return Ok(());
        };
        let place = tape.place.map(|place| escape(&place));
        let line = format!(
            "{url} {} {url} {} {} {} {} - {at} ",
            time("%Y%m%d%H%M%S"),
            tape.media.as_deref().unwrap_or("-"),
            tape.status,
            payload.as_deref().unwrap_or("-"),
            place.as_deref().unwrap_or("-"),
            url = tape.url,
        );
        let end = format!(" {id}\n");
        index.write_all(&[line.as_bytes(), self.path.as_bytes(), end.as_bytes()].concat())
    }
    /// The records about the run itself.
    fn close(&mut self, opt: &Options) -> Result<()> {
        const PLACE: &str = "metadata://gnu.org/software/wget/warc/";
        if opt.warc.limit > 0 {
            self.volume(opt, true)?;
        }
        let put = |own: &mut Self, kind, name, beside, block: &[u8]| {
            let facts = (block.len() as u64, digest(opt, &[block]));
            let kind = (kind, &*format!("{PLACE}{name}"), "text/plain");
            own.thing(opt, kind, beside, None, &mut &block[..], facts)
        };
        self.room(opt)?;
        let ids = self.ids.join("\n") + "\n";
        let first = put(self, "metadata", "MANIFEST.txt", None, ids.as_bytes())?;
        let beside = Some(&first[..]);
        self.room(opt)?;
        let arguments = [&opt.warc.arguments[..], b"\n"].concat();
        put(self, "resource", "wget_arguments.txt", beside, &arguments)?;
        let Some(mut log) = opt.log.copy.as_ref() else {
            return Ok(());
        };
        self.room(opt)?;
        let mut lines = Vec::new();
        log.rewind()?;
        log.read_to_end(&mut lines)?;
        put(self, "resource", "wget.log", beside, &lines)?;
        Ok(())
    }
}
const DATE: &str = "%Y-%m-%dT%H:%M:%SZ";
/// The digest of some data, unless there are to be none.
fn digest(opt: &Options, parts: &[&[u8]]) -> Option<String> {
    let mut digest = opt.warc.digest()?;
    for part in parts {
        digest.update(part);
    }
    text(Some(digest))
}
fn block_digest(digest: Option<String>) -> String {
    let line = digest.map(|text| format!("WARC-Block-Digest: sha1:{text}\r\n"));
    line.unwrap_or_default()
}
fn payload_digest(digest: Option<&str>) -> String {
    let line = digest.map(|text| format!("WARC-Payload-Digest: sha1:{text}\r\n"));
    line.unwrap_or_default()
}
fn address(peer: Option<IpAddr>) -> String {
    let line = peer.map(|peer| format!("WARC-IP-Address: {peer}\r\n"));
    line.unwrap_or_default()
}
/// The place of a redirect, as the index has it.
fn escape(place: &[u8]) -> String {
    let mut out = String::new();
    for &b in place {
        if b.is_ascii_alphanumeric() || b"/?=&;,+'()*!$-_.~".contains(&b) {
            out.push(b.into());
        } else {
            out += &format!("%{b:02X}");
        }
    }
    out
}

impl Archive {
    /// Keep the first error for the end. The files themselves are fine.
    fn keep<T>(&self, result: Result<T>) -> Option<T> {
        match result {
            Ok(done) => Some(done),
            Err(error) => {
                self.0.borrow_mut().failed.get_or_insert(error);
                None
            }
        }
    }
    /// Record a request, and return the name of the record.
    pub fn request(
        &self,
        opt: &Options,
        url: &str,
        peer: Option<IpAddr>,
        text: &[u8],
        body: Option<&[u8]>,
    ) -> Option<String> {
        let result = self.0.borrow_mut().request(opt, url, peer, text, body);
        self.keep(result)
    }
    pub fn response(&self, opt: &Options, tape: Tape) {
        let result = self.0.borrow_mut().response(opt, tape);
        self.keep(result);
    }
    /// Record a file that came over FTP.
    pub fn resource(&self, opt: &Options, uri: &str, peer: Option<IpAddr>, mut data: Spool) {
        let facts = (data.size, text(data.digest.take()));
        let kind = ("resource", uri, "application/octet-stream");
        let result = data.read().and_then(|file| {
            let mut state = self.0.borrow_mut();
            state.room(opt)?;
            state.thing(opt, kind, None, peer, file, facts)
        });
        self.keep(result);
    }
    pub fn spool(&self, opt: &Options) -> Option<Spool> {
        self.keep(Spool::new(opt))
    }
    /// End the archive. False when it lacks something.
    pub fn finish(&self, opt: &Options) -> bool {
        let result = self.0.borrow_mut().close(opt);
        self.keep(result);
        let state = self.0.borrow();
        if let Some(error) = &state.failed {
            let name = bu_quote::locale(&state.path);
            let reason = bu_inet::reason(error);
            opt.note(format_args!("Cannot write to {name} ({reason}).\n"));
        }
        state.failed.is_none()
    }
}
