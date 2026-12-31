//! What journald does when it is asked over its socket, which speaks Varlink (varlink.org): one
//! JSON object with a zero byte behind it, and the same back.
use super::{fail, Did, Options};
use bu_json::Json;
use bu_sdjournal::Namespace;
use std::{
    io::{self, Read, Write},
    os::unix::{fs::MetadataExt, net::UnixStream},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Request {
    Sync,
    Flush,
    Relinquish,
    /// Unless the files are on the disk of the system itself.
    SmartRelinquish,
    Rotate,
}

/// An answer is a few bytes long.
const LONGEST: u64 = 64 << 10;

pub fn ask(o: &Options) -> Did<()> {
    if o.requests.is_empty() {
        return Ok(());
    }
    if !o.here() {
        return fail("--sync, --flush, --relinquish-var, and --rotate are for the journal of the running system.");
    }
    let namespace = match &o.namespace {
        Namespace::Own => String::new(),
        Namespace::One(name) if !name.contains('/') => format!(".{name}"),
        _ => return fail("Please name one namespace for this."),
    };
    let path = format!("/run/systemd/journal{namespace}/io.systemd.journal");
    for request in &o.requests {
        let (method, what) = match request {
            Request::Sync => ("Synchronize", "synchronize the journal"),
            Request::Flush => ("FlushToVar", "flush the journal"),
            Request::Rotate => ("Rotate", "rotate the journal"),
            Request::Relinquish | Request::SmartRelinquish => {
                ("RelinquishVar", "relinquish /var/log/journal")
            }
        };
        if *request == Request::SmartRelinquish && one_disk() {
            continue;
        }
        let mut stream = match UnixStream::connect(&path) {
            Ok(stream) => stream,
            Err(e) => return super::failed("Failed to connect to Varlink socket", &e),
        };
        match call(&mut stream, method) {
            Err(e) => return super::failed(&format!("Failed to {what}"), &e),
            Ok(Some(error)) => {
                return fail(format!("Failed to {what}: {}", crate::safe(&error)));
            }
            Ok(None) => {}
        }
    }
    Ok(())
}

/// Whether the files of the journal are on the disk of the system.
fn one_disk() -> bool {
    let disk = |path| std::fs::metadata(path).map(|data| data.dev()).ok();
    disk("/var/log/journal").is_none_or(|logs| disk("/") == Some(logs))
}

/// The name of the error that is answered, if it is one.
fn call(stream: &mut UnixStream, method: &str) -> io::Result<Option<String>> {
    let text = format!("{{\"method\":\"io.systemd.Journal.{method}\"}}\0");
    stream.write_all(text.as_bytes())?;
    let mut answer = Vec::new();
    let mut bytes = io::BufReader::new(stream.take(LONGEST));
    io::BufRead::read_until(&mut bytes, 0, &mut answer)?;
    let wrong = || io::Error::new(io::ErrorKind::InvalidData, "Bad message");
    if answer.pop() != Some(0) {
        return Err(wrong());
    }
    let answer = String::from_utf8(answer).map_err(|_| wrong())?;
    match Json::parse(&answer) {
        Ok(Json::Object(fields)) => Ok(match fields.get("error") {
            Some(Json::String(error)) => Some(error.clone()),
            _ => None,
        }),
        _ => Err(wrong()),
    }
}

#[test]
fn an_answer_is_read_to_its_end() {
    for (bytes, good) in [
        (&b"{\"parameters\":{}}\0"[..], Some(None)),
        (b"{\"error\":\"io.x.No\"}\0", Some(Some("io.x.No"))),
        (b"{}", None),
        (b"[]\0", None),
        (b"\xff\0", None),
        (b"", None),
    ] {
        let (mut one, mut other) = UnixStream::pair().unwrap();
        let bytes = bytes.to_vec();
        let end = std::thread::spawn(move || {
            let mut asked = [0; 40];
            other.read_exact(&mut asked[..38]).unwrap();
            other.write_all(&bytes).unwrap();
        });
        let answer = call(&mut one, "Rotate").ok();
        end.join().unwrap();
        assert_eq!(answer, good.map(|error| error.map(str::to_owned)));
    }
}
