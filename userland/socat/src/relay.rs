//! The transfer: both ways at once until the data ends.
use super::{
    channel::{End, Input, Line, Reader, Writer},
    log::*,
    Context,
};
use bu_sys::{
    accounts::session::{wait_ready, Ready},
    signal::{sigaction, Sigaction, SIGCHLD},
};
use std::{
    fs::File,
    io::{self, Write},
    time::{Duration, Instant},
};

pub(super) struct Settings {
    pub dumps: [Option<File>; 2],
    pub idle: Option<Duration>,
    pub grace: Duration,
    pub text: bool,
    pub hex: bool,
    pub statistics: bool,
}

/// One direction. It holds at most one block, and reads the next only after
/// the last has gone out, so a slow reader holds its writer back.
struct Lane {
    reader: Reader,
    writer: Writer,
    held: Vec<u8>,
    sent: usize,
    ended: bool,
    /// An error ended the data, or TLS did not say that this was the end.
    cut: bool,
    /// A program that only takes data and has all of it, and the end of the
    /// time for its work.
    work: Option<(i32, Instant)>,
    /// The program that only takes data has ended before the data.
    gone: bool,
    /// Do not read a file again before this.
    rest: Option<Instant>,
    packets: u64,
    bytes: u64,
}
impl Lane {
    fn pending(&self) -> bool {
        self.sent < self.held.len() || self.writer.is_waiting()
    }
    /// Whether the data ended in an ordinary way and all of it was handed on, so that a peer behind
    /// TLS may hear that this was all. A transfer that went WELL can end by a limit of time, too,
    /// which is what the user asked for.
    fn is_whole(&self, well: bool) -> bool {
        !self.cut && !self.pending() && (self.ended || well)
    }
}

/// What -v and -x show of a block.
fn dump(block: &[u8], text: bool, hex: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let plain = |b: u8, out: &mut Vec<u8>| match b {
        b'\t' | b' '..=b'~' => out.push(b),
        _ => out.push(b'.'),
    };
    match (text, hex) {
        (true, false) => {
            for &b in block {
                match b {
                    b'\n' => out.push(b),
                    b'\r' => out.extend(b"\\r"),
                    b'\\' => out.extend(b"\\\\"),
                    b => plain(b, &mut out),
                }
            }
        }
        (false, true) => {
            for b in block {
                out.extend(format!(" {b:02x}").bytes());
            }
            out.push(b'\n');
        }
        (true, true) => {
            let mut rest = block;
            while !rest.is_empty() {
                // A line of the dump ends with a line of the text.
                let most = rest.len().min(16);
                let end = rest[..most].iter().position(|&b| b == b'\n');
                let (line, after) = rest.split_at(end.map_or(most, |at| at + 1));
                let codes: String = line.iter().map(|b| format!(" {b:02x}")).collect();
                out.extend(format!("{codes:<48}  ").bytes());
                for &b in line {
                    match b {
                        b' '..=b'~' => out.push(b),
                        _ => out.push(b'.'),
                    }
                }
                out.push(b'\n');
                rest = after;
            }
            out.extend(b"--\n");
        }
        (false, false) => {}
    }
    out
}

fn statistics(ctx: &mut Context, lanes: &[Option<Lane>; 2]) {
    for (lane, way) in lanes.iter().zip(["left to right", "right to left"]) {
        let (packets, bytes) = lane.as_ref().map_or((0, 0), |l| (l.packets, l.bytes));
        ctx.log.always(
            Info,
            format!("STATISTICS: {way}: {packets} packets(s), {bytes} byte(s)"),
        );
    }
}

pub(super) fn transfer(
    ctx: &mut Context,
    settings: &mut Settings,
    left: End,
    right: End,
) -> Result<()> {
    let lane = |reader: Option<Reader>, writer: Option<Writer>| {
        Some(Lane {
            reader: reader?,
            writer: writer?,
            held: Vec::new(),
            sent: 0,
            ended: false,
            cut: false,
            work: None,
            gone: false,
            rest: None,
            packets: 0,
            bytes: 0,
        })
    };
    let keep = (left.keep, right.keep);
    let mut lanes = [
        lane(left.reader, right.writer),
        lane(right.reader, left.writer),
    ];
    if settings.idle.is_none() && lanes.iter().flatten().count() == 1 {
        // Nothing else has to go on while a write waits.
        for lane in lanes.iter_mut().flatten() {
            lane.writer.chunk = None;
        }
    }
    ctx.guard()?;
    // The end of a program ends the wait for data.
    sigaction(SIGCHLD, Some(&Sigaction::counted()), None)?;
    ctx.log.settle();
    let mut result = run(ctx, settings, &mut lanes);
    if settings.statistics {
        statistics(ctx, &lanes);
    }
    // A program whose output has ended is about to end.
    let end = Instant::now() + settings.grace;
    while result.is_ok()
        && lanes.iter().flatten().all(|l| l.ended)
        && !ctx.programs.settled(&mut ctx.log)
        && Instant::now() < end
    {
        std::thread::sleep(POLL);
        result = ctx.check();
    }
    ctx.programs.stop_all(&mut ctx.log);
    // What goes out decides how a connection ends, and only on one that is just read, what comes in.
    let whole = |lane: &Lane| lane.is_whole(result.is_ok());
    for lane in lanes.iter().flatten() {
        if let Some(way) = &lane.writer.way {
            way.leave(whole(lane));
        }
    }
    for lane in lanes.iter().flatten() {
        lane.reader.way.leave(whole(lane));
        if result.is_ok() {
            lane.writer.hang_up();
        }
    }
    for lane in lanes.iter().flatten() {
        lane.writer.way.iter().chain([&lane.reader.way]).for_each(|way| way.linger());
    }
    result?;
    // A signal can have cut that short.
    ctx.check()?;
    let cut = lanes.iter().flatten().any(|l| l.cut);
    // Only now, for a program at a closed terminal would report an error.
    drop((lanes, keep));
    if ctx.programs.failed || cut {
        return Err(Failure {
            text: Vec::new(),
            status: 1,
        });
    }
    Ok(())
}

/// How often to look whether a program has ended.
const POLL: Duration = Duration::from_millis(5);
/// How long a program that only takes the data has after its end, whatever -t
/// says. The original stops it then too.
const WORK: Duration = Duration::from_secs(1);

fn run(ctx: &mut Context, settings: &mut Settings, lanes: &mut [Option<Lane>; 2]) -> Result<()> {
    let mut buf = vec![0; ctx.block];
    let mut last = Instant::now();
    let mut asked = ctx.asked();
    let mut has_yielded = false;
    loop {
        ctx.check()?;
        if ctx.asked() != asked {
            asked = ctx.asked();
            statistics(ctx, lanes);
        }
        let now = Instant::now();
        let mut works = false;
        for lane in lanes.iter_mut().flatten() {
            if let Some((id, end)) = lane.work {
                if ctx.programs.ended(&mut ctx.log, id) {
                    lane.work = None;
                } else if now >= end {
                    ctx.programs.stop(id);
                    lane.work = None;
                }
                works |= lane.work.is_some();
            } else if let Some(id) = lane.writer.program.filter(|_| !lane.ended && !lane.gone) {
                if ctx.programs.ended(&mut ctx.log, id) {
                    // Something that it started may still read the data, so
                    // the lane stays open for as long as -t says.
                    lane.gone = true;
                    last = now;
                }
            }
        }
        let open = |lane: &Lane| !lane.ended || lane.pending();
        if !works && !lanes.iter().flatten().any(open) {
            return Ok(());
        }
        let held = lanes.iter().flatten().any(Lane::pending);
        let ended = lanes.iter().flatten().any(|l| l.ended || l.gone);
        let quiet = now - last;
        let mut wait = Duration::from_secs(1);
        if works {
            // The time of the other direction starts after this.
            last = now;
            wait = POLL;
        }
        // Data that is still on its way out is not cut off by -t.
        if ended && !held && !works {
            if quiet >= settings.grace {
                return Ok(());
            }
            wait = wait.min(settings.grace - quiet);
        }
        if let Some(limit) = settings.idle.filter(|_| !works) {
            if quiet >= limit {
                ctx.log.say(Notice, "inactivity timeout triggered");
                return Ok(());
            }
            wait = wait.min(limit - quiet);
        }
        let mut fds = Vec::with_capacity(2);
        let mut ready = [false; 2];
        let mut places = [None; 2];
        // Where a peer may still need something, and nobody reads what it says.
        let mut calls = [None; 2];
        for (at, lane) in lanes.iter().enumerate() {
            let Some(lane) = lane else { continue };
            let other = lanes[1 - at].as_ref();
            let alone = !other.is_some_and(|l| !l.ended && lane.writer.is_read_by(&l.reader));
            if let (Some(step), Some(way)) = (lane.writer.tend(alone), &lane.writer.way) {
                wait = wait.min(step);
                if alone {
                    calls[at] = Some(fds.len());
                    fds.push(Ready::new(way.fd(), true, false));
                }
            }
        }
        for (at, lane) in lanes.iter().enumerate() {
            let Some(lane) = lane.as_ref().filter(|l| open(l)) else {
                continue;
            };
            if let Some(left) = lane.reader.look().filter(|_| !lane.pending()) {
                wait = wait.min(left);
            }
            if lane.pending() {
                let Some(way) = &lane.writer.way else {
                    continue;
                };
                places[at] = Some(fds.len());
                fds.push(Ready::new(way.fd(), false, true));
            } else if lane.reader.listens() && lanes[1 - at].as_ref().is_some_and(Lane::pending) {
                // What waits to be shown can be the prompt for a secret.
            } else if lane.reader.ready() {
                ready[at] = true;
            } else if let Some(rest) = lane.rest.filter(|&rest| rest > now) {
                wait = wait.min(rest - now);
            } else {
                places[at] = Some(fds.len());
                fds.push(Ready::new(lane.reader.way.fd(), true, false));
            }
        }
        if ready.contains(&true) {
            wait = Duration::ZERO;
        }
        match wait_ready(&mut fds, Some(wait)) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result.map_err(|e| fail(format!("poll(): {}", bu_inet::reason(&e))))?,
        };
        for (ready, place) in ready.iter_mut().zip(places) {
            *ready |= place.is_some_and(|at| fds[at].ready);
        }
        let calls = calls.map(|place| place.is_some_and(|at: usize| fds[at].ready));
        drop(fds);
        for at in 0..2 {
            if let (true, Some(lane)) = (calls[at], &lanes[at]) {
                let failed = |e| fail(format!("read({}): {}", number(&lane.writer), bu_inet::reason(&e)));
                lane.writer.attend().map_err(failed)?;
            }
            if ready == [true; 2] && lanes[at].as_ref().is_some_and(|l| l.reader.listens()) {
                // The other side says something first, but keeps nobody from typing.
                has_yielded = !has_yielded;
                ready[if has_yielded { at } else { 1 - at }] = false;
            }
        }
        for at in 0..2 {
            if let Some(lane) = lanes[at].as_ref().filter(|l| ready[at] && l.reader.listens()) {
                let other = lanes[1 - at].as_ref();
                let other = other.filter(|l| !l.ended && !l.pending() && l.rest.is_none());
                lane.reader.watch(other.map(|l| &l.reader));
            }
            let Some(lane) = lanes[at].as_mut().filter(|_| ready[at]) else {
                continue;
            };
            if !lane.pending() {
                if !take(ctx, settings, lane, at, &mut buf)? {
                    continue;
                }
                last = Instant::now();
                if lane.pending() && lane.writer.chunk.is_some() {
                    // A write without room would hold up the other way.
                    continue;
                }
            }
            if lane.pending() {
                match lane.writer.write(&lane.held[lane.sent..]) {
                    Ok(n) => {
                        lane.sent += n;
                        last = Instant::now();
                    }
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                        ) => {}
                    Err(e) => {
                        return Err(fail(format!(
                            "write({}, {}): {}",
                            number(&lane.writer),
                            lane.held.len(),
                            bu_inet::reason(&e)
                        )))
                    }
                }
            }
            if lane.ended && !lane.pending() {
                let whole = lane.is_whole(true);
                lane.writer.finish(whole);
                lane.work = lane.writer.program.map(|id| (id, Instant::now() + WORK));
            }
        }
    }
}
fn number(writer: &Writer) -> i32 {
    use std::os::fd::AsRawFd;
    writer.way.as_ref().map_or(-1, |w| w.fd().as_raw_fd())
}

/// Read the next block of a lane. Returns whether anything happened.
fn take(
    ctx: &mut Context,
    settings: &mut Settings,
    lane: &mut Lane,
    at: usize,
    buf: &mut [u8],
) -> Result<bool> {
    use std::os::fd::AsRawFd;
    let size = match lane.reader.read(buf) {
        Ok(Input::Data(size)) => size,
        Ok(Input::Nothing) => return Ok(false),
        Ok(Input::Refused(peer, option)) => {
            super::socket::refuse(ctx, &peer, option);
            return Ok(false);
        }
        Ok(Input::End) if lane.reader.follow && !lane.reader.ready() => {
            lane.rest = Some(Instant::now() + Duration::from_secs(1));
            return Ok(false);
        }
        Ok(Input::End) => {
            lane.ended = true;
            let fd = lane.reader.way.fd().as_raw_fd();
            ctx.log
                .say(Notice, format!("socket {} (fd {fd}) is at EOF", at + 1));
            return Ok(true);
        }
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
            ) =>
        {
            return Ok(false)
        }
        // Someone else may have cut the rest off. What came is written, and an answer can still
        // go out, but the transfer is no good one.
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
            (lane.ended, lane.cut) = (true, true);
            ctx.log.say(Error, bu_inet::reason(&e));
            return Ok(true);
        }
        Err(e) => {
            lane.cut = true;
            return Err(fail(format!(
                "read({}, {}): {}",
                lane.reader.way.fd().as_raw_fd(),
                buf.len(),
                bu_inet::reason(&e)
            )))
        }
    };
    lane.rest = None;
    if std::mem::take(&mut lane.reader.dropped) > 0 {
        let text = "readbytes ends inside of a message, and the rest of that is lost";
        ctx.log.say(Warning, text);
    }
    if let Some(file) = &mut settings.dumps[at] {
        file.write_all(&buf[..size])
            .map_err(|e| fail(format!("write(): {}", bu_inet::reason(&e))))?;
    }
    if lane.reader.line == lane.writer.line && lane.reader.line != Line::CrNl {
        lane.held.clear();
        lane.held.extend(&buf[..size]);
    } else {
        lane.held = lane.reader.line.convert(lane.writer.line, &buf[..size]);
    }
    lane.sent = 0;
    if settings.text || settings.hex {
        let mut out = ctx.log.heading(at, lane.held.len(), lane.bytes);
        out.extend(dump(&lane.held, settings.text, settings.hex));
        let _ = io::stderr().write_all(&out);
    }
    lane.packets += 1;
    lane.bytes += lane.held.len() as u64;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::dump;

    // What socat 1.8.0.3 shows for this block.
    #[test]
    fn dumps_show_text_and_codes() {
        let block = b"a\tb\0c\x7f\xe9\r\n\\d\nend";
        assert_eq!(dump(block, true, false), b"a\tb.c..\\r\n\\\\d\nend");
        assert_eq!(
            dump(block, false, true),
            b" 61 09 62 00 63 7f e9 0d 0a 5c 64 0a 65 6e 64\n"
        );
        let both = String::from_utf8(dump(block, true, true)).unwrap();
        let lines: Vec<&str> = both.lines().collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[1], format!("{:<48}  \\d.", " 5c 64 0a"));
        assert_eq!(lines[3], "--");
    }
}
