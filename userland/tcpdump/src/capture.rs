//! Packets from an interface, as the system hands them over.
use crate::{
    bpf::{About, Insn, RET},
    dump,
    filter::{self, Filter, Setting},
    host::{self, Device, ANY},
    links,
    options::{Settings, Way},
    reason,
    savefile::{Header, Record},
    show::link_is_known,
    tell, Run, Sink, Stop, MAX_LENGTH, NAME,
};
use bu_sys::{
    capture::{Capture, Counts, Frame, Instruction, Wish},
    handlers::caught,
    signal::{sigaction, Sigaction, SIGHUP, SIGINT, SIGTERM, SIGUSR1, SIG_IGN},
};
use std::{
    io::{self, Write},
    time::{Duration, Instant},
};

/// The kernel's buffer, unless -B says otherwise.
const BUFFER: usize = 4 << 20;
/// How long to wait for a packet before looking at the clock.
const WAIT: Duration = Duration::from_secs(1);
/// The kind of a packet that this host sent.
const OUTGOING: u8 = 4;
/// Other systems than Linux have a key that asks a program how it is doing, and this signal.
const SIGINFO: i32 = 29;

/// The list of `-D`.
pub fn list() -> Run {
    let devices = host::devices().map_err(|e| reason(&e))?;
    let mut text = Vec::new();
    for (n, device) in devices.iter().enumerate() {
        text.extend(format!("{}.", n + 1).bytes());
        text.extend(&device.name);
        if device.name == ANY {
            text.extend(b" (Pseudo-device that captures on all interfaces)");
        }
        text.extend(format!(" {}\n", device.words()).bytes());
    }
    say(&text)
}
fn say(text: &[u8]) -> Run {
    bu_sys::Stdout
        .write_all(text)
        .map_err(|e| format!("Unable to write output: {}", reason(&e)).into())
}

/// The interface that is meant: by its name, by its number in the list, or the first of all.
fn choose(s: &Settings) -> Run<Device> {
    let devices = host::devices().map_err(|e| reason(&e))?;
    let Some(name) = &s.interface else {
        return devices
            .into_iter()
            .next()
            .ok_or_else(|| "no suitable device found".into());
    };
    let number = std::str::from_utf8(name).ok().filter(|t| {
        // No sign, as in the name of an interface.
        t.bytes().all(|b| b.is_ascii_digit())
    });
    if let Some(number) = number.and_then(|t| t.parse::<usize>().ok()) {
        let count = devices.len();
        let found = number.checked_sub(1).map(|n| devices.into_iter().nth(n));
        return match found {
            None => Err(format!("Invalid adapter index {number}").into()),
            Some(None) => {
                Err(format!("Invalid adapter index {number}: only {count} interfaces found").into())
            }
            Some(Some(device)) => Ok(device),
        };
    }
    let known = devices.into_iter().find(|device| device.name == *name);
    Ok(known.unwrap_or(Device {
        name: name.clone(),
        flags: 0,
        connected: None,
    }))
}

/// Why an interface cannot be opened. The system's own words follow in a line of their own.
fn refused(name: &str, error: &io::Error) -> String {
    let what = match error.raw_os_error() {
        _ if error.kind() == io::ErrorKind::PermissionDenied => {
            "You don't have permission to perform this capture on that device"
        }
        // ENXIO and ENODEV.
        Some(6 | 19) => "No such device exists",
        _ if error.kind() == io::ErrorKind::NotFound => "No such device exists",
        _ => return format!("{name}: {}", reason(error)),
    };
    format!("{name}: {what}\n({})", reason(error))
}

struct Open {
    device: Device,
    name: String,
    capture: Capture,
    /// The link type of the packets that are shown and written.
    link: u16,
    /// Packets come without the header of their link, and get the one that the type says.
    cooked: bool,
}

fn open(s: &Settings, device: Device) -> Run<Open> {
    let name = String::from_utf8_lossy(&device.name).into_owned();
    let any = host::HAS_ANY && device.name == ANY;
    let missing = || {
        Stop::Say(format!(
            "{name}: No such device exists\n(No such device exists)"
        ))
    };
    let index = if any {
        Ok(0)
    } else {
        host::index(&device.name)
    };
    let kind = match (any, cfg!(any(target_os = "linux", target_os = "breenix"))) {
        (true, _) => Ok((links::COOKED2, false)),
        (false, true) => host::link(&device.name),
        // The device says it when it is open.
        (false, false) => Ok((0, true)),
    };
    #[cfg_attr(
        any(target_os = "macos", target_os = "freebsd"),
        expect(unused_assignments, reason = "bpf(4) tells")
    )]
    let (mut link, whole) = *kind.as_ref().unwrap_or(&(0, true));
    let opened = Capture::open(&Wish {
        name: &device.name,
        index: *index.as_ref().unwrap_or(&0),
        whole,
        promiscuous: !s.modest && !any && index.is_ok(),
        immediate: s.immediate,
        buffer: s.buffer.unwrap_or(BUFFER),
        snap: MAX_LENGTH,
    });
    let mut capture = match opened {
        Ok(capture) => capture,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied && host::HAS_ANY => {
            return Err(format!(
                "{name}: You don't have permission to perform this capture on that device\n(socket: {})",
                reason(&e)
            )
            .into())
        }
        Err(_) if index.is_err() => return Err(missing()),
        Err(e) => return Err(refused(&name, &e).into()),
    };
    if index.is_err() || kind.is_err() {
        return Err(missing());
    }
    if !device.is_up() {
        return Err(format!("{name}: That device is not up").into());
    }
    if s.monitor {
        return Err(format!("{name}: That device doesn't support monitor mode").into());
    }
    if any && !s.modest {
        tell(format_args!(
            "{NAME}: WARNING: any: That device doesn't support promiscuous mode\n\
             (Promiscuous mode not supported on the \"any\" device)"
        ));
    }
    // The Breenix that began to show them began to count too.
    if cfg!(target_os = "breenix")
        && device.is_loopback()
        && capture
            .counts()
            .is_ok_and(|counts| counts.dropped.is_none())
    {
        tell(format_args!(
            "{NAME}: WARNING: {name}: this Breenix does not show the packets of the loopback interface"
        ));
    }
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    {
        let own = capture.links().map_err(|e| refused(&name, &e))?;
        link = links::from_system(own[0]);
    }
    if let Some(wanted) = s.link {
        let (name, _) = links::name(wanted).unwrap_or(("?", ""));
        if wanted != link && !types(&capture, link, any, &device)?.contains(&wanted) {
            return Err(format!("{name} is not one of the DLTs supported by this device").into());
        }
        tell(format_args!("{NAME}: data link type {name}"));
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        capture
            .set_link(links::to_system(wanted))
            .map_err(|e| refused(name, &e))?;
        link = wanted;
    }
    Ok(Open {
        device,
        name,
        capture,
        link,
        cooked: !whole,
    })
}

/// The link types that an interface can give.
fn types(_capture: &Capture, link: u16, any: bool, device: &Device) -> Run<Vec<u16>> {
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    {
        let _ = (link, any);
        let name = String::from_utf8_lossy(&device.name);
        let own = _capture.links().map_err(|e| refused(&name, &e))?;
        Ok(own.into_iter().map(links::from_system).collect())
    }
    #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
    {
        let loopback = device.words().contains("Loopback");
        Ok(match link {
            _ if any => vec![links::COOKED, links::COOKED2],
            // Some boxes send this kind of frames through an interface for Ethernet.
            links::ETHERNET if !loopback => vec![link, links::DOCSIS],
            _ => vec![link],
        })
    }
}

/// What `-L` and `-J` list.
fn describe(s: &Settings, device: Device) -> Run {
    if s.list_clocks {
        let name = String::from_utf8_lossy(&device.name);
        return say(format!(
            "Time stamp types for {name} (use option -j to set):\n  host (Host)\n"
        )
        .as_bytes());
    }
    let any = host::HAS_ANY && device.name == ANY;
    let it = open(s, device)?;
    let mut text = format!("Data link types for {} (use option -y to set):\n", it.name);
    for link in types(&it.capture, it.link, any, &it.device)? {
        text += &match links::name(link) {
            Some((name, words)) if link_is_known(link) => format!("  {name} ({words})\n"),
            Some((name, words)) => format!("  {name} ({words}) (printing not supported)\n"),
            None => format!("  DLT {link} (printing not supported)\n"),
        };
    }
    say(text.as_bytes())
}

/// The filter that the system runs, and the one that runs here.
struct Filters {
    system: Vec<Insn>,
    here: Option<Filter>,
    /// The filter for a packet that has all its headers.
    whole: Filter,
}
fn filters(s: &Settings, it: &Open, expression: &str) -> Run<Filters> {
    let take = crate::take(s);
    let mask = match it.cooked {
        true => Some(0),
        false => Some(host::network(&it.device.name).map_or(0, |[_, mask]| mask)),
    };
    let setting = |kernel: bool| Setting {
        link: it.link,
        swapped: cfg!(target_endian = "little") && it.link == links::NULL,
        netmask: mask,
        live: host::HAS_ANY,
        kernel,
    };
    let compile = |kernel, take| {
        filter::compile(expression, &setting(kernel), take, !s.plain_filter).map_err(Stop::Say)
    };
    let whole = compile(false, take)?;
    let all = |take| vec![Insn::new(RET, take)];
    if expression.trim().is_empty() {
        return Ok(Filters {
            system: all(take),
            here: None,
            whole,
        });
    }
    let system = if it.cooked {
        // The system counts from the header that is not there.
        compile(true, take.saturating_sub(header(it.link) as u32).max(1))?
    } else {
        compile(host::HAS_ANY, take)?
    };
    Ok(if system.here {
        Filters {
            system: all(MAX_LENGTH as u32),
            here: Some(compile(false, take)?),
            whole,
        }
    } else {
        Filters {
            system: system.program,
            here: None,
            whole,
        }
    })
}

/// The size of the header that a cooked packet gets.
fn header(link: u16) -> usize {
    if link == links::COOKED2 {
        20
    } else {
        16
    }
}
/// Put the header of a cooked packet, or the VLAN tag that the interface took away, back before
/// it, and give the bytes from there.
fn complete<'a>(frame: &'a mut Frame<'_>, link: u16, cooked: bool) -> &'a [u8] {
    let from = &frame.from;
    if cooked {
        // The newer header has no place for a VLAN tag. In the older one it follows as in Ethernet.
        let tag = frame.tag.filter(|_| link == links::COOKED);
        let start = frame.start - header(link) - if tag.is_some() { 4 } else { 0 };
        let (protocol, hardware) = (from.protocol.to_be_bytes(), from.hardware.to_be_bytes());
        let index = from.interface.to_be_bytes();
        let head = &mut frame.bytes[start..frame.start];
        if link == links::COOKED2 {
            head[..2].copy_from_slice(&protocol);
            head[2..4].fill(0);
            head[4..8].copy_from_slice(&index);
            head[8..10].copy_from_slice(&hardware);
            head[10] = from.kind;
            head[11] = from.length;
            head[12..].copy_from_slice(&from.address);
        } else {
            head[..2].copy_from_slice(&[0, from.kind]);
            head[2..4].copy_from_slice(&hardware);
            head[4..6].copy_from_slice(&[0, from.length]);
            head[6..14].copy_from_slice(&from.address);
            if let Some([kind, tag]) = tag {
                head[14..16].copy_from_slice(&kind.to_be_bytes());
                head[16..18].copy_from_slice(&tag.to_be_bytes());
                head[18..].copy_from_slice(&protocol);
            } else {
                head[14..].copy_from_slice(&protocol);
            }
        }
        return &frame.bytes[start..];
    }
    let mut start = frame.start;
    if let (Some([kind, tag]), links::ETHERNET) = (frame.tag, link) {
        if frame.bytes.len() >= start + 12 {
            frame.bytes.copy_within(start..start + 12, start - 4);
            frame.bytes[start + 8..start + 10].copy_from_slice(&kind.to_be_bytes());
            frame.bytes[start + 10..start + 12].copy_from_slice(&tag.to_be_bytes());
            start -= 4;
        }
    }
    &frame.bytes[start..]
}

pub fn run(s: &Settings, expression: &str, inputs: Vec<crate::rotate::Identity>) -> Run {
    let device = choose(s)?;
    if s.list_links || s.list_clocks {
        return describe(s, device);
    }
    if let Some(clock) = s.clock.as_ref().filter(|clock| *clock != b"host") {
        tell(format_args!(
            "{NAME}: WARNING: When trying to set timestamp type '{}' on {}: That type of time stamp is not supported by that device",
            String::from_utf8_lossy(clock),
            String::from_utf8_lossy(&device.name)
        ));
    }
    let mut it = open(s, device)?;
    let filters = filters(s, &it, expression)?;
    if s.dump > 0 {
        // A header that is ours counts as part of the packet.
        let whole = it.cooked || filters.here.is_some();
        return dump(
            s,
            if whole {
                &filters.whole.program
            } else {
                &filters.system
            },
        );
    }
    let (link, cooked) = (it.link, it.cooked);
    if s.write.is_none() && !link_is_known(link) {
        let name = links::name(link).map_or(link.to_string(), |(name, _)| name.to_string());
        return Err(
            format!("packet printing is not supported for link type {name}: use -w").into(),
        );
    }
    let program: Vec<Instruction> = filters
        .system
        .iter()
        .map(|&Insn { code, jt, jf, k }| Instruction { code, jt, jf, k })
        .collect();
    let snap = crate::take(s) as usize;
    let mut look = s.look.clone();
    if s.foreign && it.device.name != ANY {
        look.near = host::network(&it.device.name);
        if look.near.is_none() {
            tell(format_args!(
                "{NAME}: WARNING: foreign (-f) flag used but: {}: no IPv4 address assigned",
                it.name
            ));
        }
    }
    let mut sink = Sink::new(
        s,
        look,
        inputs,
        Header {
            link: link.into(),
            snap,
            nano: s.look.nano,
        },
    )?;
    let nano = s.look.nano;
    let counts_before = [SIGINT, SIGTERM, SIGHUP].map(caught);
    let ask = if cfg!(any(target_os = "macos", target_os = "freebsd")) {
        [SIGUSR1, SIGINFO]
    } else {
        [SIGUSR1, SIGUSR1]
    };
    for signal in [SIGINT, SIGTERM, SIGHUP, ask[0], ask[1]] {
        // nohup(1) and a shell's background jobs ignore some of them, and that stays so.
        let mut old = Sigaction::default();
        if sigaction(signal, None, Some(&mut old)).is_ok() && old.handler != SIG_IGN {
            let _ = sigaction(signal, Some(&Sigaction::counted()), None);
        }
    }
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    if let Some(way @ (Way::In | Way::Out)) = s.way {
        it.capture.only(way == Way::Out).map_err(|e| {
            if e.kind() == io::ErrorKind::Unsupported {
                "this system cannot leave out the packets that come in".into()
            } else {
                refused(&it.name, &e)
            }
        })?;
    }
    let here = match it.capture.start(&program) {
        Ok(true) => filters.here,
        // All packets come, and the choice is ours.
        Ok(false) => Some(filters.whole),
        Err(e) => return Err(refused(&it.name, &e).into()),
    };
    let (label, words) = links::name(link).unwrap_or(("?", ""));
    let title = if s.write.is_none() && s.look.verbose == 0 {
        tell(format_args!(
            "{NAME}: verbose output suppressed, use -v[v]... for full protocol decode"
        ));
        String::new()
    } else {
        format!("{NAME}: ")
    };
    tell(format_args!(
        "{title}listening on {}, link-type {label} ({words}), snapshot length {snap} bytes",
        it.name
    ));

    let mut asked = ask.map(caught);
    let mut clock = Instant::now();
    let mut problem = None;
    let mut more = true;
    let stopped = || [SIGINT, SIGTERM, SIGHUP].map(caught) != counts_before;
    while more && !stopped() {
        let mut failed = None;
        let read = it.capture.read(WAIT, &mut |mut frame: Frame<'_>| {
            let kind = frame.from.kind;
            // The loopback interface shows each packet twice, once on its way out.
            let sent = kind == OUTGOING;
            if sent && frame.from.hardware == 772 {
                return true;
            }
            // bpf(4) has done this by itself.
            if host::HAS_ANY
                && matches!(
                    (s.way, sent),
                    (Some(Way::In), true) | (Some(Way::Out), false)
                )
            {
                return true;
            }
            let about = About {
                protocol: frame.from.protocol,
                kind,
                interface: frame.from.interface as u32,
            };
            let (seconds, nanos) = (frame.seconds, frame.nanos);
            let whole = frame.length;
            let taken = frame.bytes.len() - frame.start;
            let data = complete(&mut frame, link, cooked);
            let length = whole + (data.len() - taken);
            if let Some(filter) = &here {
                if !filter.takes_with(data, length, &about) {
                    return true;
                }
            }
            let record = Record {
                seconds,
                fraction: if nano { nanos } else { nanos / 1000 },
                length,
                data: &data[..data.len().min(snap)],
                turned: false,
            };
            match sink.take(link, &record) {
                Ok(go_on) => more = go_on,
                Err(stop) => failed = Some(stop),
            }
            more && failed.is_none() && !stopped()
        });
        if let Some(stop) = failed {
            // Nobody reads any more, or there is no room: the counts would say nothing new.
            return Err(stop);
        }
        sink.flush()?;
        if let Err(e) = read {
            const ENETDOWN: i32 = if cfg!(any(target_os = "macos", target_os = "freebsd")) {
                50
            } else {
                100
            };
            let gone = matches!(e.raw_os_error(), Some(ENETDOWN | 6 | 19));
            // An interface that is only down can come back.
            if gone && it.device.name != ANY && host::index(&it.device.name).is_err() {
                problem = Some("The interface disappeared".to_string());
                break;
            }
            if !gone {
                problem = Some(reason(&e));
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let now = ask.map(caught);
        if now != asked {
            asked = now;
            let counts = it.capture.counts().unwrap_or_default();
            tell(format_args!(
                "{NAME}: {}",
                summary(sink.count, &counts, ", ")
            ));
        }
        if s.write.is_some() && s.look.verbose > 0 && !s.print && clock.elapsed() >= WAIT {
            clock = Instant::now();
            let _ = write!(bu_sys::messages(), "Got {}\r", sink.count);
        }
    }
    if let Some(text) = &problem {
        tell(format_args!("{NAME}: pcap_loop: {text}"));
    } else if more && s.write.is_none() {
        // The terminal has shown ^C in this line.
        say(b"\n")?;
    }
    let counts = it.capture.counts().unwrap_or_default();
    let ended = sink.finish_capture();
    tell(format_args!("{}", summary(sink.count, &counts, "\n")));
    ended?;
    match problem {
        Some(_) => Err(Stop::Quiet(1)),
        None => Ok(()),
    }
}

/// The three counts.
fn summary(captured: u64, counts: &Counts, between: &str) -> String {
    let packets = |n: u64| format!("{n} packet{}", if n == 1 { "" } else { "s" });
    let dropped = match counts.dropped {
        Some(n) => format!("{} dropped by kernel", packets(n)),
        None => "this kernel does not count the packets that it dropped".into(),
    };
    [
        format!("{} captured", packets(captured)),
        format!("{} received by filter", packets(counts.received)),
        dropped,
    ]
    .join(between)
}
