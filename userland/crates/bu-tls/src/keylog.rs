//! The secrets of connections in the lines of RFC 9850, with which someone can
//! read what a program such as tcpdump recorded.
use super::*;
use std::{fs::File, os::unix::fs::OpenOptionsExt, sync::OnceLock};

/// The file that gets the secrets.
#[derive(Debug)]
pub struct KeyLog(File);
impl KeyLog {
    /// The file that the variable SSLKEYLOGFILE names, which stays open. As in
    /// other programs, nothing tells that it cannot be written.
    pub fn environment() -> Option<&'static Self> {
        static LOG: OnceLock<Option<KeyLog>> = OnceLock::new();
        let find = || {
            let path = bu_sys::rights::own_file("SSLKEYLOGFILE").filter(|path| !path.is_empty())?;
            Self::open(path.as_ref()).ok()
        };
        LOG.get_or_init(find).as_ref()
    }
    /// Go on with a file, or make one that only its owner can read.
    fn open(path: &std::path::Path) -> io::Result<Self> {
        let mut how = File::options();
        how.append(true).create(true).mode(0o600);
        how.open(path).map(Self)
    }
}

/// Where the secrets of one connection go, if anywhere. The client's random
/// value tells which connection a line is about.
#[derive(Clone, Copy)]
pub(super) struct Diary(Option<(&'static KeyLog, [u8; 32])>);
impl Diary {
    pub(super) fn new(settings: &Settings, random: &[u8; 32]) -> Self {
        Self(settings.keys.map(|log| (log, *random)))
    }
    pub(super) fn add(&self, label: &str, secret: &[u8]) {
        let Some((log, random)) = &self.0 else {
            return;
        };
        let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let line = format!("{label} {} {}\n", hex(random), hex(secret));
        // The line goes out in one piece, as others can write there too.
        let _ = (&log.0).write_all(line.as_bytes());
    }
    pub(super) fn handshake(&self, keys: &Schedule) {
        self.add("CLIENT_HANDSHAKE_TRAFFIC_SECRET", keys.client.secret());
        self.add("SERVER_HANDSHAKE_TRAFFIC_SECRET", keys.server.secret());
    }
    /// The secrets after the server's Finished, the last message of `past`.
    pub(super) fn application(
        &self,
        keys: &Schedule,
        own: &Traffic,
        theirs: &Traffic,
        past: &[u8],
    ) {
        if self.0.is_some() {
            let bits = own.suite.bits;
            let exporter = derive(bits, &keys.master, b"exp master", past);
            self.add("EXPORTER_SECRET", &exporter);
        }
        self.add("CLIENT_TRAFFIC_SECRET_0", own.secret());
        self.add("SERVER_TRAFFIC_SECRET_0", theirs.secret());
    }
}
