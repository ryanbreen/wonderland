//! The sockets of the Internet, and of the host itself.
use super::*;
use std::{
    collections::HashMap,
    fs,
    io::Read,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
};

const STATES: [&str; 12] = [
    "UNKNOWN",
    "ESTABLISHED",
    "SYN_SENT",
    "SYN_RECV",
    "FIN_WAIT1",
    "FIN_WAIT2",
    "TIME_WAIT",
    "CLOSE",
    "CLOSE_WAIT",
    "LAST_ACK",
    "LISTEN",
    "CLOSING",
];
/// The heading of the column that -p adds, and its width.
const PROGRAM: &str = " PID/Program name    ";
const PROGRAM_WIDTH: usize = 20;

pub fn print(n: &mut Net, o: &Options, names: &Names, w: &mut dyn Write) -> Result<()> {
    let none = o.families.iter().all(|f| *f == "ddp") && !o.protocols();
    let (v4, v6) = (o.family("inet"), o.family("inet6"));
    let any = !v4 && !v6;
    let groups = o.has("groups");
    let verbose = o.has("verbose") && none && !groups;
    let unix = none && !groups || o.family("unix");
    let broken = if unix {
        broken_names(n)
    } else {
        HashMap::new()
    };
    let n = &*n;
    let show = Show {
        n,
        o,
        names,
        owners: if o.has("programs") {
            Owners::load(n)?
        } else {
            Owners::default()
        },
        services: if o.numeric("numeric-ports") {
            HashMap::new()
        } else {
            services(n)?
        },
        users: if o.extend == 0 || o.numeric("numeric-users") {
            HashMap::new()
        } else {
            users(n)?
        },
        broken,
    };
    let internet = v4 || v6 || o.protocols();
    if internet || none && !groups {
        show.internet(v4 || any, v6 || any, w)?
    }
    if groups {
        groups::print(n, v4 || any, v6 || any, names, w)?
    }
    if unix {
        show.unix(w)?
    }
    if verbose {
        for name in ["AF IPX", "AF AX25", "AF X25", "AF NETROM", "AF ROSE"] {
            note(name, w)?
        }
    }
    let other = |f: &&&str| !matches!(**f, "inet" | "inet6" | "unix" | "ddp");
    match o.families.iter().find(other) {
        Some(family) => {
            w.flush()?;
            Err(unsupported(&format!("AF {}", family.to_uppercase())))
        }
        None => Ok(()),
    }
}

/// Say that something is not there, and go on.
fn note(what: &str, w: &mut dyn Write) -> Result<()> {
    w.flush()?;
    let text = format!("netstat: no support for `{what}' on this system.\n");
    io::stderr().write_all(text.as_bytes())
}

struct Show<'a> {
    n: &'a Net,
    o: &'a Options,
    names: &'a Names,
    owners: Owners,
    /// The names of services by port and protocol, and of the protocols of
    /// raw sockets.
    services: HashMap<(u32, &'static str), Vec<u8>>,
    users: HashMap<u32, Vec<u8>>,
    /// The names of Unix sockets that hold a newline.
    broken: HashMap<u64, usize>,
}
impl Show<'_> {
    /// Which sockets the heading says are shown.
    fn which(&self) -> &'static str {
        match (self.o.has("all"), self.o.has("listening")) {
            (true, _) => "servers and established",
            (false, true) => "only servers",
            (false, false) => "w/o servers",
        }
    }
    fn wanted(&self, server: bool) -> bool {
        self.o.has("all") || self.o.has("listening") == server
    }
    fn program(&self, inode: u64, w: &mut dyn Write) -> Result<()> {
        let owner = self.owners.0.get(&inode);
        padded(w, owner.map_or(&b"-"[..], Vec::as_slice), PROGRAM_WIDTH)
    }
    fn internet(&self, v4: bool, v6: bool, w: &mut dyn Write) -> Result<()> {
        write!(
            w,
            "Active Internet connections ({})\n\
             Proto Recv-Q Send-Q Local Address           Foreign Address         State      ",
            self.which()
        )?;
        for (wanted, heading) in [
            (self.o.extend > 0, " User       Inode     "),
            (self.o.has("programs"), PROGRAM),
            (self.o.has("timers"), " Timer"),
        ] {
            if wanted {
                w.write_all(heading.as_bytes())?
            }
        }
        writeln!(w)?;
        for (option, file, file6) in [
            ("tcp", "tcp", "tcp6"),
            ("udp", "udp", "udp6"),
            ("udplite", "udplite", "udplite6"),
            ("raw", "raw", "raw6"),
        ] {
            let chosen = self.o.has(option);
            for (file, six) in [(file, false), (file6, true)] {
                let family = if six { v6 } else { v4 };
                if !family || self.o.protocols() && !chosen {
                    continue;
                }
                match self.n.table(file) {
                    // Only an option for one protocol asks for its table.
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        let name = format!("AF INET ({file})");
                        if chosen && !six {
                            w.flush()?;
                            return Err(unsupported(&name));
                        }
                        if self.o.has("verbose") && !six {
                            note(&name, w)?
                        }
                    }
                    data => {
                        for line in lines(&data?).skip(1) {
                            self.row(option, six, line, w)?
                        }
                    }
                }
            }
            let sctp = self.o.has("sctp") || !self.o.protocols();
            if option == "tcp" && sctp && v4 {
                self.sctp(w)?
            }
        }
        Ok(())
    }
    /// The sockets of SCTP, of both families: those that listen, and the
    /// associations. Each has a row for every further address.
    fn sctp(&self, w: &mut dyn Write) -> Result<()> {
        for (file, server) in [("sctp/eps", true), ("sctp/assocs", false)] {
            if !self.wanted(server) {
                continue;
            }
            let data = match self.n.table(file) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    let name = "AF INET (sctp)";
                    if self.o.has("sctp") {
                        w.flush()?;
                        return Err(unsupported(name));
                    }
                    if self.o.has("verbose") && self.o.families.is_empty() {
                        note(name, w)?
                    }
                    return Ok(());
                }
                data => data?,
            };
            for line in lines(&data).skip(1) {
                let f: Vec<_> = fields(line).collect();
                if server {
                    self.endpoint(&f, w)?
                } else {
                    self.association(&f, w)?
                }
            }
        }
        Ok(())
    }
    fn endpoint(&self, f: &[&[u8]], w: &mut dyn Write) -> Result<()> {
        let [_, _, _, state, _, port, user, inode, ref rest @ ..] = f[..] else {
            return Err(invalid());
        };
        let near = self.ends(rest, port, true);
        write!(w, "{:20}", "sctp")?;
        self.pairs(&near, None, (state, user, inode), w)
    }
    fn association(&self, f: &[&[u8]], w: &mut dyn Write) -> Result<()> {
        let [_, _, _, state, _, _, _, send, receive, user, inode, port, peer, ref rest @ ..] =
            f[..]
        else {
            return Err(invalid());
        };
        let middle = rest.iter().position(|&f| f == b"<->");
        let (near, far) = rest.split_at(middle.ok_or_else(invalid)?);
        let (near, far) = (
            self.ends(near, port, false),
            self.ends(&far[1..], peer, false),
        );
        let (receive, send): (u32, u32) = (num(receive)?, num(send)?);
        write!(w, "{:<5} {receive:>6} {send:>6} ", "sctp")?;
        self.pairs(&near, Some(&far), (state, user, inode), w)
    }
    /// The addresses at the start of a list, with the port after the first
    /// or after each. A star marks the one that packets go to. Any option for
    /// numbers shows the addresses as numbers, as in the original.
    fn ends(&self, list: &[&[u8]], port: &[u8], each: bool) -> Vec<Vec<u8>> {
        let options = ["numeric-ports", "numeric-users", "symbolic"];
        let numbers = Names::numeric();
        let names = if options.iter().any(|s| self.o.has(s)) {
            &numbers
        } else {
            self.names
        };
        let ip = |text: &&[u8]| {
            let text = text.strip_prefix(b"*").unwrap_or(text);
            std::str::from_utf8(text).ok()?.parse().ok()
        };
        let mut out = vec![];
        for ip in list.iter().map_while(ip) {
            let mut text = names.show(ip);
            if each || out.is_empty() {
                text = [&text[..], b":", port].concat()
            }
            out.push(text)
        }
        out
    }
    /// The addresses of both ends side by side, or those of a listener in the
    /// width of both, the state after the first of them, and what the options
    /// add after the last.
    fn pairs(
        &self,
        near: &[Vec<u8>],
        far: Option<&[Vec<u8>]>,
        (state, user, inode): (&[u8], &[u8], &[u8]),
        w: &mut dyn Write,
    ) -> Result<()> {
        let mut state = tcp_state(num(state)?);
        let count = near.len().max(far.map_or(1, |far| far.len()));
        for i in 0..count {
            if i > 0 {
                write!(w, "\n{:20}", "")?
            }
            let of = |list: &[Vec<u8>]| list.get(i).cloned().unwrap_or_default();
            match far {
                Some(far) => {
                    padded(w, &of(near), 23)?;
                    w.write_all(b" ")?;
                    padded(w, &of(far), 23)?
                }
                None => padded(w, &of(near), 47)?,
            }
            write!(w, " {state:<11}")?;
            state = ""
        }
        self.owner(user, num(inode)?, w)?;
        if self.o.has("timers") {
            w.write_all(b" ")?
        }
        writeln!(w)
    }
    /// The columns of -e and -p.
    fn owner(&self, user: &[u8], inode: u64, w: &mut dyn Write) -> Result<()> {
        if self.o.extend > 0 {
            let id: u32 = num(user)?;
            let name = self.users.get(&id).cloned();
            w.write_all(b" ")?;
            padded(w, &name.unwrap_or_else(|| id.to_string().into()), 10)?;
            write!(w, " {inode:<10}")?;
        }
        if self.o.has("programs") {
            w.write_all(b" ")?;
            self.program(inode, w)?
        }
        Ok(())
    }
    fn row(&self, protocol: &str, six: bool, line: &[u8], w: &mut dyn Write) -> Result<()> {
        let f: Vec<_> = fields(line).take(10).collect();
        let [_, local, remote, state, queues, timer, retries, user, timeout, inode] = f[..] else {
            return Err(invalid());
        };
        let (local, remote) = (endpoint(local)?, endpoint(remote)?);
        if !self.wanted(remote.1 == 0) {
            return Ok(());
        }
        let label = match (protocol, six) {
            ("udplite", false) => "udpl",
            ("udplite", true) => "udpl6",
            ("tcp", true) => "tcp6",
            ("udp", true) => "udp6",
            ("raw", true) => "raw6",
            (name, _) => name,
        };
        let (send, receive) = pair(queues)?;
        write!(w, "{label:<5} {:>6} {:>6} ", hex(receive)?, hex(send)?)?;
        for end in [local, remote] {
            padded(w, &self.address(end, protocol), 23)?;
            w.write_all(b" ")?
        }
        let state = hex(state)?;
        let state = match protocol {
            "raw" => state.to_string(),
            "tcp" => tcp_state(state).into(),
            _ if state == 7 => String::new(),
            _ if state == 1 => STATES[1].into(),
            _ => STATES[0].into(),
        };
        write!(w, "{state:<11}")?;
        self.owner(user, num(inode)?, w)?;
        if self.o.has("timers") {
            let (kind, when) = pair(timer)?;
            let kind = match hex(kind)? {
                0 => "off".into(),
                1 => "on".into(),
                2 => "keepalive".into(),
                3 => "timewait".into(),
                4 => "probe".into(),
                other => format!("unkn-{other}"),
            };
            let when = f64::from(hex(when)?) / 100.0;
            let timeout: u64 = num(timeout)?;
            write!(w, " {kind} ({when:.2}/{}/{timeout})", hex(retries)?)?;
        }
        writeln!(w)
    }
    /// An address and a port. Without -W, a long address is cut so that both
    /// fit in the column.
    fn address(&self, (ip, port): (IpAddr, u32), protocol: &str) -> Vec<u8> {
        let kind = match protocol {
            "tcp" => "tcp",
            "raw" => "raw",
            _ => "udp",
        };
        let port = match self.services.get(&(port, kind)) {
            _ if port == 0 => b"*".to_vec(),
            Some(name) => name.clone(),
            None => port.to_string().into(),
        };
        let mut text = self.names.show(ip);
        if !self.o.has("wide") {
            text.truncate(22usize.saturating_sub(port.len()))
        }
        [&text[..], b":", &port].concat()
    }
    fn unix(&self, w: &mut dyn Write) -> Result<()> {
        writeln!(w, "Active UNIX domain sockets ({})", self.which())?;
        let programs = self.o.has("programs");
        writeln!(
            w,
            "Proto RefCnt Flags       Type       State         I-Node  {} Path",
            if programs { PROGRAM } else { "" }
        )?;
        let data = match self.n.table("unix") {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if self.o.family("unix") {
                    w.flush()?;
                    return Err(unsupported("AF UNIX"));
                }
                if self.o.has("verbose") {
                    note("AF UNIX", w)?
                }
                return Ok(());
            }
            data => data?,
        };
        for row in local_rows(&data, &self.broken) {
            let Ok(socket) = row else {
                w.flush()?;
                io::stderr().write_all(b"warning, got bogus unix line.\n")?;
                continue;
            };
            let Local {
                count,
                bits,
                kind,
                state,
                inode,
                path,
            } = socket;
            let accepts = bits & 0x10000 != 0;
            if !self.wanted(accepts) {
                continue;
            }
            let mut flags = String::from("[ ");
            for (bit, name) in [(0x10000, "ACC "), (0x20000, "W "), (0x40000, "N ")] {
                if bits & bit != 0 {
                    flags.push_str(name)
                }
            }
            flags.push(']');
            let kind = match kind {
                1 => "STREAM",
                2 => "DGRAM",
                3 => "RAW",
                4 => "RDM",
                5 => "SEQPACKET",
                _ => "UNKNOWN",
            };
            let state = match state {
                0 => "FREE",
                1 if accepts => "LISTENING",
                1 => "",
                2 => "CONNECTING",
                3 => "CONNECTED",
                4 => "DISCONNECTING",
                _ => "UNKNOWN",
            };
            write!(
                w,
                "unix  {count:<6} {flags:<11} {kind:<10} {state:<13} {inode:<8} "
            )?;
            if programs {
                self.program(inode, w)?;
                w.write_all(b" ")?
            }
            w.write_all(&printable(path))?;
            writeln!(w)?
        }
        Ok(())
    }
}

/// The word for a state of a socket, which SCTP shares with TCP.
fn tcp_state(state: u32) -> &'static str {
    STATES.get(state as usize).unwrap_or(&STATES[0])
}
fn pair(text: &[u8]) -> Result<(&[u8], &[u8])> {
    let colon = text.iter().position(|&b| b == b':').ok_or_else(invalid)?;
    Ok((&text[..colon], &text[colon + 1..]))
}
/// An address, whose words have the host's order of bytes, and a port.
fn endpoint(text: &[u8]) -> Result<(IpAddr, u32)> {
    let (address, port) = pair(text)?;
    let mut bytes = [0; 16];
    let words = address.chunks(8).zip(bytes.chunks_exact_mut(4));
    for (word, bytes) in words {
        bytes.copy_from_slice(&hex(word)?.to_ne_bytes())
    }
    let ip = match address.len() {
        8 => Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3]).into(),
        32 => Ipv6Addr::from(bytes).into(),
        _ => return Err(invalid()),
    };
    Ok((ip, hex(port)?))
}

/// services(5) and protocols(5): a name, and a number.
fn services(n: &Net) -> Result<HashMap<(u32, &'static str), Vec<u8>>> {
    let mut out = HashMap::new();
    for line in lines(&optional(n.root.join("etc/services"))?) {
        let mut f = bu_inet::fields(line);
        let (Some(name), Some(port)) = (f.next(), f.next()) else {
            continue;
        };
        for protocol in ["tcp", "udp"] {
            let number = port
                .strip_suffix(protocol.as_bytes())
                .and_then(|p| p.strip_suffix(b"/"));
            if let Some(Ok(number)) = number.map(num) {
                out.entry((number, protocol)).or_insert_with(|| name.into());
            }
        }
    }
    for line in lines(&optional(n.root.join("etc/protocols"))?) {
        let mut f = bu_inet::fields(line);
        if let (Some(name), Some(Ok(number))) = (f.next(), f.next().map(num)) {
            out.entry((number, "raw")).or_insert_with(|| name.into());
        }
    }
    Ok(out)
}
fn users(n: &Net) -> Result<HashMap<u32, Vec<u8>>> {
    let mut out = HashMap::new();
    for line in lines(&optional(n.root.join("etc/passwd"))?) {
        let mut f = line.split(|&b| b == b':');
        if let (Some(name), Some(Ok(id))) = (f.next(), f.nth(1).map(num)) {
            out.entry(id).or_insert_with(|| name.into());
        }
    }
    Ok(out)
}

/// The process of each socket: its number and its program's name.
#[derive(Default)]
struct Owners(HashMap<u64, Vec<u8>>);
impl Owners {
    fn load(n: &Net) -> Result<Self> {
        let mut out = HashMap::new();
        let mut hidden = false;
        let mut pids: Vec<u32> = fs::read_dir(bu_proc::Proc::new(&n.root).procfs())?
            .flatten()
            .filter_map(|e| num(e.file_name().as_encoded_bytes()).ok())
            .collect();
        // Of the processes that share a socket, the first is shown.
        pids.sort_unstable();
        for pid in pids {
            let at = bu_proc::Proc::new(&n.root).procfs().join(pid.to_string());
            let files = match fs::read_dir(at.join("fd")) {
                Ok(files) => files,
                Err(e) => {
                    hidden |= e.kind() == io::ErrorKind::PermissionDenied;
                    continue;
                }
            };
            let mut label = None;
            for file in files.flatten() {
                let target = fs::read_link(file.path()).ok();
                let inode = target.and_then(|t| {
                    let text = t.as_os_str().as_bytes();
                    let number = text.strip_prefix(b"socket:[")?.strip_suffix(b"]")?;
                    num::<u64>(number).ok()
                });
                if let Some(inode) = inode {
                    let label = label.get_or_insert_with(|| program(pid, &at.join("cmdline")));
                    out.entry(inode).or_insert_with(|| label.clone());
                }
            }
        }
        let user = bu_sys::user_ids().1;
        if hidden && user != 0 && !n.fixture() {
            let text = if out.is_empty() {
                format!("(No info could be read for \"-p\": geteuid()={user} but you should be root.)\n")
            } else {
                "(Not all processes could be identified, non-owned process info\n will not be shown, you would have to be root to see it all.)\n".into()
            };
            io::stderr().write_all(text.as_bytes())?
        }
        Ok(Self(out))
    }
}
/// The number, and the first word of the command without its folders, as much
/// as the column holds.
fn program(pid: u32, file: &std::path::Path) -> Vec<u8> {
    // A process sets the length of its own words.
    let mut line = vec![];
    let _ = fs::File::open(file).and_then(|f| f.take(8192).read_to_end(&mut line));
    let word = line.split(|&b| b == 0).next().unwrap_or_default();
    let name = match word.first() {
        Some(b'/') => word.rsplit(|&b| b == b'/').next().unwrap_or_default(),
        _ => word,
    };
    let mut label = [pid.to_string().as_bytes(), b"/", name].concat();
    label.truncate(PROGRAM_WIDTH - 1);
    printable(&label)
}
