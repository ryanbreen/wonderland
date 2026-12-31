//! The settings of a port, which the command shows without an option, and -s,
//! which changes them. ethtool(8).
use crate::json::{Json, Object};
use crate::kernel::{cmd, put_u8, Ask, Bits, Change, Reply, Tool};
use crate::old::MODES;
use crate::words::{self, Reader, Words};
use bu_netcfg::kernel::Attrs;
use bu_netcfg::{refuse, Result};

/// Kinds of ports, which are bits of the link modes too.
const PORTS: [&str; 6] = ["TP", "AUI", "MII", "FIBRE", "BNC", "Backplane"];
/// Whether a bit of the link modes is something else: a kind of port, how
/// pauses are used, negotiation itself, or an encoding.
fn is_mode(name: &[u8]) -> bool {
    !matches!(name, b"Autoneg" | b"Pause" | b"Asym_Pause")
        && !encoding(name)
        && !PORTS.iter().any(|k| k.as_bytes() == name)
}
fn encoding(name: &[u8]) -> bool {
    matches!(name, b"None" | b"RS" | b"BASER" | b"LLRS")
}
fn lossy(name: &[u8]) -> String {
    String::from_utf8_lossy(name).into_owned()
}

/// Rows of link modes, each as wide as the title before the first. The two
/// duplexes of a speed share a row.
pub fn rows(title: &str, width: usize, modes: &[(u32, &[u8])]) -> String {
    let mut text = format!("\t{title:width$}");
    if modes.is_empty() {
        return text + "Not reported\n";
    }
    for (i, (index, name)) in modes.iter().enumerate() {
        if i > 0 {
            let (last, before) = modes[i - 1];
            if last + 1 == *index && before.ends_with(b"/Half") {
                text.push(' ')
            } else {
                text.push_str(&format!("\n\t{:width$}", ""))
            }
        }
        text.push_str(&lossy(name))
    }
    text + "\n"
}
/// One side's link modes, or those that a port can have.
fn modes(text: &mut String, object: &mut Object, who: &str, bits: &[(u32, &[u8])]) {
    let has = |name: &str| bits.iter().any(|b| b.1 == name.as_bytes());
    let key = who.to_lowercase().replace(' ', "-");
    let list: Vec<_> = bits.iter().copied().filter(|b| is_mode(b.1)).collect();
    if who == "Supported" {
        let ports: Vec<_> = PORTS.into_iter().filter(|k| has(k)).collect();
        text.push_str(&format!("\tSupported ports: [ {} ]\n", ports.join("\t ")));
        object.put("supported-ports", ports.into_iter().collect::<Json>())
    }
    let width = if who.starts_with("Link") { 37 } else { 24 };
    text.push_str(&rows(&format!("{who} link modes:"), width, &list));
    object.put(format!("{key}-link-modes"), list.iter().map(|b| b.1).collect::<Json>());
    let pause = match (has("Pause"), has("Asym_Pause")) {
        (true, true) => "Symmetric Receive-only",
        (true, false) => "Symmetric",
        (false, true) => "Transmit-only",
        (false, false) => "No",
    };
    text.push_str(&format!("\t{who} pause frame use: {pause}\n"));
    object.put(format!("{key}-pause-frame-use"), pause);
    let auto = has("Autoneg");
    let yes = if auto { "Yes" } else { "No" };
    if who == "Supported" {
        text.push_str(&format!("\tSupports auto-negotiation: {yes}\n"));
        object.put("supports-auto-negotiation", auto)
    } else {
        text.push_str(&format!("\t{who} auto-negotiation: {yes}\n"));
        object.put(format!("{key}-auto-negotiation"), auto)
    }
    let codes: Vec<_> = bits.iter().map(|b| b.1).filter(|n| encoding(n)).collect();
    let shown: Vec<_> = codes.iter().map(|n| lossy(n)).collect();
    let shown = if shown.is_empty() { "Not reported".into() } else { shown.join("\t ") };
    text.push_str(&format!("\t{who} FEC modes: {shown}\n"));
    object.put(format!("{key}-fec-modes"), codes.into_iter().collect::<Json>())
}
fn unknown(n: impl std::fmt::Display) -> String {
    format!("Unknown! ({n})")
}
/// A line for a number that has a name. JSON leaves out one that has none.
fn named(text: &mut String, object: &mut Object, title: &str, key: &str, n: u8, name: Option<&str>) {
    text.push_str(&format!("\t{title}: {}\n", name.map_or_else(|| unknown(n), Into::into)));
    if let Some(name) = name {
        object.put(key, name)
    }
}
fn on_off(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}

pub fn link_modes(tool: &mut Tool, reply: &Reply) -> Result<(String, Object)> {
    let (mut text, mut object) = (String::new(), Object::new());
    let a = reply.attrs()?;
    if let Some(data) = a.get(3) {
        let ours = tool.bits(None, MODES, data)?;
        check(&ours, "link_modes")?;
        let all: Vec<_> = ours.list.iter().map(|b| (b.index, &b.name[..])).collect();
        let on: Vec<_> = ours.on().map(|b| (b.index, &b.name[..])).collect();
        modes(&mut text, &mut object, "Supported", &all);
        modes(&mut text, &mut object, "Advertised", &on)
    }
    if let Some(data) = a.get(4) {
        let peer = tool.bits(None, MODES, data)?;
        check(&peer, "link_modes")?;
        let on: Vec<_> = peer.on().map(|b| (b.index, &b.name[..])).collect();
        modes(&mut text, &mut object, "Link partner advertised", &on)
    }
    if let Some(speed) = a.u32(5) {
        if matches!(speed, 0 | 0xffff | 0xffff_ffff) {
            text.push_str("\tSpeed: Unknown!\n")
        } else {
            text.push_str(&format!("\tSpeed: {speed}Mb/s\n"));
            object.put("speed", speed)
        }
    }
    if let Some(lanes) = a.u32(9) {
        text.push_str(&format!("\tLanes: {lanes}\n"));
        object.put("lanes", lanes)
    }
    if let Some(n) = a.u8(6) {
        let name = ["Half", "Full"].get(n as usize).copied();
        named(&mut text, &mut object, "Duplex", "duplex", n, name)
    }
    if let Some(n) = a.u8(2) {
        text.push_str(&format!("\tAuto-negotiation: {}\n", on_off(n != 0)));
        object.put("auto-negotiation", n != 0)
    }
    if let Some(n) = a.u8(7) {
        let names = ["unknown", "preferred master", "preferred slave", "forced master", "forced slave"];
        let name = (n as usize).checked_sub(1).and_then(|i| names.get(i)).copied();
        named(&mut text, &mut object, "master-slave cfg", "master-slave-cfg", n, name)
    }
    if let Some(n) = a.u8(8) {
        let names = ["unknown", "master", "slave", "resolution error"];
        let name = (n as usize).checked_sub(1).and_then(|i| names.get(i)).copied();
        named(&mut text, &mut object, "master-slave status", "master-slave-status", n, name)
    }
    Ok((text, object))
}
/// The kernel names every bit that it sends.
fn check(bits: &Bits, what: &str) -> Result<()> {
    if bits.list.iter().any(|b| b.name.is_empty()) {
        return Err(refuse(format!("malformed netlink message ({what})\n"), 1));
    }
    Ok(())
}
pub fn link_info(reply: &Reply) -> Result<(String, Object)> {
    let (mut text, mut object) = (String::new(), Object::new());
    let a = reply.attrs()?;
    let port = a.u8(2);
    if let Some(n) = port {
        let name = match n {
            0 => Some("Twisted Pair"),
            1 => Some("AUI"),
            2 => Some("MII"),
            3 => Some("FIBRE"),
            4 => Some("BNC"),
            5 => Some("Direct Attach Copper"),
            239 => Some("None"),
            255 => Some("Other"),
            _ => None,
        };
        named(&mut text, &mut object, "Port", "port", n, name)
    }
    if let Some(n) = a.u8(3) {
        text.push_str(&format!("\tPHYAD: {n}\n"));
        object.put("phyad", n)
    }
    if let Some(n) = a.u8(6) {
        let name = ["internal", "external"].get(n as usize).copied();
        named(&mut text, &mut object, "Transceiver", "transceiver", n, name)
    }
    if let (Some(0), Some(state), Some(control)) = (port, a.u8(4), a.u8(5)) {
        let forced = matches!(control, 1 | 2);
        let crossed = match (control, state) {
            (1, _) => Some(false),
            (2, _) => Some(true),
            (_, 1) => Some(false),
            (_, 2) => Some(true),
            _ => None,
        };
        let auto = control == 3;
        text.push_str(&match crossed {
            None => "\tMDI-X: Unknown\n".into(),
            Some(on) => {
                let how = match () {
                    () if forced => " (forced)",
                    () if auto => " (auto)",
                    () => "",
                };
                format!("\tMDI-X: {}{how}\n", on_off(on))
            }
        });
        if let Some(on) = crossed {
            object.put("mdi-x", on);
            object.put("mdi-x-forced", forced);
            object.put("mdi-x-auto", auto)
        }
    }
    Ok((text, object))
}
/// The letters of what a port wakes the machine for, by bit.
const WAKES: &[u8; 8] = b"pumbagsf";
pub fn wake(tool: &mut Tool, reply: &Reply) -> Result<(String, Object)> {
    let (mut text, mut object) = (String::new(), Object::new());
    let a = reply.attrs()?;
    if let Some(data) = a.get(2) {
        let bits = tool.bits(None, 11, data)?;
        let letters = |on: bool| -> String {
            let list = bits.list.iter().filter(|b| !on || b.on);
            let text: String = list
                .filter_map(|b| WAKES.get(b.index as usize).map(|c| *c as char))
                .collect();
            if text.is_empty() {
                "d".into()
            } else {
                text
            }
        };
        text.push_str(&format!("\tSupports Wake-on: {}\n\tWake-on: {}\n", letters(false), letters(true)));
        object.put("supports-wake-on", letters(false));
        object.put("wake-on", letters(true))
    }
    if let Some(secret) = a.get(3) {
        let hex: Vec<_> = secret.iter().map(|b| format!("{b:02x}")).collect();
        text.push_str(&format!("        SecureOn password: {}\n", hex.join(":")));
        object.put("secureon-password", secret.iter().map(|b| format!("{b:x}")).collect::<Json>())
    }
    Ok((text, object))
}
pub fn debug(tool: &mut Tool, reply: &Reply) -> Result<(String, Object)> {
    let mut object = Object::new();
    let Some(data) = reply.attrs()?.get(2) else {
        return Ok((String::new(), object));
    };
    let bits = tool.bits(None, 10, data)?;
    let level = bits.on().filter(|b| b.index < 32).fold(0u32, |v, b| v | 1 << b.index);
    let names: String = bits.on().map(|b| format!(" {}", lossy(&b.name))).collect();
    object.put("current-message-level", level);
    let text = format!("        Current message level: {level:#010x} ({level})\n{:30}{names}\n", "");
    Ok((text, object))
}
/// Why a link is down, and more about each reason.
const STATES: [(&str, &[&str]); 11] = [
    (
        "Autoneg",
        &[
            "No partner detected",
            "Ack not received",
            "Next page exchange failed",
            "No partner detected during force mode",
            "FEC mismatch during override",
            "No HCD",
        ],
    ),
    (
        "Link training failure",
        &[
            "KR frame lock not acquired",
            "KR link inhibit timeout",
            "KR Link partner did not set receiver ready",
            "Remote side is not ready yet",
        ],
    ),
    (
        "Logical mismatch",
        &[
            "PCS did not acquire block lock",
            "PCS did not acquire AM lock",
            "PCS did not get align_status",
            "FC FEC is not locked",
            "RS FEC is not locked",
        ],
    ),
    (
        "Bad signal integrity",
        &[
            "Large number of physical errors",
            "Unsupported rate",
            "Serdes reference clock lost",
            "Serdes ALOS",
        ],
    ),
    ("No cable", &[]),
    ("Cable issue", &["Unsupported cable", "Cable test failure"]),
    ("EEPROM issue", &[]),
    ("Calibration failure", &[]),
    ("Power budget exceeded", &[]),
    ("Overheat", &[]),
    ("Module", &["CMIS module is not in ModuleReady state"]),
];
pub fn link_state(reply: &Reply) -> Result<(String, Object)> {
    let (mut text, mut object) = (String::new(), Object::new());
    let a = reply.attrs()?;
    if let Some(up) = a.u8(2) {
        text.push_str(&format!("\tLink detected: {}", if up != 0 { "yes" } else { "no" }));
        object.put("link-detected", up != 0);
        if let Some(state) = a.u8(5) {
            let known = STATES.get(state as usize);
            let mut why: Vec<Json> = vec![known.map_or_else(|| state.into(), |k| k.0.into())];
            if let Some(more) = a.u8(6) {
                let name = (more as usize).checked_sub(1).and_then(|i| known?.1.get(i));
                why.push(name.map_or_else(|| more.into(), |n| (*n).into()))
            }
            let numbers = [state, a.u8(6).unwrap_or(0)];
            let shown: Vec<_> = why
                .iter()
                .zip(numbers)
                .map(|(w, number)| match w {
                    Json::Str(s) => lossy(s),
                    _ => number.to_string(),
                })
                .collect();
            text.push_str(&format!(" ({})", shown.join(", ")));
            object.put("link-state", Json::Array(why))
        }
        text.push('\n')
    }
    if let Some(n) = a.u32(3) {
        text.push_str(&format!("\tSQI: {n}"));
        object.put("sqi", n);
        if let Some(most) = a.u32(4) {
            text.push_str(&format!("/{most}"));
            object.put("sqi-max", most)
        }
        text.push('\n')
    }
    if let Some(n) = a.u32(7) {
        text.push_str(&format!("\tLink Down Events: {n}\n"));
        object.put("link-down-events", n)
    }
    Ok((text, object))
}
fn shared_line(reply: &Reply) -> Result<(String, Object)> {
    let (mut text, mut object) = (String::new(), Object::new());
    let a = reply.attrs()?;
    // OPEN Alliance: 0x0A, then the version.
    match a.u16(2).map(u16::to_be_bytes) {
        Some([0x0a, version]) => {
            let version = format!("{}.{}", version >> 4, version & 15);
            text.push_str(&format!("\tPLCA support: OPEN Alliance v{version}\n"));
            object.put("open-alliance-v", version)
        }
        _ => text.push_str("\tPLCA support: non-standard\n"),
    }
    Ok((text, object))
}
fn shared_line_state(reply: &Reply) -> Result<(String, Object)> {
    let (mut text, mut object) = (String::new(), Object::new());
    if let Some(n) = reply.attrs()?.u8(4) {
        let state = if n != 0 { "up" } else { "down" };
        text.push_str(&format!("PLCA status: {state}\n"));
        object.put("plca-status", state)
    }
    Ok((text, object))
}

/// A part of the settings, by the message that has it.
pub fn part(tool: &mut Tool, asked: u8, reply: &Reply) -> Result<(String, Object)> {
    match asked {
        cmd::LINKMODES => link_modes(tool, reply),
        cmd::LINKINFO => link_info(reply),
        cmd::WOL => wake(tool, reply),
        cmd::DEBUG => debug(tool, reply),
        cmd::LINKSTATE => link_state(reply),
        cmd::PLCA => shared_line(reply),
        _ => shared_line_state(reply),
    }
}
/// The settings of a port. A request that the driver cannot answer leaves out
/// its lines.
pub fn show(tool: &mut Tool) -> Result<()> {
    const PARTS: [u8; 7] = [
        cmd::LINKMODES,
        cmd::LINKINFO,
        cmd::WOL,
        cmd::PLCA,
        cmd::DEBUG,
        cmd::LINKSTATE,
        cmd::PLCA_STATUS,
    ];
    // The settings of one port have one title. Those of every port come from
    // one request after another, each about all of them.
    let mut ports: Vec<(Vec<u8>, Object)> = vec![];
    let mut some = false;
    let mut last = vec![];
    for asked in PARTS {
        // The older calls are each about one port.
        if tool.all && !tool.has(asked)? {
            continue;
        }
        let mut ask = Ask::new(asked);
        if tool.stats && asked == cmd::LINKSTATE {
            ask = ask.flags(crate::kernel::STATS)
        }
        let replies = match tool.ask(ask)? {
            Ok(list) => list,
            Err(e) => {
                if e.0.errno != 95 {
                    // One older call has the answers of two requests.
                    let why = tool.reason(asked, &e)?;
                    if why != last || tool.has(asked)? {
                        tool.say(&why)
                    }
                    last = why
                }
                continue;
            }
        };
        for reply in &replies {
            let (text, object) = match part(tool, asked, reply) {
                Ok(v) => v,
                Err(e) => {
                    tool.say(&said(e));
                    continue;
                }
            };
            if object.0.is_empty() && text.is_empty() {
                continue;
            }
            if !some && !tool.all || tool.all && !tool.json {
                title(tool, &reply.dev)?
            }
            some = true;
            match ports.iter_mut().find(|p| p.0 == reply.dev) {
                Some(p) => p.1 .0.extend(object.0),
                None => ports.push((reply.dev.clone(), object)),
            }
            if !tool.json {
                tool.out.write_all(text.as_bytes())?
            }
        }
    }
    if tool.json {
        for (dev, object) in ports {
            let mut whole = Object::of(&dev);
            whole.0.extend(object.0);
            tool.emit(whole)
        }
        if !some {
            tool.emit(Object::new())
        }
    } else if !some {
        let dev = tool.dev.clone();
        if tool.number()?.is_none() {
            title(tool, &dev)?
        }
        writeln!(tool.out, "No data available")?
    }
    if some {
        Ok(())
    } else {
        Err(refuse("", 75))
    }
}
fn said(e: std::io::Error) -> Vec<u8> {
    match e.get_ref().and_then(|x| x.downcast_ref::<bu_netcfg::Refusal>()) {
        Some(r) => r.text.clone(),
        None => format!("ethtool: {e}\n").into(),
    }
}
fn title(tool: &mut Tool, dev: &[u8]) -> Result<()> {
    if !tool.json {
        tool.out.write_all(&[b"Settings for ", dev, b":\n"].concat())?
    }
    Ok(())
}

/// A set of bits: digits, perhaps with a mask after a slash, or names with
/// `on` or `off`.
fn bits(reader: &mut Reader, parameter: &str) -> Result<Change> {
    let word = reader.peek();
    if let Some(change) = word.and_then(digits) {
        reader.word();
        return Ok(change);
    }
    if word.is_none() {
        reader.value()?;
    }
    Ok(Change::Named(reader.switches(parameter)?))
}
pub fn digits(word: &[u8]) -> Option<Change> {
    let (value, mask) = match word.iter().position(|b| *b == b'/') {
        Some(i) => (&word[..i], Some(&word[i + 1..])),
        None => (word, None),
    };
    let mask = match mask {
        Some(m) => Some(words::hexadecimal(m)?),
        None => None,
    };
    Some(Change::Value(words::hexadecimal(value)?, mask))
}
/// -s. Each of the four messages is sent if one of its settings was given.
pub fn change(tool: &mut Tool, words: Words) -> Result<()> {
    let mut reader = Reader::new(&tool.option, words);
    let new = Ask::new;
    let (mut info, mut modes) = (new(cmd::LINKINFO_SET), new(cmd::LINKMODES_SET));
    let (mut wol, mut debug) = (new(cmd::WOL_SET), new(cmd::DEBUG_SET));
    let mut alone = false;
    while let Some(name) = reader.next()? {
        match name {
            b"port" => {
                let kinds = [("tp", 0), ("aui", 1), ("mii", 2), ("fibre", 3), ("bnc", 4), ("da", 5)];
                let n = reader.one_of(&kinds)?;
                info = info.with(|r| put_u8(r, 2, n))
            }
            b"phyad" => {
                let n = reader.u8()?;
                info = info.with(|r| put_u8(r, 3, n))
            }
            b"mdix" => {
                let n = reader.one_of(&[("off", 1), ("on", 2), ("auto", 3)])?;
                info = info.with(|r| put_u8(r, 5, n))
            }
            b"xcvr" => {
                return Err(reader.say("deprecated parameter 'xcvr' not supported by kernel"))
            }
            b"autoneg" => {
                let on = reader.on_off()?;
                alone = on;
                modes = modes.with(|r| put_u8(r, 2, on.into()))
            }
            b"advertise" => {
                let set = bits(&mut reader, "advertise")?;
                modes = modes.with(|r| set.put(r, 3))
            }
            b"speed" => {
                let n = reader.u32()?;
                modes = modes.with(|r| {
                    r.u32(5, n);
                })
            }
            b"duplex" => {
                let n = reader.one_of(&[("half", 0), ("full", 1)])?;
                modes = modes.with(|r| put_u8(r, 6, n))
            }
            b"master-slave" => {
                let n = reader.one_of(&[
                    ("preferred-master", 2),
                    ("preferred-slave", 3),
                    ("forced-master", 4),
                    ("forced-slave", 5),
                ])?;
                modes = modes.with(|r| put_u8(r, 7, n))
            }
            b"lanes" => {
                let n = reader.u32()?;
                modes = modes.with(|r| {
                    r.u32(9, n);
                })
            }
            b"wol" => {
                let word = reader.value()?;
                let set = if word.first().is_some_and(u8::is_ascii_digit) {
                    digits(word).ok_or_else(|| reader.invalid(word))?
                } else {
                    Change::Exact(letters(&reader, word)?)
                };
                wol = wol.with(|r| set.put(r, 2))
            }
            b"sopass" => {
                let word = reader.value()?;
                let secret = words::octets(word).filter(|s| s.len() == 6).ok_or_else(|| {
                    let word = String::from_utf8_lossy(word);
                    reader.say(format!("invalid value '{word}' of parameter 'sopass'"))
                })?;
                wol = wol.with(|r| {
                    r.attr(3, &secret);
                })
            }
            b"msglvl" => {
                let set = bits(&mut reader, "msglvl")?;
                debug = debug.with(|r| set.put(r, 2))
            }
            _ => return Err(reader.unknown()),
        }
    }
    // Negotiation alone advertises everything that the port can do. The kernel
    // does so itself when a speed or a duplex is given with it.
    let given = Attrs::parse(&modes.attrs)?;
    let picks = [3, 5, 6, 9].iter().any(|k| given.get(*k).is_some());
    if alone && !picks && tool.has(cmd::LINKMODES_SET)? {
        let replies = tool.get(Ask::new(cmd::LINKMODES).flags(crate::kernel::COMPACT), 75)?;
        let ours = match replies.first() {
            Some(reply) => match reply.attrs()?.get(3) {
                Some(data) => tool.bits(None, MODES, data)?,
                None => Bits::default(),
            },
            None => Bits::default(),
        };
        let mut value = vec![0u32; ours.size.div_ceil(32) as usize];
        for b in ours.list.iter().filter(|b| is_mode(&b.name)) {
            value[b.index as usize / 32] |= 1 << (b.index % 32)
        }
        modes = modes.with(|r| Change::Sized(ours.size, value.clone(), value).put(r, 3))
    }
    for ask in [info, modes, wol, debug] {
        if !ask.attrs.is_empty() {
            tool.get(ask, 75)?;
        }
    }
    Ok(())
}
/// The bits of -s wol, by letter. `d` is none of them.
fn letters(reader: &Reader, word: &[u8]) -> Result<Vec<u32>> {
    let mut list = vec![];
    for c in word {
        match WAKES.iter().position(|w| w == c) {
            Some(i) => list.push(i as u32),
            None if *c == b'd' => list.clear(),
            None => {
                let word = String::from_utf8_lossy(word);
                let c = *c as char;
                return Err(reader.say(format!("invalid char '{c}' in '{word}' for parameter 'wol'")));
            }
        }
    }
    Ok(list)
}
