//! Requests that something else answers: a CGI program (RFC 3875), or the
//! server that a proxy line names. A program is always run directly, never
//! through a shell, and what the client sent reaches it only as its
//! environment and its input.
use crate::{config::Proxy, request::Request, Client, Failure, Server, PATIENCE};
use std::{
    ffi::{OsStr, OsString},
    io::{self, BufRead, BufReader, Read, Write},
    net::TcpStream,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    process::{Command, Stdio},
};

/// How long a program's header may be.
const HEADER: u64 = 64 * 1024;
/// The variables that say what the client asked. None may come from the
/// server's own environment instead.
const VARIABLES: &[&str] = &[
    "AUTH_TYPE",
    "CONTENT_LENGTH",
    "CONTENT_TYPE",
    "PATH_INFO",
    "QUERY_STRING",
    "REMOTE_ADDR",
    "REMOTE_PORT",
    "REMOTE_USER",
];

pub struct Program {
    /// The script's directory, where it runs.
    pub directory: PathBuf,
    /// The script's file name.
    pub file: OsString,
    /// What runs the script, when it doesn't run by itself.
    pub interpreter: Option<OsString>,
    /// The script's path in URLs, and what followed it.
    pub name: Vec<u8>,
    pub info: Vec<u8>,
}

/// Send the program's output on, with a status line before it.
fn relay(
    output: impl Read,
    client: &mut Client,
    headers_only: bool,
) -> io::Result<Option<Vec<u8>>> {
    let mut output = BufReader::new(output);
    let (mut head, mut status) = (Vec::new(), None);
    let mut whole = false;
    let mut limited = output.by_ref().take(HEADER);
    loop {
        let start = head.len();
        if limited.read_until(b'\n', &mut head)? == 0 {
            break;
        }
        let line = head[start..].trim_ascii();
        if line.is_empty() {
            whole = true;
            break;
        }
        let is_status = line
            .get(..7)
            .is_some_and(|key| key.eq_ignore_ascii_case(b"status:"));
        if is_status {
            status = Some(line[7..].trim_ascii().to_vec());
            head.truncate(start);
        }
    }
    if head.is_empty() && status.is_none() {
        return Ok(None);
    }
    let status = match head.strip_prefix(b"HTTP/") {
        // The program wrote the status line itself.
        Some(rest) => rest
            .splitn(2, |&b| b == b' ')
            .nth(1)
            .unwrap_or_default()
            .to_vec(),
        None => {
            let status = status.unwrap_or_else(|| b"200 OK".to_vec());
            head.splice(..0, [b"HTTP/1.1 ", &status[..], b"\r\n"].concat());
            status
        }
    };
    client.output.write_all(&head)?;
    if !(headers_only && whole) {
        // Each piece goes out as the program writes it.
        while let Ok(piece @ [_, ..]) = output.fill_buf() {
            client.output.write_all(piece)?;
            let n = piece.len();
            output.consume(n);
        }
    }
    let code = status.iter().take_while(|b| b.is_ascii_digit());
    Ok(Some(code.copied().collect()))
}

/// Say that the body may come, to a client that waits to hear it.
fn invite(request: &Request, client: &mut Client) -> io::Result<()> {
    let waits = request
        .field("expect")
        .is_some_and(|e| e.eq_ignore_ascii_case(b"100-continue"));
    if waits && request.modern && request.length != 0 {
        client.output.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
    }
    Ok(())
}

impl Program {
    fn command(&self, request: &Request, client: &Client, user: Option<&[u8]>) -> Command {
        // With its directory, no name is an option or found through PATH.
        let here = [b"./", self.file.as_bytes()].concat();
        let mut cmd = match &self.interpreter {
            Some(program) => {
                let mut cmd = Command::new(program);
                cmd.arg(match self.file.as_bytes().starts_with(b"-") {
                    true => OsStr::from_bytes(&here),
                    false => &self.file,
                });
                cmd
            }
            None => Command::new(OsStr::from_bytes(&here)),
        };
        cmd.current_dir(&self.directory);
        for (name, _) in std::env::vars_os() {
            let bytes = name.as_bytes();
            if bytes.starts_with(b"HTTP_") || VARIABLES.iter().any(|v| v.as_bytes() == bytes) {
                cmd.env_remove(name);
            }
        }
        let mut fields: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        for (name, value) in &request.fields {
            // Two names must not end up as one variable, and HTTP_PROXY
            // would tell the program's own client where to go.
            let special = ["authorization", "content-length", "content-type", "proxy"];
            if name.contains(&b'_')
                || special
                    .iter()
                    .any(|s| name.eq_ignore_ascii_case(s.as_bytes()))
            {
                continue;
            }
            let name = name.to_ascii_uppercase();
            let name = name.iter().map(|&b| if b == b'-' { b'_' } else { b });
            let name: Vec<u8> = b"HTTP_".iter().copied().chain(name).collect();
            match fields.iter_mut().find(|(old, _)| *old == name) {
                Some((_, all)) => {
                    let between: &[u8] = if name == b"HTTP_COOKIE" { b"; " } else { b", " };
                    all.extend([between, value].concat());
                }
                None => fields.push((name, value.clone())),
            }
        }
        let mut set = |name: &str, value: &[u8]| {
            cmd.env(name, OsStr::from_bytes(value));
        };
        for (name, value) in &fields {
            if let Ok(name) = std::str::from_utf8(name) {
                set(name, value);
            }
        }
        set("GATEWAY_INTERFACE", b"CGI/1.1");
        set("PATH_INFO", &self.info);
        set("QUERY_STRING", request.query.as_deref().unwrap_or_default());
        let peer = client
            .peer
            .map(|peer| (peer.ip().to_canonical().to_string(), peer.port()));
        let (address, port) = peer.unzip();
        set("REMOTE_ADDR", address.unwrap_or_default().as_bytes());
        if let Some(port) = port {
            set("REMOTE_PORT", port.to_string().as_bytes());
        }
        if let Some(user) = user {
            set("AUTH_TYPE", b"Basic");
            set("REMOTE_USER", user);
        }
        set("REQUEST_METHOD", &request.method);
        set("REQUEST_URI", &request.target);
        set("SCRIPT_NAME", &self.name);
        set("SERVER_PROTOCOL", b"HTTP/1.1");
        let software = format!("Wonderland-httpd/{}", env!("CARGO_PKG_VERSION"));
        set("SERVER_SOFTWARE", software.as_bytes());
        if request.field("content-length").is_some() {
            set("CONTENT_LENGTH", request.length.to_string().as_bytes());
        }
        if let Some(kind) = request.field("content-type") {
            set("CONTENT_TYPE", kind);
        }
        cmd
    }
}

impl Server {
    pub fn run(
        &self,
        client: &mut Client,
        request: &Request,
        program: &Program,
        user: Option<&[u8]>,
    ) -> Result<(), Failure> {
        let mut cmd = program.command(request, client, user);
        let body = if request.length == 0 {
            Stdio::null()
        } else {
            Stdio::piped()
        };
        let started = cmd.stdin(body).stdout(Stdio::piped()).spawn();
        let mut child = started.map_err(|_| Failure::Refused(404, crate::reply::NOT_FOUND))?;
        if let Some(mut to) = child.stdin.take() {
            invite(request, client)?;
            // The program may answer before it has read everything, or never
            // read it. This ends with the program or with the connection.
            let mut from = client.take_input().take(request.length);
            std::thread::Builder::new().spawn(move || io::copy(&mut from, &mut to))?;
        }
        let output = child
            .stdout
            .take()
            .ok_or(Failure::Io(io::ErrorKind::BrokenPipe.into()))?;
        let sent = relay(output, client, request.method == b"HEAD");
        // A program may go on with its work after it closed its output.
        std::thread::Builder::new().spawn(move || child.wait())?;
        if let Some(status) = sent? {
            let status = String::from_utf8_lossy(&status);
            self.log(client, 1, format_args!("response:{status}"));
        }
        Ok(())
    }

    pub fn pass_on(
        &self,
        client: &mut Client,
        request: &Request,
        proxy: &Proxy,
    ) -> Result<(), Failure> {
        let bad = |_| Failure::Refused(502, "The other server did not answer");
        let address = proxy
            .address()
            .map_err(|_| io::ErrorKind::NotFound.into())
            .map_err(bad)?;
        let mut other = TcpStream::connect_timeout(&address, PATIENCE).map_err(bad)?;
        let rest = crate::request::Path {
            parts: request.path.parts[proxy.path.len()..].to_vec(),
            directory: request.path.directory,
        };
        let mut head = [&request.method[..], b" ", &proxy.new].concat();
        let bare = rest.parts.is_empty() && !rest.directory && !proxy.new.is_empty();
        if !bare {
            head.extend(rest.encode());
        }
        if let Some(query) = &request.query {
            head.extend([b"?", &query[..]].concat());
        }
        head.extend(b" HTTP/1.0\r\n");
        for (name, value) in &request.fields {
            // These are about this connection, not about the request.
            let own = ["connection", "expect", "keep-alive", "te", "upgrade"];
            if !own
                .iter()
                .any(|own| name.eq_ignore_ascii_case(own.as_bytes()))
            {
                head.extend([name, &b": "[..], value, b"\r\n"].concat());
            }
        }
        head.extend(b"\r\n");
        let sent = other.write_all(&head);
        sent.map_err(bad)?;
        invite(request, client)?;
        io::copy(&mut client.take_input().take(request.length), &mut other)?;
        other.set_read_timeout(Some(PATIENCE))?;
        let mut reply = BufReader::new(other);
        // Once a part of the reply is out, there is no other to send.
        if reply.fill_buf().map_err(bad)?.is_empty() {
            return Err(bad(io::ErrorKind::UnexpectedEof.into()));
        }
        io::copy(&mut reply, &mut client.output)?;
        Ok(())
    }
}

impl Program {
    pub fn new(directory: PathBuf, file: &[u8]) -> Self {
        Self {
            directory,
            file: OsString::from_vec(file.to_vec()),
            interpreter: None,
            name: Vec::new(),
            info: Vec::new(),
        }
    }
}
