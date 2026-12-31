//! What the kernel tells of a port by itself: the ends of cable tests and of
//! firmware updates, and with --monitor each change of a setting.
use crate::json::{Json, Object};
use crate::kernel::{cmd, number, Ask, Reply, Tool};
use crate::params;
use crate::settings;
use crate::status;
use crate::words::{number_to, Reader, Words};
use bu_netcfg::kernel::{Attrs, Events};
use bu_netcfg::{refuse, Result};
use std::io::ErrorKind;

/// Messages that no request is for, by the kernel's numbers.
mod told {
    pub const CABLE_TEST: u8 = 27;
    pub const CABLE_TDR: u8 = 28;
    pub const FLASH: u8 = 44;
}
/// A message that names what it is about.
struct Told {
    cmd: u8,
    reply: Reply,
}
struct Ear {
    events: Events,
    family: u16,
    waiting: std::vec::IntoIter<bu_netcfg::kernel::Message>,
}
impl Ear {
    fn open(tool: &mut Tool) -> Result<Option<Self>> {
        let Some(family) = tool.number()? else {
            return Ok(None);
        };
        Ok(tool.listen()?.map(|events| Self {
            events,
            family,
            waiting: vec![].into_iter(),
        }))
    }
    fn next(&mut self, tool: &mut Tool) -> Result<Option<Told>> {
        loop {
            for m in self.waiting.by_ref() {
                if m.kind == self.family && m.body.len() >= 4 {
                    let reply = Reply::of(&m)?;
                    return Ok(Some(Told {
                        cmd: m.body[0],
                        reply,
                    }));
                }
            }
            match self.events.next() {
                Ok(Some(list)) => self.waiting = list.into_iter(),
                Ok(None) => return Ok(None),
                Err(e) if e.kind() == ErrorKind::OutOfMemory => {
                    tool.say(b"ethtool: the kernel had more to tell than was heard\n")
                }
                Err(e) => return Err(e),
            }
        }
    }
}
/// Make a request, and hear what the kernel tells about the port until `end`.
fn follow(
    tool: &mut Tool,
    ask: Ask,
    about: u8,
    mut end: impl FnMut(&mut Tool, &Reply) -> Result<bool>,
) -> Result<()> {
    let ear = Ear::open(tool)?;
    let refused = |tool: &mut Tool| tool.need(ask.cmd);
    let Some(mut ear) = ear else {
        return refused(tool);
    };
    tool.get(ask, 1)?;
    let dev = tool.dev.clone();
    while let Some(told) = ear.next(tool)? {
        if told.cmd == about && told.reply.dev == dev && end(tool, &told.reply)? {
            break;
        }
        tool.out.flush()?
    }
    Ok(())
}

fn pair(n: Option<u8>) -> &'static str {
    let names = ["Pair A", "Pair B", "Pair C", "Pair D"];
    n.and_then(|n| names.get(n as usize)).copied().unwrap_or("Unexpected pair")
}
/// A length of a hundredth of a meter each, as short as it can be written.
fn meters(cm: u32) -> Json {
    Json::Raw((f64::from(cm) / 100.0).to_string())
}
/// Print one message of a cable test, and tell whether it was the last one.
fn cable(tool: &mut Tool, reply: &Reply, pulses: bool) -> Result<bool> {
    let a = reply.attrs()?;
    let dev = String::from_utf8_lossy(&reply.dev);
    let state = a.u8(2).unwrap_or(0);
    let what = if pulses { "Cable test TDR" } else { "Cable test" };
    let (mut text, mut list) = (String::new(), vec![]);
    match state {
        1 => text.push_str(&format!("{what} started for device {dev}.\n")),
        2 => text.push_str(&format!("{what} completed for device {dev}.\n")),
        _ => (),
    }
    for (kind, part) in a.nest(3)?.0 {
        let p = Attrs::parse(part)?;
        let mut o = Object::new();
        let source = |p: &Attrs| {
            p.u32(3).map(|n| match n {
                1 => "TDR",
                2 => "ALCD",
                _ => "Unknown",
            })
        };
        match (pulses, kind) {
            (false, 1) => {
                let code = match p.u8(2).unwrap_or(0) {
                    1 => "OK",
                    2 => "Open Circuit",
                    3 => "Short within Pair",
                    4 => "Short to another pair",
                    _ => "Unknown",
                };
                let pair = pair(p.u8(1));
                text.push_str(&format!("{pair} code {code}"));
                o.put("pair", pair);
                o.put("code", code);
                if let Some(src) = source(&p) {
                    text.push_str(&format!(", source: {src}"));
                    o.put("src", src)
                }
            }
            (false, 2) => {
                let cm = p.u32(2).unwrap_or(0);
                let pair = pair(p.u8(1));
                text.push_str(&format!("{pair}, fault length: {:.2}m", f64::from(cm) / 100.0));
                o.put("pair", pair);
                o.put("length", meters(cm));
                if let Some(src) = source(&p) {
                    text.push_str(&format!(", source: {src}"));
                    o.put("src", src)
                }
            }
            (true, 1) => {
                let [first, last, step] = [1, 2, 3].map(|k| p.u32(k).unwrap_or(0));
                let m = |cm| f64::from(cm) / 100.0;
                text.push_str(&format!(
                    "Step configuration: {:.2}-{:.2} meters in {:.2}m steps",
                    m(first),
                    m(last),
                    m(step)
                ));
                o.put("first", meters(first));
                o.put("last", meters(last));
                o.put("step", meters(step))
            }
            (true, 3) => {
                let mv = p.u16(1).unwrap_or(0) as i16;
                text.push_str(&format!("TDR Pulse {mv}mV"));
                o.put("pulse", i32::from(mv))
            }
            (true, 2) => {
                let mv = p.u16(2).unwrap_or(0) as i16;
                let pair = pair(p.u8(1));
                text.push_str(&format!("{pair} Amplitude {mv:4}"));
                o.put("pair", pair);
                o.put("amplitude", i32::from(mv))
            }
            _ => continue,
        }
        text.push('\n');
        list.push(o)
    }
    if tool.json {
        for o in list {
            tool.emit(o)
        }
    } else {
        tool.out.write_all(text.as_bytes())?
    }
    Ok(state == 2)
}
/// --cable-test.
pub fn cable_test(tool: &mut Tool, words: Words) -> Result<()> {
    let mut reader = Reader::new(&tool.option, words);
    if reader.next()?.is_some() {
        return Err(reader.unknown());
    }
    let ask = Ask::new(cmd::CABLE_TEST);
    follow(tool, ask, told::CABLE_TEST, |t, r| cable(t, r, false))
}
/// Meters with a fraction, as hundredths.
fn hundredths(word: &[u8]) -> Option<u32> {
    let word = std::str::from_utf8(word).ok()?;
    if !word.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    let cm = (word.parse::<f64>().ok()? * 100.0).round();
    (cm <= f64::from(u32::MAX)).then_some(cm as u32)
}
/// --cable-test-tdr.
pub fn cable_pulses(tool: &mut Tool, words: Words) -> Result<()> {
    let mut reader = Reader::new(&tool.option, words);
    let mut parts = vec![];
    while let Some(name) = reader.next()? {
        let kind = match name {
            b"first" => 1,
            b"last" => 2,
            b"step" => 3,
            b"pair" => {
                let n = reader.u8()?;
                parts.push((4, n.into()));
                continue;
            }
            _ => return Err(reader.unknown()),
        };
        parts.push((kind, reader.read(hundredths)?))
    }
    let mut ask = Ask::new(cmd::CABLE_TDR);
    if !parts.is_empty() {
        ask = ask.with(|r| {
            r.nest(2, true, |r| {
                for (kind, n) in parts {
                    if kind == 4 {
                        r.attr(kind, &[n as u8]);
                    } else {
                        r.u32(kind, n);
                    }
                }
            });
        })
    }
    follow(tool, ask, told::CABLE_TDR, |t, r| cable(t, r, true))
}

/// --flash-module-firmware.
pub fn flash_module(tool: &mut Tool, words: Words) -> Result<()> {
    let mut reader = Reader::new(&tool.option, words);
    if words.is_empty() {
        return Err(reader.missing());
    }
    let mut ask = Ask::new(cmd::FLASH);
    while let Some(name) = reader.next()? {
        ask = match name {
            b"file" => {
                let file = reader.value()?;
                ask.with(|r| {
                    r.name(2, file);
                })
            }
            b"pass" => {
                let word = reader.read(|w| number_to(w, u32::MAX))?;
                ask.with(|r| {
                    r.u32(3, word);
                })
            }
            _ => return Err(reader.unknown()),
        }
    }
    let (mut last, mut failed) = (0, false);
    follow(tool, ask, told::FLASH, |tool, reply| {
        const STARTED: u32 = 1;
        const RUNNING: u32 = 2;
        const DONE: u32 = 3;
        const FAILED: u32 = 4;
        let a = reply.attrs()?;
        let dev = String::from_utf8_lossy(&reply.dev);
        let state = a.u32(4).unwrap_or(0);
        let mut text = String::new();
        if state != last {
            let (start, how) = match state {
                STARTED => ("", "started"),
                RUNNING => ("", "in progress"),
                DONE => ("\n", "completed"),
                FAILED => ("\n", "encountered an error"),
                _ => return Ok(false),
            };
            text = format!("{start}Transceiver module firmware flashing {how} for device {dev}\n");
            last = state
        }
        if let Some(words) = a.text(5) {
            text.push_str(&format!("Status message: {}\n", String::from_utf8_lossy(words)))
        }
        if let (Some(done), Some(total)) = (number(a.get(6)), number(a.get(7))) {
            let part = u128::from(done) * 100 / u128::from(total.max(1));
            text.push_str(&format!("Progress: {part}%\r"))
        }
        tool.out.write_all(text.as_bytes())?;
        failed = state == FAILED;
        Ok(matches!(state, DONE | FAILED))
    })?;
    if failed {
        return Err(refuse("", 1));
    }
    Ok(())
}

/// The settings that --monitor shows, by the options that show and set them.
#[allow(clippy::type_complexity)] // names, and the messages for them
const WATCHED: [(&[&str], &[(u8, u8)]); 12] = [
    (
        &["-s", "--change"],
        &[
            (3, cmd::LINKINFO),
            (5, cmd::LINKMODES),
            (8, cmd::DEBUG),
            (10, cmd::WOL),
        ],
    ),
    (
        &["-k", "--show-features", "--show-offload", "-K", "--features", "--offload"],
        &[(13, cmd::FEATURES)],
    ),
    (&["--show-priv-flags", "--set-priv-flags"], &[(15, cmd::PRIVFLAGS)]),
    (&["-g", "--show-ring", "-G", "--set-ring"], &[(17, cmd::RINGS)]),
    (&["-l", "--show-channels", "-L", "--set-channels"], &[(19, cmd::CHANNELS)]),
    (&["-c", "--show-coalesce", "-C", "--coalesce"], &[(21, cmd::COALESCE)]),
    (&["-a", "--show-pause", "-A", "--pause"], &[(23, cmd::PAUSE)]),
    (&["--show-eee", "--set-eee"], &[(25, cmd::EEE)]),
    (&["--cable-test"], &[(told::CABLE_TEST, cmd::CABLE_TEST)]),
    (&["--cable-test-tdr"], &[(told::CABLE_TDR, cmd::CABLE_TDR)]),
    (&["--show-module", "--set-module"], &[(36, cmd::MODULE)]),
    // No option asks for these alone.
    (&[], &[(31, cmd::FEC)]),
];
/// --monitor [OPTION] [PORT].
pub fn monitor(tool: &mut Tool, words: Words) -> Result<()> {
    let (option, words) = match words.split_first() {
        Some((first, rest)) if first.starts_with(b"-") => (*first, rest),
        _ => (&b"--all"[..], words),
    };
    let all = option == b"--all";
    let option = String::from_utf8_lossy(option);
    let watched: Vec<(u8, u8)> = WATCHED
        .iter()
        .filter(|w| all || w.0.contains(&&*option))
        .flat_map(|w| w.1.iter().copied())
        .collect();
    if watched.is_empty() {
        return Err(refuse(format!("monitoring for option '{option}' not supported\n"), 1));
    }
    let dev = words.first().copied().filter(|d| *d != b"*");
    let Some(mut ear) = Ear::open(tool)? else {
        return Err(refuse(
            "Netlink interface initialization failed, option --monitor not supported.\n",
            1,
        ));
    };
    tool.json = false;
    // Each page stands apart from the one before it.
    tool.all = true;
    writeln!(tool.out, "listening...")?;
    tool.out.flush()?;
    while let Some(Told { cmd: told, reply }) = ear.next(tool)? {
        let Some((_, asked)) = watched.iter().find(|w| w.0 == told) else {
            continue;
        };
        if dev.is_some_and(|d| d != reply.dev) {
            continue;
        }
        match *asked {
            cmd::LINKINFO | cmd::LINKMODES | cmd::DEBUG | cmd::WOL => {
                let (text, _) = settings::part(tool, *asked, &reply)?;
                let dev = String::from_utf8_lossy(&reply.dev);
                write!(tool.out, "Settings for {dev}:\n{text}")?
            }
            cmd::CABLE_TEST | cmd::CABLE_TDR => {
                cable(tool, &reply, *asked == cmd::CABLE_TDR)?;
            }
            cmd::MODULE => {
                let page = status::module_page(&reply)?;
                write!(tool.out, "\n{}", page.text)?
            }
            asked => {
                let page = params::page(tool, asked, &reply, false)?;
                write!(tool.out, "\n{}", page.text)?
            }
        }
        tool.out.flush()?
    }
    Ok(())
}
