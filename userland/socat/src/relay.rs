//! The transfer: both ways at once until the data ends.
use super::{
    channel::{End, Input, Reader, Writer},
    log::*,
    Context,
};
use bu_sys::accounts::session::{wait_ready, Ready};
use std::{
    fs::File,
    io::{self, Write},
    time::{Duration, Instant},
};

pub(super) struct Settings {
    pub dumps: [Option<File>; 2],
    pub block: usize,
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
    /// Do not read a file again before this.
    rest: Option<Instant>,
    packets: u64,
    bytes: u64,
}
impl Lane {
    fn pending(&self) -> bool {
        self.sent < self.held.len()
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
            rest: None,
            packets: 0,
            bytes: 0,
        })
    };
    let programs: Vec<_> = left.programs.into_iter().chain(right.programs).collect();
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
    ctx.log.settle();
    let result = run(ctx, settings, &mut lanes);
    if settings.statistics {
        statistics(ctx, &lanes);
    }
    result?;
    // A program whose output has ended is about to end. One that only takes
    // the data gets the time that an answer would have, and one that has not
    // finished its answer has had that time.
    let all = lanes.iter().flatten().all(|l| l.ended);
    let grace = if !all {
        Duration::ZERO
    } else if lanes.iter().flatten().count() == 1 {
        settings.grace
    } else {
        settings.grace.min(Duration::from_millis(200))
    };
    let mut result = Ok(());
    for program in programs {
        result = program.finish(ctx, grace, !all).and(result);
    }
    for lane in lanes.iter().flatten() {
        lane.writer.hang_up();
    }
    // Only now, for a program at a closed terminal would report an error.
    drop((lanes, keep));
    result
}

fn run(ctx: &mut Context, settings: &mut Settings, lanes: &mut [Option<Lane>; 2]) -> Result<()> {
    let mut buf = vec![0; settings.block];
    let mut last = Instant::now();
    let mut asked = ctx.asked();
    loop {
        ctx.check()?;
        if ctx.asked() != asked {
            asked = ctx.asked();
            statistics(ctx, lanes);
        }
        let open = |lane: &Lane| !lane.ended || lane.pending();
        if !lanes.iter().flatten().any(open) {
            return Ok(());
        }
        let now = Instant::now();
        let held = lanes.iter().flatten().any(Lane::pending);
        let ended = lanes.iter().flatten().any(|l| l.ended);
        let quiet = now - last;
        let mut wait = Duration::from_secs(1);
        // Data that is still on its way out is not cut off by -t.
        if ended && !held {
            if quiet >= settings.grace {
                return Ok(());
            }
            wait = wait.min(settings.grace - quiet);
        }
        if let Some(limit) = settings.idle {
            if quiet >= limit {
                ctx.log.say(Notice, "inactivity timeout triggered");
                return Ok(());
            }
            wait = wait.min(limit - quiet);
        }
        let mut fds = Vec::with_capacity(2);
        let mut ready = [false; 2];
        let mut places = [None; 2];
        for (at, lane) in lanes.iter().enumerate() {
            let Some(lane) = lane.as_ref().filter(|l| open(l)) else {
                continue;
            };
            if lane.pending() {
                let Some(way) = &lane.writer.way else {
                    continue;
                };
                places[at] = Some(fds.len());
                fds.push(Ready::new(way.fd(), false, true));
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
        drop(fds);
        for at in 0..2 {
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
                lane.writer.finish();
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
            super::socket::refuse(ctx, peer, option);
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
        Err(e) => {
            return Err(fail(format!(
                "read({}, {}): {}",
                lane.reader.way.fd().as_raw_fd(),
                buf.len(),
                bu_inet::reason(&e)
            )))
        }
    };
    lane.rest = None;
    if let Some(file) = &mut settings.dumps[at] {
        file.write_all(&buf[..size])
            .map_err(|e| fail(format!("write(): {}", bu_inet::reason(&e))))?;
    }
    lane.held = lane.reader.line.convert(lane.writer.line, &buf[..size]);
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
