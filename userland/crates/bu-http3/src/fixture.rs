//! The server's side of a connection, for tests. It trusts its clients.
use crate::{frame, qpack, Buffer, CONTROL, DATA, HEADERS, SETTINGS};
use bu_http::fields::Field;
use bu_quic::server::{First, Host};
use bu_quic::{put, Endpoint, Input, Read, Way, Wire};
use bu_tls::fixture::{quic::Server as Tls, Site};
use std::collections::BTreeMap;
use std::io;
use std::time::{Duration, Instant};

pub struct Request {
    pub stream: u64,
    pub fields: Vec<Field>,
    pub body: Vec<u8>,
}
impl Request {
    /// The value of a field, such as ":path".
    pub fn field(&self, name: &str) -> Option<&[u8]> {
        let mut fields = self.fields.iter();
        let own = fields.find(|(own, _)| own == name.as_bytes());
        own.map(|(_, value)| &value[..])
    }
}

pub struct Server<W: Wire> {
    pub end: Endpoint<W, Tls>,
    open: BTreeMap<u64, Buffer>,
    /// The stream for this side's settings.
    pub control: u64,
}
impl<W: Wire> Server<W> {
    /// Wait for a client, and go on until its handshake is over.
    pub fn accept(mut wire: W, site: &Site, host: &Host) -> io::Result<Self> {
        const LONG: Duration = Duration::from_secs(3600);
        // The wire knows where the client is.
        let way = Way {
            peer: ([127, 0, 0, 1], 1).into(),
            local: None,
        };
        let mut buffer = vec![0; 65535];
        loop {
            let Some(count) = wire.receive(&mut buffer, LONG)? else {
                continue;
            };
            match host.meet(Instant::now(), &mut buffer[..count], way)? {
                First::Nothing => {}
                First::Reply(reply) => wire.send(&reply)?,
                First::Accept(connection) => {
                    let tls = Tls::new(site, connection.parameters());
                    let mut end = Endpoint::new(wire, tls, *connection, Vec::new());
                    end.begin()?;
                    end.meet()?;
                    return Ok(Self {
                        end,
                        open: BTreeMap::new(),
                        control: 0,
                    });
                }
            }
        }
    }
    /// Open the control stream with these settings.
    pub fn settle(&mut self, settings: &[(u64, u64)]) {
        let mut payload = Vec::new();
        for (id, value) in settings {
            put(&mut payload, *id);
            put(&mut payload, *value);
        }
        let mut out = vec![CONTROL as u8];
        frame(&mut out, SETTINGS, &payload);
        self.control = self.stream(&out);
    }
    /// Open a stream that goes one way, with these bytes.
    pub fn stream(&mut self, start: &[u8]) -> u64 {
        let id = self.end.connection.open_stream(false);
        let id = id.expect("the client allows some streams");
        self.end.connection.write(id, start);
        id
    }
    /// Wait for the next whole request.
    pub fn request(&mut self) -> io::Result<Request> {
        loop {
            while let Some(id) = self.end.connection.accept() {
                self.open.insert(id, Buffer::default());
            }
            let mut whole = None;
            for (&id, buffer) in &mut self.open {
                let read = self.end.connection.read(id, buffer.room());
                if read == Read::End && id % 4 == 0 {
                    whole = Some(id);
                    break;
                }
            }
            if let Some(buffer) = whole.and_then(|id| self.open.remove(&id)) {
                return Ok(parse(whole.unwrap_or_default(), &buffer));
            }
            self.end.pump(Duration::from_secs(1))?;
        }
    }
    /// Wait until the start of a request is there, and return its stream.
    pub fn start(&mut self) -> io::Result<u64> {
        loop {
            if let Some(id) = self.end.connection.accept() {
                if id % 4 == 0 {
                    return Ok(id);
                }
                self.open.insert(id, Buffer::default());
                continue;
            }
            self.end.pump(Duration::from_secs(1))?;
        }
    }
    /// Send a header.
    pub fn header(&mut self, stream: u64, fields: &[(&str, &str)]) {
        let own = |text: &str| text.as_bytes().to_vec();
        let fields = fields.iter().map(|(name, value)| (own(name), own(value)));
        let fields: Vec<Field> = fields.collect();
        let mut out = Vec::new();
        frame(&mut out, HEADERS, &qpack::encode(crate::pairs(&fields)));
        self.end.connection.write(stream, &out);
    }
    /// Send a part of a body, and wait for room for more.
    pub fn body(&mut self, stream: u64, body: &[u8]) -> io::Result<()> {
        let mut out = Vec::new();
        frame(&mut out, DATA, body);
        self.end.connection.write(stream, &out);
        while self.end.connection.room(stream) == 0 {
            self.end.pump(Duration::from_secs(1))?;
        }
        Ok(())
    }
    pub fn finish(&mut self, stream: u64) {
        self.end.connection.finish(stream);
    }
    /// Go on until the client leaves.
    pub fn linger(&mut self) {
        while self.end.pump(Duration::from_secs(1)).is_ok() {
            while let Some(id) = self.end.connection.accept() {
                self.open.insert(id, Buffer::default());
            }
        }
    }
}
pub(crate) fn parse(stream: u64, buffer: &Buffer) -> Request {
    let mut input = Input(buffer.rest());
    let mut request = Request {
        stream,
        fields: Vec::new(),
        body: Vec::new(),
    };
    while let (Some(kind), Some(payload)) = (input.number(), input.vector()) {
        if kind == HEADERS && request.fields.is_empty() {
            let mut own = qpack::Decoder::new(0);
            request.fields = own
                .decode(stream, payload)
                .ok()
                .flatten()
                .unwrap_or_default();
        } else if kind == DATA {
            request.body.extend(payload);
        }
    }
    request
}
