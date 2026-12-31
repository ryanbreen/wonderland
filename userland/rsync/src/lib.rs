#![forbid(unsafe_code)]
//! rsync: copy files between folders and computers, and send only what differs.
mod access;
mod asked;
mod attrs;
mod batch;
mod begin;
mod conf;
mod convert;
mod daemon;
mod debug;
mod delete;
mod delta;
mod fake;
mod far;
mod files;
mod generate;
mod guest;
mod hooks;
mod human;
mod ids;
mod info;
mod link;
mod modes;
mod options;
mod pack;
mod place;
mod receive;
mod report;
mod rules;
mod say;
mod send;
mod serve;
mod similar;
mod source;
mod time;
mod tree;
mod trust;
mod wall;

use asked::Asked;
use bu_rsync::plan::Agreed;
use debug::tell;
use bu_sys::signal::{self, Sigaction};
use link::{From, In, Out, Record, Stop, To};
use options::{Names, Options};
use report::Report;
use say::{Quit, Say, Shown, LIKE};
use std::{
    ffi::OsString,
    fs::File,
    io,
    os::{fd::AsFd, unix::ffi::OsStringExt},
    process::ExitCode,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
    time::{Duration, Instant},
};

const HELP: &str = include_str!("help.txt");

fn version(level: u8) -> String {
    let line = bu_bytes::version_line("rsync", env!("CARGO_PKG_VERSION"));
    let (sums, squeezes) = (begin::SUMS, begin::SQUEEZES);
    if level > 1 {
        let list = |names: &str| names.split(' ').chain(["none"]).map(|name| format!("\"{name}\"")).collect::<Vec<_>>().join(", ");
        return format!(
            "{{\n  \"program\": \"rsync\",\n  \"version\": \"{LIKE}\",\n  \"protocol\": \"{}.0\",\n  \"implementation\": \"{line}\",\n  \
             \"checksum_list\": [ {} ],\n  \"compress_list\": [ {} ]\n}}\n",
            begin::NEWEST, list(sums), list(squeezes)
        );
    }
    format!(
        "{line}\nrsync  version {LIKE}  protocol version {}\nChecksum list:\n    {sums} none\nCompress list:\n    {squeezes} none\n",
        begin::NEWEST
    )
}

pub fn main(args: impl Iterator<Item = OsString>) -> ExitCode {
    let mut args = args.map(OsString::into_vec);
    let program = args.next().unwrap_or_default();
    let args: Vec<Vec<u8>> = args.collect();
    let none = Options::default();
    let first = Say::new(&none);
    let role = if args.first().is_some_and(|arg| arg == b"--server") { "server" } else { "client" };
    let mut options = match Options::read(args.iter().cloned()) {
        Ok(options) if options.daemon => return ExitCode::from(serve::main(args)),
        Ok(options) => options,
        Err(quit) => {
            first.end(role, &quit);
            return ExitCode::from(quit.code);
        }
    };
    if options.help || options.version > 0 {
        let text = if options.help { format!("{}\n{HELP}", version(1)) } else { version(options.version) };
        first.show(text.as_bytes());
        first.flush();
        return ExitCode::SUCCESS;
    }
    options.words.insert(0, ("", vec![program]));
    modes::umask();
    for number in [signal::SIGINT, signal::SIGTERM, signal::SIGHUP] {
        // One that is ignored stays so, as under nohup.
        let mut old = Sigaction::default();
        let _ = signal::sigaction(number, None, Some(&mut old));
        if old.handler != signal::SIG_IGN {
            let _ = signal::sigaction(number, Some(&Sigaction::counted()), None);
        }
    }
    for number in report::ASKING {
        let action = if options.server { Sigaction::ignore() } else { Sigaction { flags: signal::SA_RESTART, ..Sigaction::counted() } };
        let _ = signal::sigaction(*number, Some(&action), None);
    }
    ExitCode::from(if options.server { server(options) } else { client(options) })
}

/// The standard streams as files of their own.
fn streams() -> io::Result<(To, From)> {
    let to = io::stdout().as_fd().try_clone_to_owned()?;
    let from = io::stdin().as_fd().try_clone_to_owned()?;
    Ok((To::File(File::from(to)), From::File(File::from(from))))
}
fn server(o: Options) -> u8 {
    let (to, from) = match streams() {
        Ok(streams) => streams,
        Err(_) => return 14,
    };
    let stop = Stop::at(o.until);
    serve(o, to, from, stop, false)
}
/// The end of a run: tell the other side of an error, and end the stream. FROM is given if the run failed. The
/// other side may still write then, and it reads nothing until that is taken.
fn close(out: &Out, from: Option<&mut In>, protocol: i32, code: u8) {
    if code != 0 && protocol >= 31 && out.framed() {
        out.message(bu_rsync::frame::kind::EXIT, &i32::from(code).to_le_bytes());
    }
    if out.at_once() {
        out.say_at_once();
        return out.end();
    }
    let told = AtomicBool::new(false);
    let tell = || {
        let _ = out.send();
        out.end();
        told.store(true, Relaxed);
    };
    match from {
        None => tell(),
        Some(from) => std::thread::scope(|scope| {
            scope.spawn(tell);
            from.swallow(|| told.load(Relaxed));
        }),
    }
}

/// The side that a client started. A LOCAL one is a thread of the client's process.
fn serve(mut o: Options, to: To, from: From, stop: Stop, local: bool) -> u8 {
    o.local = local;
    let say = Arc::new(Say::new(&o));
    let out = Out::new(to, o.timeout, o.bwlimit, stop.clone());
    let role = if o.sender { "sender" } else { "Receiver" };
    let mut from = In::new(from, o.timeout, stop.clone(), say.clone(), role);
    let mut protocol = 0;
    let result = talk(o, None, &out, &mut from, &say, &stop, &mut protocol);
    end(result, role, &out, &mut from, &say, protocol, local)
}
/// The end of a server, with its status.
fn end(result: Result<(), Quit>, role: &str, out: &Out, from: &mut In, say: &Say, protocol: i32, local: bool) -> u8 {
    let failed = result.as_ref().is_err_and(|quit| quit.place != link::LOST);
    let code = match result {
        Ok(()) => {
            let code = say.status();
            if say.lost_names.load(Relaxed) && protocol >= 30 {
                say.end("generator", &Quit::new(code, "main.c(1273)"));
            }
            code
        }
        Err(quit) => {
            let quit = link::cause(quit);
            // What a signal ends in a thread, its process says.
            if !(local && link::signal().is_some()) {
                say.end(role, &quit);
            }
            quit.code
        }
    };
    say.flush();
    close(out, Some(from).filter(|_| failed), protocol, code);
    code
}
/// What a daemon and its client know of each other ahead of the conversation.
struct Known {
    /// The version of the client.
    version: i32,
    /// After how many seconds without a word the daemon ends.
    patience: u64,
    /// Why there will be no copy, which the client hears once it understands it.
    trouble: Option<Quit>,
}
fn talk(mut o: Options, known: Option<Known>, out: &Out, from: &mut In, say: &Arc<Say>, stop: &Stop, protocol: &mut i32) -> Result<(), Quit> {
    if known.is_none() && o.secluded == Some(true) {
        o = begin::secluded(from, &o.first)?;
    }
    let ready = begin::convert(&mut o);
    let role = if o.secluded == Some(true) { "server" } else if o.sender { "sender" } else { "Receiver" };
    begin::tell_charset(&o, role, say);
    let ready = ready.and_then(|()| begin::check(&o));
    let (theirs, patience, trouble) = known.map_or((None, 0, None), |known| (Some(known.version), known.patience, known.trouble));
    let ready = trouble.map_or(ready, Err);
    if theirs.is_none() {
        ready.clone()?;
    }
    if let Some(name) = &o.log_file {
        say.log_to(name);
    }
    ids::copy_as(&o, role)?;
    let pull = o.sender;
    from.flushes(Some(out.clone()));
    let a = begin::agree(&o, None, pull, theirs, out, from)?;
    *protocol = a.protocol;
    // The client has the data, and this side is only asked.
    o.dry |= o.only_batch && !pull;
    say.connect(out.clone(), o.convert, a.protocol);
    if !pull {
        tell!(o, say, RECV 1, "server_recv(2) starting pid={}", std::process::id());
    }
    ready?;
    if patience > 0 && a.protocol >= 31 {
        out.message(bu_rsync::frame::kind::TIMEOUT, &u32::try_from(patience).unwrap_or(u32::MAX).to_le_bytes());
    }
    begin::rules(&a, &mut o.rules, false, out, from)?;
    if o.from0 {
        o.rules.end_with_nul();
    }
    if o.cvs && pull {
        o.rules.add_cvs(false)?;
    }
    let mut paths = o.paths.clone();
    if paths.first().is_some_and(|path| path == b".") {
        paths.remove(0);
    }
    if pull {
        let names = match &o.files_from {
            None => None,
            Some(_) if begin::names_cross(&o, true, true) => Some(begin::hear_names(&a, begin::named(&o), from)?),
            Some(Names::Here(name) | Names::There(_, name)) => Some(begin::names(&begin::listing(name)?, o.from0, false)),
        };
        let paths = begin::expand(&o, paths);
        let mut report = say.has_log().then(|| Report::of_server(&o, &a, true));
        send::run(&o, &a, out, from, say, report.as_mut(), &paths, names)?;
        if let Some(mut report) = report {
            (report.stats.written, report.stats.read) = (out.wrote(), from.read());
            report.log_end(say);
        }
        return Ok(());
    }
    if let Some(Names::Here(name)) = &o.files_from {
        begin::tell_names(&a, &begin::names(&begin::listing(name)?, o.from0, true), begin::named(&o), out);
    }
    let dest = begin::expand(&o, paths).into_iter().next().unwrap_or_else(|| b".".to_vec());
    let report = say.has_log().then(|| Report::of_server(&o, &a, false));
    if let Some(mut report) = generate::run(&o, &a, out, from, say, report, &dest, None, stop)? {
        (report.stats.written, report.stats.read) = (out.wrote(), from.read());
        report.log_end(say);
    }
    Ok(())
}

/// The side that the user started.
fn client(mut o: Options) -> u8 {
    let say = Arc::new(Say::new(&o));
    if let Some(name) = &o.log_file {
        say.log_to(name);
    }
    let mut role = "client";
    let mut code = 0;
    let result = begin(&mut o, &say, &mut role, &mut code);
    let quit = match result {
        Err(quit) => link::cause(quit),
        Ok(()) => {
            code = worse(say.status(), code);
            Quit::new(code, if role == "sender" { "main.c(1394)" } else { "main.c(1956)" })
        }
    };
    let (file, line) = quit.place.trim_end_matches(')').split_once('(').unwrap_or((quit.place, "0"));
    let shown = if quit.role.is_empty() { role } else { quit.role };
    tell!(o, say, EXIT 2, "[{shown}] _exit_cleanup(code={}, file={file}, line={line}): entered", quit.code);
    say.end(role, &quit);
    tell!(o, say, EXIT 1, "[{shown}] _exit_cleanup(code={0}, file={file}, line={line}): about to call exit({0})", quit.code);
    say.flush();
    quit.code
}
fn begin(o: &mut Options, say: &Arc<Say>, role: &mut &'static str, code: &mut u8) -> Result<(), Quit> {
    begin::check(o)?;
    let mut paths = std::mem::take(&mut o.paths);
    if paths.is_empty() {
        let text = format!("{}\n{HELP}", version(1));
        bu_sys::eprint!("{text}");
        return Err(Quit::usage("", "main.c(1886)"));
    }
    if paths.len() == 1 && o.files_from.is_some() {
        bu_sys::eprint!("{}\n{HELP}", version(1));
        return Err(Quit::usage("", "main.c(1886)"));
    }
    if o.read_batch.is_some() {
        let dest = if paths.len() == 1 { paths.pop() } else { None };
        return reads(o, say, dest, role);
    }
    if paths.len() == 1 && !o.list_only {
        (o.list_only, o.no_dest) = (true, true);
    }
    if o.list_only && !o.recursive && o.dirs.is_none() {
        o.dirs = Some(true);
    }
    // Listing needs no other place.
    let dest = if paths.len() > 1 { paths.pop() } else { None };
    let there = dest.as_ref().and_then(|dest| far::host(dest));
    let mut sources = Vec::new();
    for path in &paths {
        sources.push(far::host(path));
    }
    if sources.iter().chain([&there]).flatten().any(|place| place.port.is_none()) {
        // It is not shown, for there may be a password in it.
        return Err(Quit::usage("rsync: a URL has to be rsync://[USER@]HOST[:PORT]/[MODULE[/PATH]]", "main.c(1886)"));
    }
    let pull = sources[0].is_some();
    let first = |path: &Vec<u8>| far::host(path).map_or_else(|| path.clone(), |place| place.path);
    let shown = dest.as_ref().or(paths.first()).map(first).unwrap_or_default();
    let by_daemon = sources[0].as_ref().or(there.as_ref()).is_some_and(|place| place.daemon);
    begin::convert(o).map_err(|quit| quit.of(if pull { "Receiver" } else { "sender" }))?;
    for (given, option, what, place) in [
        (o.password_file.is_some() && !by_daemon, "password-file", "accessing", "main.c(1602)"),
        (o.contimeout > 0 && !(by_daemon && o.rsh.is_none()), "contimeout", "connecting to", "main.c(1608)"),
    ] {
        if given {
            let text = format!("The --{option} option may only be used when {what} an rsync daemon.");
            return Err(Quit::usage(text, place).of(if pull { "Receiver" } else { "sender" }));
        }
    }
    match (&o.files_from, sources[0].as_ref().or(there.as_ref())) {
        // It is read once, for it can be a pipe.
        (Some(Names::Here(name)), _) if name != b"-" => o.listing = Some(begin::listing(name)?.into()),
        (Some(Names::There(..)), None) => {
            return Err(Quit::usage("--files-from cannot be remote when the transfer is local", "main.c(1510)").of("sender"));
        }
        (Some(Names::There(host, _)), Some(place)) if !host.is_empty() && *host != place.host => {
            return Err(Quit::usage("--files-from hostname is not the same as the transfer hostname", if pull { "main.c(1479)" } else { "main.c(1503)" }).of(if pull { "Receiver" } else { "sender" }));
        }
        _ => {}
    }
    if pull && there.is_some() {
        return Err(Quit::usage("The source and destination cannot both be remote.", "main.c(1471)").of("Receiver"));
    }
    if let (Some(Names::Here(name)), None) = (&o.files_from, &o.listing) {
        o.listing = Some(begin::listing(name)?.into());
    }
    if pull {
        let first = sources[0].clone().unwrap_or(far::Place { host: Vec::new(), path: Vec::new(), daemon: false, port: Some(0) });
        let mut names = Vec::new();
        let module = |place: &far::Place| place.path.split(|b| *b == b'/').next().map(<[u8]>::to_vec);
        let port = |place: &far::Place| place.port.filter(|port| *port > 0).unwrap_or(if o.port > 0 { o.port } else { daemon::PORT });
        for (source, path) in std::iter::zip(sources, &paths) {
            let differs = |what: &str, place| Err(Quit::usage(format!("All source args must {what}."), place).of("Receiver"));
            match source {
                Some(place) if !place.host.is_empty() && place.host != first.host => return differs("come from the same machine", "main.c(1575)"),
                // One connection leads to one module, whose folder the other's name would be looked for in.
                Some(place) if first.daemon && place.daemon && module(&place) != module(&first) => return differs("be of the same module", "main.c(1575)"),
                Some(place) if place.daemon != first.daemon => return differs("use the same hostspec format", "main.c(1582)"),
                Some(place) if !place.host.is_empty() && port(&place) != port(&first) => return differs("use the same port number", "main.c(1582)"),
                Some(place) => names.push(place.path),
                None => {
                    let text = format!("Unexpected local arg: {}\nIf arg is a remote file/dir, prefix it with a colon (:).", Shown(path));
                    return Err(Quit::usage(text, "main.c(1571)").of("Receiver"));
                }
            }
        }
        *role = "Receiver";
        let dest = dest.unwrap_or_else(|| b".".to_vec());
        return pulls(o, say, &first, names, &dest, &shown, code, role);
    }
    if let Some(at) = sources.iter().position(Option::is_some) {
        let text = format!("Unexpected remote arg: {}", Shown(&paths[at]));
        return Err(Quit::usage(text, "main.c(1555)").of("sender"));
    }
    *role = "sender";
    if paths.iter().any(Vec::is_empty) {
        return Err(Quit::usage("Empty source arg specified.", "main.c(1551)"));
    }
    if o.files_from.is_some() && paths.len() != 1 {
        return Err(Quit::usage("", "main.c(1886)"));
    }
    pushes(o, say, there, paths, dest, &shown, code)
}

/// How long the shell may go on after an error on this side.
const PATIENCE: Duration = Duration::from_millis(400);
/// The status of the original for a shell that a signal has ended.
const SIGNALED: u8 = 16;
/// The status that says more of this side's OWN one and of the OTHER one.
fn worse(own: u8, other: u8) -> u8 {
    match (own, other) {
        (0, code) | (code, 0) => code,
        (_, 25) => 25,
        (own, other) => own.min(other),
    }
}
/// What a client does once both sides can hear each other. All that the other one says is read, up to its CODE.
fn close_client(result: Result<(), Quit>, out: &Out, from: &mut In, protocol: i32, code: &mut u8) -> Result<(), Quit> {
    let status = result.as_ref().err().map_or(0, |quit| if quit.told { 0 } else { quit.code });
    let failed = result.as_ref().is_err_and(|quit| quit.place != link::LOST);
    close(out, Some(&mut *from).filter(|_| failed), protocol, status);
    match result {
        Ok(()) => match from.drain() {
            Some(quit) if !quit.told => return Err(quit),
            quit => *code = quit.map_or(0, |quit| quit.code),
        },
        // What the other side said before it went away is still on its way.
        Err(quit) if quit.place == link::LOST => {
            from.flushes(None);
            return Err(from.drain().unwrap_or(quit));
        }
        Err(quit) => return Err(quit),
    }
    Ok(())
}
/// The exit status of the program at the other end. If the connection was lost, it says why.
fn wait(child: Option<std::process::Child>, mut result: Result<(), Quit>, code: &mut u8) -> Result<(), Quit> {
    let Some(mut child) = child else { return result };
    let mut until = None;
    let mut nap = Duration::from_micros(200);
    let status = loop {
        if until.is_none() {
            if let Some(quit) = link::interrupted() {
                result = Err(quit);
            }
            // It ends when it sees that nobody listens. One that does not see it, as over a dead network, is ended as the
            // original does it.
            until = result.as_ref().is_err_and(|quit| quit.place != link::LOST).then(|| Instant::now() + PATIENCE);
        }
        match child.try_wait() {
            Ok(None) if until.is_some_and(|until| Instant::now() >= until) => {
                let _ = signal::kill(child.id().cast_signed(), signal::SIGUSR1);
                return result;
            }
            Ok(None) => std::thread::sleep(nap),
            status => break status.ok().flatten(),
        }
        nap = (nap * 2).min(PATIENCE / 40);
    };
    // One that a signal has ended has no status of its own.
    let other = status.and_then(|status| status.code()).map_or(SIGNALED, |code| u8::try_from(code).unwrap_or(SIGNALED));
    match result {
        Err(mut quit) if quit.code == 12 && !quit.told && other > 12 => {
            quit.code = other;
            Err(quit)
        }
        Err(quit) => Err(quit),
        Ok(()) => {
            *code = worse(*code, other);
            Ok(())
        }
    }
}
/// Copy with a batch in the place of a sender.
fn reads(o: &mut Options, say: &Arc<Say>, dest: Option<Vec<u8>>, role: &mut &'static str) -> Result<(), Quit> {
    *role = "Receiver";
    let Some(dest) = dest else {
        return Err(Quit::usage("rsync: --read-batch takes one path, the destination", "main.c(1886)").of("client"));
    };
    if far::host(&dest).is_some() {
        return Err(Quit::usage("remote destination is not allowed with --read-batch", "main.c(1524)"));
    }
    begin::convert(o)?;
    begin::tell_charset(o, "Receiver", say);
    let file = batch::find(o.read_batch.as_deref().unwrap_or_default())?;
    begin::own_rules(o)?;
    let stop = Stop::at(o.until);
    // Nobody hears what this side says.
    let out = Out::new(To::Nobody, 0, None, stop.clone());
    let mut from = In::new(From::File(file), o.timeout, stop.clone(), say.clone(), "Receiver");
    o.over = o.inplace;
    let a = batch::agree(o, say, &mut from)?;
    ids::copy_as(o, "Receiver")?;
    if o.cvs {
        o.rules.add_cvs(true)?;
        o.rules.settle(a.protocol);
    }
    take(o, &a, &out, &mut from, say, &dest, None, &stop, role)
}
/// The client is the receiver, and what the other side has comes to DEST.
#[allow(clippy::too_many_arguments)]
fn take(
    o: &mut Options, a: &Agreed, out: &Out, from: &mut In, say: &Arc<Say>, dest: &[u8], asked: Option<Asked>, stop: &Stop,
    role: &mut &'static str,
) -> Result<(), Quit> {
    let mut report = Report::new(o, false, true, say.has_log());
    report.agreed(a.protocol);
    report.sums_are(a.sum);
    *role = "generator";
    o.trim();
    o.dry |= o.only_batch;
    let report = generate::run(o, a, out, from, say, Some(report), dest, asked, stop)?;
    if let Some(mut report) = report {
        if report.stats.files.all() == 0 {
            *role = "Receiver";
        }
        report.end(say, o, a.protocol);
    }
    Ok(())
}
#[allow(clippy::too_many_arguments)]
fn pushes(
    o: &mut Options, say: &Arc<Say>, there: Option<far::Place>, paths: Vec<Vec<u8>>, dest: Option<Vec<u8>>, shown: &[u8],
    code: &mut u8,
) -> Result<(), Quit> {
    if o.cvs {
        o.rules.add_cvs(false)?;
    }
    begin::own_rules(o)?;
    ids::who(o, "sender")?;
    let mut batch = batch::create(o, shown)?;
    let stop = Stop::at(o.until);
    let local = there.is_none();
    let dest = match (&there, dest) {
        (Some(place), _) => place.path.clone(),
        (None, Some(dest)) if dest.is_empty() && o.old_args > 0 => b".".to_vec(),
        (None, Some(dest)) if dest.is_empty() => {
            return Err(Quit::usage("Empty destination arg specified (use \".\" or see --old-args).", "main.c(685)"));
        }
        (None, dest) => dest.unwrap_or_else(|| b".".to_vec()),
    };
    let mut child = None;
    let mut thread = None;
    let mut secluded = None;
    let mut way = None;
    let (to, from) = match &there {
        Some(place) if place.daemon => {
            let (found, to, from) = daemon::reach(o, place, "sender", say)?;
            way = Some((place, found));
            (to, from)
        }
        Some(place) => {
            let raw = |path: bool| o.secluded == Some(true) || o.old_args > u8::from(!path);
            let quote = |text: &[u8], path: bool| if raw(path) { text.to_vec() } else { far::quote(text, path) };
            let args = far::arguments(o, false, std::slice::from_ref(&dest), quote);
            let (running, to, from) = far::start(o, place, &args, "sender", say)?;
            child = Some(running);
            secluded = (o.secluded == Some(true)).then_some(args.rest);
            (to, from)
        }
        None => {
            begin::tell_charset(o, "sender", say);
            let args = far::arguments(o, false, std::slice::from_ref(&dest), |text, _| text.to_vec());
            let args = args.first.into_iter().chain(args.rest);
            let mut other = Options::read(args)?;
            other.fake_super |= o.fake_super && other.super_user.is_none();
            other.super_user = other.super_user.or(o.super_user.filter(|yes| !yes && !other.fake_super));
            other.whole = Some(o.whole.unwrap_or(o.write_batch.is_none()));
            (other.human, other.eight_bit, other.secluded) = (o.human, o.eight_bit, None);
            (other.munge_links, other.batched) = (false, o.write_batch.is_some());
            // --progress brings names, but not beside -i.
            let info = if o.itemize > 0 { o.info.with_names(other.info) } else { o.info };
            other.debug = o.debug;
            (other.info, other.list_only, other.perms, other.no_implied) = (info, o.list_only, o.perms, o.no_implied);
            // The last part of the path is as the user wrote it.
            if let Some(last) = other.paths.last_mut() {
                last.clone_from(&dest);
            }
            // It holds for all of this process, so it comes ahead of the other thread.
            ids::copy_as(o, "sender")?;
            let ((to, take), (give, from)) = (link::queue(), link::queue());
            let stop = stop.other();
            thread = Some(std::thread::spawn(move || serve(other, give, take, stop, true)));
            (to, from)
        }
    };
    let out = Out::new(to, o.timeout, o.bwlimit, stop.clone());
    let mut from = In::new(from, o.timeout, stop.clone(), say.clone(), "sender");
    from.daemon = way.is_some();
    from.flushes(Some(out.clone()));
    let mut protocol = 0;
    let result = (|| {
        let mut theirs = None;
        if let Some((place, way)) = &mut way {
            let Some((version, rest)) = daemon::greet(o, place, false, &[dest], way, &out, &mut from, "sender", say)? else {
                return Ok(());
            };
            (theirs, secluded) = (Some(version), (o.secluded == Some(true)).then_some(rest));
        }
        if there.is_some() {
            ids::copy_as(o, "sender")?;
        }
        push(o, say, &out, &mut from, secluded, &paths, local, theirs, batch.take(), &mut protocol)
    })();
    let child = child.or_else(|| way.and_then(|(_, way)| way.child));
    let result = close_client(result, &out, &mut from, protocol, code);
    if let Some(thread) = thread {
        if result.is_err() {
            stop.set();
        }
        drop(from);
        *code = worse(*code, thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)));
        return result.map_err(|mut quit| {
            if quit.code == 12 && *code != 0 && protocol != 0 {
                quit.code = *code;
            }
            quit
        });
    }
    drop(from);
    if let Some(child) = &child {
        tell!(o, say, EXIT 2, "client_run waiting on {}", child.id());
    }
    wait(child, result, code)
}
#[allow(clippy::too_many_arguments)]
fn push(
    o: &mut Options, say: &Arc<Say>, out: &Out, from: &mut In, secluded: Option<Vec<Vec<u8>>>, paths: &[Vec<u8>], local: bool,
    theirs: Option<i32>, batch: Option<batch::Empty<'_>>, protocol: &mut i32,
) -> Result<(), Quit> {
    if let Some(args) = secluded {
        begin::seclude(out, args, o.convert);
    }
    let a = begin::agree(o, Some(say), false, theirs, out, from)?;
    *protocol = a.protocol;
    let record = batch.map(|batch| batch.start(o, &a)).transpose()?;
    begin::rules(&a, &mut o.rules, true, out, from)?;
    let names = match &o.files_from {
        None => None,
        Some(Names::Here(_)) => Some(begin::names(o.listing.as_deref().unwrap_or_default(), o.from0, false)),
        Some(Names::There(..)) => Some(begin::hear_names(&a, begin::named(o), from)?),
    };
    let mut report = Report::new(o, true, !local, say.has_log());
    report.agreed(a.protocol);
    report.sums_are(a.sum);
    out.record(record);
    send::run(o, &a, out, from, say, Some(&mut report), paths, names)?;
    out.end_record()?;
    report.end(say, o, a.protocol);
    Ok(())
}
#[allow(clippy::too_many_arguments)]
fn pulls(
    o: &mut Options, say: &Arc<Say>, place: &far::Place, names: Vec<Vec<u8>>, dest: &[u8], shown: &[u8], code: &mut u8,
    role: &mut &'static str,
) -> Result<(), Quit> {
    begin::own_rules(o)?;
    ids::who(o, "Receiver")?;
    let mut batch = batch::create(o, shown)?;
    let stop = Stop::at(o.until);
    let raw = |path: bool| o.secluded == Some(true) || o.old_args > u8::from(!path);
    let quote = |text: &[u8], path: bool| if raw(path) { text.to_vec() } else { far::quote(text, path) };
    let mut secluded = Vec::new();
    let mut way = None;
    let mut child = None;
    let (to, from) = if place.daemon {
        let (found, to, from) = daemon::reach(o, place, "Receiver", say)?;
        way = Some(found);
        o.by_daemon = true;
        (to, from)
    } else {
        let args = far::arguments(o, true, &names, quote);
        let (running, to, from) = far::start(o, place, &args, "Receiver", say)?;
        (child, secluded) = (Some(running), args.rest);
        (to, from)
    };
    let out = Out::new(to, o.timeout, o.bwlimit, stop.clone());
    let mut from = In::new(from, o.timeout, stop.clone(), say.clone(), "Receiver");
    from.flushes(Some(out.clone()));
    from.daemon = way.is_some();
    let mut protocol = 0;
    let mut listed = false;
    let result = (|| {
        let mut theirs = None;
        if let Some(way) = &mut way {
            let Some((version, rest)) = daemon::greet(o, place, true, &names, way, &out, &mut from, "Receiver", say)? else {
                listed = true;
                return Ok(());
            };
            (theirs, secluded) = (Some(version), rest);
        }
        ids::copy_as(o, "Receiver")?;
        if o.secluded == Some(true) {
            begin::seclude(&out, std::mem::take(&mut secluded), o.convert);
        }
        let a = begin::agree(o, Some(say), true, theirs, &out, &mut from)?;
        protocol = a.protocol;
        let record = batch.take().map(|batch| batch.start(o, &a)).transpose()?;
        begin::rules(&a, &mut o.rules, true, &out, &mut from)?;
        if o.cvs {
            o.rules.add_cvs(true)?;
            o.rules.settle(a.protocol);
        }
        let listing = o.listing.take();
        if let Some(listing) = &listing {
            begin::tell_names(&a, &begin::names(listing, o.from0, true), begin::named(o), &out);
        }
        let listed = listing.map(|listing| begin::names(&listing, o.from0, false));
        // A daemon's list begins in the module, whose name is only in the path.
        let inside = |path: &[u8]| path.iter().position(|b| *b == b'/').map_or(Vec::new(), |at| path[at + 1..].to_vec());
        let names: Vec<_> = match place.path.split(|b| *b == b'/').next() {
            Some(module) if place.daemon && o.old_args > 0 => names.iter().flat_map(|path| daemon::apart(path, module)).map(inside).collect(),
            _ if place.daemon => names.iter().map(|path| inside(path)).collect(),
            _ => names,
        };
        let asked = Asked::new(o, &names, listed.as_deref(), !place.daemon);
        from.record = record;
        take(o, &a, &out, &mut from, say, dest, Some(asked), &stop, role)?;
        from.record.take().map_or(Ok(()), Record::end)
    })();
    let result = close_client(result, &out, &mut from, protocol, code);
    drop(from);
    // A list of modules is whole, whatever the status of a daemon at the end of a remote shell is.
    let own = *code;
    let child = child.or_else(|| way.and_then(|way| way.child));
    if let Some(child) = &child {
        tell!(o, say, RECV 1, "client_run2 waiting on {}", child.id());
    }
    let result = wait(child, result, code);
    if listed {
        *code = own;
    }
    result
}
