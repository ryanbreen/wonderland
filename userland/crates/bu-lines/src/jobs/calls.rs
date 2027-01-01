//! The functions for jobs and channels: Vim's reference manual, job-functions-details and
//! channel-functions-details.
use super::{
    channel::{text_of, Channel, Mode, Part, Which, PARTS},
    options::{For, Wanted},
    run, Job,
};
use crate::{
    builtin::path_of,
    editing::dictionary,
    files::expanded,
    texts::about,
    value::{blob, Special, Value},
    Editor, Result,
};
use std::{
    fs::File,
    io::{self, Write},
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    os::{fd::OwnedFd, unix::net::UnixStream},
    rc::Rc,
    time::{Duration, Instant},
};
use Value::{Number, Text};

const WRONG: &str = "E475: Invalid argument:";
const CLOSED: &str = "E906: Not an open channel";
const NOT_WRITTEN: &str = "E630: %s(): Write while not connected";
const NO_VALUES: &str = "E912: Cannot use ch_evalexpr()/ch_sendexpr() with a raw or nl channel";
const NO_CALLBACK: &str = "E917: Cannot use a callback with %s()";
const NO_DICT: &str = "E1206: Dictionary required for argument %s";
const NO_ADDRESS: &str = "E901: getaddrinfo() in channel_open(): %s";
const NO_CONNECTION: &str = "E902: Cannot connect to port: %s";
const NO_FILE: &str = "E484: Can't open file %s";
/// The kernel never answers at once, so that a connection has a moment even without "waittime".
const LEAST_WAIT: Duration = Duration::from_millis(50);
/// "waittime" below 0 waits for ever; Ctrl-C ends that after so long at most.
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// What ch_read() and its relatives wait for.
#[derive(Clone, Copy, PartialEq)]
enum Read {
    Message,
    All,
    Bytes,
}

fn text(value: impl Into<Vec<u8>>) -> Value {
    Text(value.into())
}
fn job_of(value: &Value) -> Result<Option<Rc<Job>>> {
    match value {
        Value::Job(job) => Ok(job.clone()),
        value => Err(wrong(value)),
    }
}
fn wrong(value: &Value) -> &'static str {
    about(value.text().unwrap_or_default(), WRONG)
}
/// The channel that an argument is, or that a job has.
fn channel_of(value: &Value) -> Result<Option<Rc<Channel>>> {
    match value {
        Value::Channel(channel) => Ok(channel.clone()),
        Value::Job(job) => Ok(job.as_ref().and_then(|job| job.channel.borrow().clone())),
        value => Err(wrong(value)),
    }
}
/// The same for one that is open, or has something left.
fn open_channel(value: &Value) -> Result<Rc<Channel>> {
    let channel = channel_of(value)?.ok_or(CLOSED)?;
    match channel.status() {
        "closed" => Err(CLOSED),
        _ => Ok(channel),
    }
}

impl Editor {
    pub(crate) fn on_jobs(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        Ok(Some(match name {
            b"job_start" => {
                let command = self.command_of(&given[0])?;
                let wanted = self.options_of(given.get(1), For::Start)?;
                Value::Job(Some(self.start_job(command, &wanted, out)?))
            }
            b"job_status" => {
                let job = job_of(&given[0])?;
                text(job.map_or("fail", |job| job.status()))
            }
            b"job_getchannel" => {
                let job = job_of(&given[0])?;
                Value::Channel(job.and_then(|job| job.channel.borrow().clone()))
            }
            b"job_info" => match given.first() {
                None => {
                    let all = self
                        .jobs
                        .list
                        .iter()
                        .map(|job| Value::Job(Some(job.clone())));
                    all.collect::<Vec<_>>().into()
                }
                Some(job) => match job_of(job)? {
                    Some(job) => self.info_of_job(&job),
                    None => return Err("E916: Not a valid job"),
                },
            },
            b"job_setoptions" => {
                let job = job_of(&given[0])?;
                let wanted = self.options_of(given.get(1), For::Job)?;
                if let Some(job) = job {
                    if let Some(stop) = wanted.stop {
                        *job.stop.borrow_mut() = stop;
                    }
                    if let Some(exit) = wanted.exit {
                        *job.exit.borrow_mut() = exit;
                    }
                }
                Number(0)
            }
            b"job_stop" => {
                let job = job_of(&given[0])?;
                let way = given.get(1).map_or(Ok(Vec::new()), Value::text)?;
                let Some(signal) = run::signal_of(&way) else {
                    return Ok(Some(Number(0)));
                };
                let Some(job) = job else {
                    return Ok(Some(Number(0)));
                };
                job.signal(signal);
                Number(1)
            }
            b"ch_open" => {
                let address = given[0].text()?;
                let wanted = self.options_of(given.get(1), For::Open)?;
                self.unrestricted()?;
                Value::Channel(self.open_socket(&address, &wanted)?)
            }
            b"ch_status" => {
                let wanted = self.options_of(given.get(1), For::Read)?;
                let Some(channel) = channel_of(&given[0])? else {
                    return Ok(Some(text("fail")));
                };
                match wanted.part {
                    None => text(channel.status()),
                    Some(which) => text(channel.state.borrow().parts[which as usize].status()),
                }
            }
            b"ch_canread" => {
                let channel = channel_of(&given[0])?;
                self.pump_jobs();
                channel
                    .is_some_and(|channel| channel.state.borrow().parts.iter().any(Part::has_more))
                    .into()
            }
            b"ch_close" | b"ch_close_in" => {
                let channel = open_channel(&given[0])?;
                let mut state = channel.state.borrow_mut();
                match name {
                    b"ch_close" => {
                        state.close();
                        state.done = true;
                    }
                    _ => {
                        let input = state.input();
                        state.part(input).end();
                    }
                }
                Number(0)
            }
            b"ch_getbufnr" => {
                let channel = channel_of(&given[0])?;
                let wanted = given[1].text()?;
                let part = PARTS.iter().find(|(_, name)| name.as_bytes() == wanted);
                let buffer = channel.zip(part).and_then(|(channel, (which, _))| {
                    let state = channel.state.borrow();
                    let shared = *which == Which::Err && state.parts[*which as usize].io == "out";
                    let which = if shared { Which::Out } else { *which };
                    state.parts[which as usize].buffer
                });
                Number(buffer.map_or(-1, |buffer| buffer as i64))
            }
            b"ch_getjob" => {
                let channel = channel_of(&given[0])?;
                Value::Job(channel.and_then(|channel| channel.state.borrow().job.upgrade()))
            }
            b"ch_info" => {
                channel_of(&given[0])?.map_or(Number(0), |channel| info_of(&channel))
            }
            b"ch_setoptions" => {
                let channel = channel_of(&given[0])?.ok_or(CLOSED)?;
                let wanted = self.options_of(given.get(1), For::Change)?;
                wanted.apply(&mut channel.state.borrow_mut());
                Number(0)
            }
            b"ch_read" | b"ch_readraw" | b"ch_readblob" => {
                let wanted = self.options_of(given.get(1), For::Read)?;
                let channel = match channel_of(&given[0])? {
                    Some(channel) if channel.status() != "closed" => channel,
                    _ => return Err(CLOSED),
                };
                let how = match name {
                    b"ch_read" => Read::Message,
                    b"ch_readraw" => Read::All,
                    _ => Read::Bytes,
                };
                let which = wanted.part.unwrap_or(channel.state.borrow().first());
                self.read_channel(&channel, which, how, wanted.id, wanted.all.timeout)?
            }
            b"ch_sendraw" | b"ch_evalraw" => {
                let data = match &given[1] {
                    Value::Blob(bytes) => bytes.items.borrow().clone(),
                    value => value.text()?,
                };
                let wanted = self.options_of(given.get(2), For::Send)?;
                let channel = open_channel(&given[0])?;
                let waits = name == b"ch_evalraw";
                if waits && wanted.all.callback.is_some() {
                    return Err(about(name, NO_CALLBACK));
                }
                self.send_to(&channel, name, &data)?;
                let which = channel.state.borrow().first();
                if let Some(Some(callback)) = wanted.all.callback {
                    channel.state.borrow_mut().part(which).callback = Some(callback);
                }
                if !waits {
                    return Ok(Some(text("")));
                }
                self.read_channel(&channel, which, Read::Message, None, wanted.all.timeout)?
            }
            b"ch_sendexpr" | b"ch_evalexpr" => self.send_value(name, given)?,
            b"ch_log" => {
                if let Some(channel) = given.get(1) {
                    channel_of(channel)?;
                }
                let message = given[0].text()?;
                self.log_job(&[b"ch_log(): ", &message[..]].concat());
                Number(0)
            }
            b"ch_logfile" => {
                let name = given[0].text()?;
                let mode = given.get(1).map_or(Ok(Vec::new()), Value::text)?;
                self.log_job(b"the log ends here");
                self.jobs.log = None;
                if !name.is_empty() {
                    self.unrestricted()?;
                    let empties = mode.contains(&b'w');
                    let mut how = File::options();
                    how.create(true)
                        .write(true)
                        .append(!empties)
                        .truncate(empties);
                    let file = how.open(path_of(&expanded(&name)));
                    let mut file = file.map_err(|_| about(name, NO_FILE))?;
                    let time = crate::messages::clock(b"%a %b %e %H:%M:%S %Y", None, &self.times());
                    let head = [b"==== start log session ", &time[..], b" ====\n"].concat();
                    let _ = file.write_all(&head);
                    self.jobs.log = Some((file, Instant::now()));
                }
                Number(0)
            }
            _ => return Ok(None),
        }))
    }
    fn send_to(&mut self, channel: &Rc<Channel>, name: &[u8], data: &[u8]) -> Result<()> {
        let sent = {
            let mut state = channel.state.borrow_mut();
            let input = state.input();
            state.part(input).send(data)
        };
        self.log_job(&[b"sent: ", data.trim_ascii_end()].concat());
        if !sent {
            return Err(about(name, NOT_WRITTEN));
        }
        // What does not fit waits for later turns, and for this one as long as all goes on.
        let start = Instant::now();
        loop {
            let waits = {
                let mut state = channel.state.borrow_mut();
                let input = state.input();
                state.part(input).waits()
            };
            if waits == 0 || start.elapsed() > Duration::from_secs(2) || crate::interrupted() {
                return Ok(());
            }
            self.wait_for_jobs(super::LOOK, None);
            self.pump_jobs();
        }
    }
    /// ch_sendexpr() and ch_evalexpr().
    fn send_value(&mut self, name: &[u8], given: &[Value]) -> Result<Value> {
        let waits = name == b"ch_evalexpr";
        let wanted = self.options_of(given.get(2), For::Send)?;
        let channel = open_channel(&given[0])?;
        let callback = wanted.all.callback.clone().flatten();
        if waits && callback.is_some() {
            return Err(about(name, NO_CALLBACK));
        }
        let (data, id, which, lsp) = {
            let mut state = channel.state.borrow_mut();
            let (first, input) = (state.first(), state.input());
            let mode = state.part(input).mode;
            if !mode.has_values() {
                return Err(NO_VALUES);
            }
            let asks = waits || callback.is_some();
            let (value, id) = match mode {
                Mode::Lsp => {
                    let Value::Dict(dict) = &given[1] else {
                        return Err(about("2", NO_DICT));
                    };
                    let mut items = dict.items.borrow().clone();
                    let mut id = 0;
                    if asks && (waits || !items.contains_key(&b"id"[..])) {
                        state.last += 1;
                        id = state.last;
                        items.insert(b"id".to_vec(), Number(id));
                    } else if let Some(Number(own)) = items.get(&b"id"[..]) {
                        id = *own;
                        state.last = state.last.max(id);
                    }
                    items.insert(b"jsonrpc".to_vec(), text("2.0"));
                    (Value::from(items), id)
                }
                _ => {
                    state.last += 1;
                    let id = state.last;
                    (vec![Number(id), given[1].clone()].into(), id)
                }
            };
            let mut data = crate::json::encoded(&value, mode == Mode::Js)?;
            match mode {
                Mode::Lsp => {
                    let head = format!("Content-Length: {}\r\n\r\n", data.len());
                    data.splice(0..0, head.into_bytes());
                }
                _ => data.push(b'\n'),
            }
            if let Some(callback) = callback {
                state.part(first).asked.push((id, callback));
            }
            (data, id, first, mode == Mode::Lsp)
        };
        self.send_to(&channel, name, &data)?;
        if waits {
            return self
                .read_channel(&channel, which, Read::Message, Some(id), wanted.all.timeout)
                .map(|value| match value {
                    Value::List(list) if !lsp => {
                        list.items.borrow().get(1).cloned().unwrap_or(text(""))
                    }
                    Value::Special(_) if lsp => dictionary([]),
                    Value::Special(Special::None) => text(""),
                    value => value,
                });
        }
        Ok(match lsp {
            true if id != 0 => dictionary([("id", Number(id))]),
            true => dictionary([]),
            false => text(""),
        })
    }
    /// Wait for a message of a part, or for the end of it, or of the time.
    fn read_channel(
        &mut self,
        channel: &Rc<Channel>,
        which: Which,
        how: Read,
        id: Option<i64>,
        timeout: Option<i64>,
    ) -> Result<Value> {
        let start = Instant::now();
        let time = timeout.unwrap_or(channel.state.borrow().parts[which as usize].timeout);
        let time = Duration::from_millis(time.max(0) as u64);
        loop {
            self.pump_jobs();
            let ends = {
                let mut state = channel.state.borrow_mut();
                let part = state.part(which);
                let found = take(part, how, id);
                if let Some(value) = found.map_err(|error| self.named(error))? {
                    return Ok(value);
                }
                !part.reads()
            };
            let left = time.saturating_sub(start.elapsed());
            if ends || left.is_zero() || crate::interrupted() {
                let state = channel.state.borrow();
                let values = state.parts[which as usize].mode.has_values();
                return Ok(match how {
                    Read::Message if values => Value::Special(Special::None),
                    Read::Bytes => blob(Vec::new()),
                    _ => text(""),
                });
            }
            self.wait_for_jobs(left.min(super::LOOK * 2), None);
        }
    }
    /// Connect with a socket. None where nobody listens.
    fn open_socket(&mut self, address: &[u8], wanted: &Wanted) -> Result<Option<Rc<Channel>>> {
        let bad = || about(address, WRONG);
        let wait = match wanted.wait {
            time if time < 0 => LONGEST_WAIT,
            time => Duration::from_millis(time as u64).clamp(LEAST_WAIT, LONGEST_WAIT),
        };
        let mut afar = false;
        let (fd, address): (OwnedFd, _) = match address.strip_prefix(b"unix:") {
            Some(path) => {
                let path = expanded(path);
                let socket = UnixStream::connect(path_of(&path))
                    .map_err(|error| about(bu_diag::file_error(&error), NO_CONNECTION))?;
                (socket.into(), (path, 0))
            }
            None => {
                let at = address.iter().rposition(|&b| b == b':').ok_or_else(bad)?;
                let (host, port) = (&address[..at], &address[at + 1..]);
                let port = std::str::from_utf8(port)
                    .ok()
                    .and_then(|port| port.parse::<u16>().ok());
                let port = port.filter(|port| *port > 0).ok_or_else(bad)?;
                let bare = host
                    .strip_prefix(b"[")
                    .and_then(|host| host.strip_suffix(b"]"));
                let host = String::from_utf8_lossy(bare.unwrap_or(host)).into_owned();
                let found = (&host[..], port).to_socket_addrs();
                let found = found.map_err(|error| about(reason(&error), NO_ADDRESS))?;
                let connect = |to| TcpStream::connect_timeout(&to, wait).ok();
                let Some(socket) = found.into_iter().find_map(connect) else {
                    return Ok(None);
                };
                let _ = socket.set_nodelay(true);
                let near = |peer: SocketAddr| peer.ip().to_canonical().is_loopback();
                afar = !socket.peer_addr().is_ok_and(near);
                (socket.into(), (host.into_bytes(), port))
            }
        };
        self.jobs.last += 1;
        let channel = Channel::new(self.jobs.last);
        {
            let mut state = channel.state.borrow_mut();
            let part = state.part(Which::Socket);
            (part.mode, part.io) = (Mode::Json, "socket");
            wanted.apply(&mut state);
            let writes = fd.try_clone().map_err(|_| "Cannot open a socket")?;
            state.connect(Which::Socket, Some(fd), Some(writes));
            (state.address, state.afar) = (Some(address), afar);
        }
        self.jobs.channels.push(channel.clone());
        Ok(Some(channel))
    }
    /// Keep what an error is about.
    pub(super) fn named(&mut self, error: &'static str) -> &'static str {
        if let Some(about) = crate::texts::what_about() {
            self.detail = about;
        }
        error
    }
}

/// What the system says of a name that it does not know, without the words before that.
fn reason(error: &io::Error) -> String {
    let text = error.to_string();
    match text.split_once(": ") {
        Some((_, reason)) => reason.into(),
        None => text,
    }
}

/// Take a message out of a part, if there is one.
fn take(part: &mut Part, how: Read, id: Option<i64>) -> Result<Option<Value>> {
    match how {
        Read::Message if part.mode.has_values() => {
            let lsp = part.mode == Mode::Lsp;
            let fits = |value: &Value| match super::split(value, lsp) {
                Some((found, _)) => id.is_none_or(|id| id == found),
                None => false,
            };
            match part.kept(fits) {
                Some((value, _)) => Ok(Some(value)),
                None => part.next_kept(fits),
            }
        }
        Read::Message => Ok(part.message().map(|message| text_of(&message))),
        // Measured: a line ends the text of a mode with lines, and all that is there comes in
        // the others.
        Read::All if part.mode == Mode::Lines => {
            Ok(part.message().map(|message| text_of(&message)))
        }
        Read::All if part.mode != Mode::Raw => {
            Ok(part.line_or_all().map(|message| text_of(&message)))
        }
        Read::All | Read::Bytes => {
            let all = part.all();
            Ok((!all.is_empty()).then(|| match how {
                Read::Bytes => blob(all),
                _ => text_of(&all),
            }))
        }
    }
}

/// What ch_info() has.
fn info_of(channel: &Rc<Channel>) -> Value {
    let status = channel.status();
    let state = channel.state.borrow();
    let mut all = vec![
        ("id".to_string(), Number(channel.id)),
        ("status".to_string(), text(status)),
    ];
    match &state.address {
        Some((path, 0)) => all.push(("path".into(), Text(path.clone()))),
        Some((host, port)) => {
            all.push(("hostname".into(), Text(host.clone())));
            all.push(("port".into(), Number((*port).into())));
        }
        None => {}
    }
    for (which, name) in PARTS {
        let part = &state.parts[which as usize];
        if (which == Which::Socket) != state.address.is_some() {
            continue;
        }
        all.push((format!("{name}_status"), text(part.status())));
        all.push((format!("{name}_mode"), text(part.mode.name())));
        all.push((format!("{name}_io"), text(part.io)));
        all.push((format!("{name}_timeout"), Number(part.timeout)));
    }
    let all: std::collections::BTreeMap<_, _> = all
        .into_iter()
        .map(|(key, value)| (key.into_bytes(), value))
        .collect();
    all.into()
}
