//! What only the older calls do: the driver and its address, tests, resets,
//! tunables, dumps, and a driver's own firmware.
use crate::kernel::{refused, Fail, Tool};
use crate::old::{self, at, call, record};
use crate::words::{self, number, number_to, usage, Words};
use bu_netcfg::kernel::{strerror, Attrs, Netlink, Request, DUMP};
use bu_netcfg::{refuse, Result};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;

pub fn refusal(what: &str, e: &Fail, status: u8) -> std::io::Error {
    refuse(format!("{what}: {}\n", strerror(e.0.errno)), status)
}
/// Make a call about the port, or word its refusal.
pub fn run(tool: &mut Tool, data: &mut [u8], what: &str, status: u8) -> Result<()> {
    let dev = tool.dev.clone();
    match old::run(tool, &dev, data)? {
        Ok(()) => Ok(()),
        Err(e) => Err(refusal(what, &e, status)),
    }
}
/// Why a file cannot be used, in the kernel's words for it.
pub fn reason(e: &std::io::Error) -> String {
    e.raw_os_error().map_or_else(|| e.to_string(), strerror)
}
/// A file that a user named, which cannot be used.
pub fn file_error(name: &[u8], e: &std::io::Error) -> std::io::Error {
    let why = reason(e);
    refuse(
        [b"Can't open file ", name, b": ", why.as_bytes(), b"\n"].concat(),
        1,
    )
}
fn no_words(words: Words) -> Result<()> {
    if words.is_empty() {
        Ok(())
    } else {
        Err(usage(""))
    }
}

/// struct ethtool_drvinfo.
pub struct Driver(Vec<u8>);
impl Driver {
    pub fn read(tool: &mut Tool, status: u8) -> Result<Self> {
        let mut data = record(&[call::DRIVER], 196);
        run(tool, &mut data, "Cannot get driver information", status)?;
        Ok(Self(data))
    }
    fn text(&self, offset: usize) -> &[u8] {
        let field = &self.0[offset..offset + 32];
        field.split(|&b| b == 0).next().unwrap_or_default()
    }
    pub fn name(&self) -> &[u8] {
        self.text(4)
    }
    pub fn memory(&self) -> u32 {
        at(&self.0, 188)
    }
    pub fn registers(&self) -> u32 {
        at(&self.0, 192)
    }
}
/// -i.
pub fn driver(tool: &mut Tool) -> Result<()> {
    let d = Driver::read(tool, 71)?;
    let mut text = vec![];
    for (title, offset) in [
        ("driver", 4),
        ("version", 36),
        ("firmware-version", 68),
        ("expansion-rom-version", 132),
        ("bus-info", 100),
    ] {
        text.extend([title.as_bytes(), b": ", d.text(offset), b"\n"].concat())
    }
    for (title, offset) in [
        ("statistics", 180),
        ("test", 184),
        ("eeprom-access", 188),
        ("register-dump", 192),
        ("priv-flags", 176),
    ] {
        let has = if at(&d.0, offset) != 0 { "yes" } else { "no" };
        text.extend(format!("supports-{title}: {has}\n").bytes())
    }
    tool.out.write_all(&text)
}
/// -P. The kernel tells the address with a link's others: rtnetlink(7).
pub fn permanent(tool: &mut Tool) -> Result<()> {
    const GET_LINK: u16 = 18;
    const NAME: u16 = 3;
    const WANTED: u16 = 29;
    /// Leave out the counters.
    const BRIEF: u32 = 8;
    const PERMANENT: u16 = 54;
    let hex = |a: &[u8]| a.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":");
    if tool.all {
        let mut r = Request::new(GET_LINK, DUMP, &[0; 16]);
        r.u32(WANTED, BRIEF);
        for m in tool.net.ask(Netlink::Route, r)?.check()? {
            let a = Attrs::parse(m.body.get(16..).unwrap_or_default())?;
            if let (Some(name), Some(address)) = (a.text(NAME), a.get(PERMANENT)) {
                let name = String::from_utf8_lossy(name);
                writeln!(tool.out, "Permanent address of {name}: {}", hex(address))?
            }
        }
        return Ok(());
    }
    let address = if tool.number()?.is_some() {
        let mut r = Request::new(GET_LINK, 0, &[0; 16]);
        r.name(NAME, &tool.dev);
        r.u32(WANTED, BRIEF);
        let answer = tool.net.ask(Netlink::Route, r)?;
        if let Some(e) = answer.error {
            return Err(refuse(refused(&e), 1));
        }
        let body = answer.messages.first().and_then(|m| m.body.get(16..));
        let a = Attrs::parse(body.unwrap_or_default())?;
        a.get(PERMANENT).map(<[u8]>::to_vec)
    } else {
        let mut data = record(&[call::PERMANENT, 32], 40);
        run(tool, &mut data, "Cannot read permanent address", 255)?;
        let n = (at(&data, 4) as usize).min(32);
        // An address of zeros says that there is none.
        let address = data[8..8 + n].to_vec();
        Some(address).filter(|a| a.iter().any(|b| *b != 0))
    };
    match address {
        Some(a) => {
            let start = if a.is_empty() { "" } else { " " };
            writeln!(tool.out, "Permanent address:{start}{}", hex(&a))
        }
        None => writeln!(tool.out, "Permanent address: not set"),
    }
}
/// -r.
pub fn restart(tool: &mut Tool, words: Words) -> Result<()> {
    no_words(words)?;
    let mut data = record(&[call::RESTART], 8);
    run(tool, &mut data, "Cannot restart autonegotiation", 255)
}
/// -p [SECONDS]: blink a light on the port.
pub fn identify(tool: &mut Tool, words: Words) -> Result<()> {
    let seconds = match words {
        [] => 0,
        [n] => number_to(n, i32::MAX as u32).ok_or_else(|| usage(""))?,
        _ => return Err(usage("")),
    };
    let mut data = record(&[call::IDENTIFY, seconds], 8);
    run(tool, &mut data, "Cannot identify NIC", 255)
}
/// -t.
pub fn test(tool: &mut Tool, words: Words) -> Result<()> {
    const OFFLINE: u32 = 1;
    const FAILED: u32 = 2;
    const EXTERNAL: u32 = 4;
    const EXTERNAL_DONE: u32 = 8;
    let flags = match words {
        [] | [b"offline"] => OFFLINE,
        [b"online"] => 0,
        [b"external_lb"] => OFFLINE | EXTERNAL,
        _ => return Err(usage("")),
    };
    let dev = tool.dev.clone();
    let names = match old::try_strings(tool, &dev, old::TESTS)? {
        Ok(names) => names,
        Err(e) => return Err(refusal("Cannot get strings", &e, 74)),
    };
    let mut data = record(
        &[call::TEST, flags, 0, names.len() as u32],
        16 + 8 * names.len(),
    );
    run(tool, &mut data, "Cannot test", 74)?;
    let flags = at(&data, 4);
    let failed = flags & FAILED != 0;
    let result = if failed { "FAIL" } else { "PASS" };
    let mut text = format!("The test result is {result}\n").into_bytes();
    if flags & EXTERNAL_DONE != 0 {
        text.extend(b"External loopback test was executed\n")
    }
    if !names.is_empty() {
        text.extend(b"The test extra info:\n")
    }
    for (name, value) in names.iter().zip(data[16..].chunks_exact(8)) {
        let value = crate::kernel::number(Some(value)).unwrap_or(0) as i64;
        text.extend(&name[..]);
        text.extend(format!("\t {value}\n").bytes())
    }
    text.push(b'\n');
    tool.out.write_all(&text)?;
    if failed {
        return Err(refuse("", 2));
    }
    Ok(())
}
/// --reset: parts of the device, as `all`, by name, or by their bits.
pub fn reset(tool: &mut Tool, words: Words) -> Result<()> {
    const PARTS: [(&str, u32); 10] = [
        ("mgmt", 1),
        ("irq", 2),
        ("dma", 4),
        ("filter", 8),
        ("offload", 0x10),
        ("mac", 0x20),
        ("phy", 0x40),
        ("ram", 0x80),
        ("ap", 0x100),
        ("dedicated", 0xffff),
    ];
    let mut parts = 0;
    let mut list = words.iter();
    while let Some(word) = list.next() {
        let word = String::from_utf8_lossy(word);
        parts |= match &*word {
            "all" => u32::MAX,
            "flags" => list
                .next()
                .and_then(|n| number_to(n, u32::MAX))
                .ok_or_else(|| usage(""))?,
            name => {
                // The same part of all functions of a device is 16 bits higher.
                let (name, shift) = match name.strip_suffix("-shared") {
                    Some(name) => (name, 16),
                    None => (name, 0),
                };
                let part = PARTS.iter().find(|p| p.0 == name && (shift == 0 || p.1 < 0xffff));
                part.ok_or_else(|| usage(""))?.1 << shift
            }
        }
    }
    if parts == 0 {
        return Err(usage(""));
    }
    writeln!(tool.out, "ETHTOOL_RESET 0x{parts:x}")?;
    let mut data = record(&[call::RESET, parts], 8);
    run(tool, &mut data, "Cannot issue ETHTOOL_RESET", 1)?;
    let left = at(&data, 4);
    writeln!(tool.out, "Components reset:     0x{:x}", parts & !left)?;
    if left != 0 {
        writeln!(tool.out, "Components not reset: 0x{left:x}")?
    }
    Ok(())
}

/// Numbers that a driver lets one tune: the name, its number, and its bytes.
const TUNABLES: [(&str, u32, usize); 4] = [
    ("rx-copybreak", 1, 4),
    ("tx-copybreak", 2, 4),
    ("pfc-prevention-tout", 3, 2),
    ("tx-buf-size", 4, 4),
];
/// The kernel's number for a type of this many bytes.
fn kind(bytes: usize) -> u32 {
    match bytes {
        1 => 1,
        2 => 2,
        _ => 3,
    }
}
fn tunable(call: u32, id: u32, bytes: usize, value: u32) -> Vec<u8> {
    let mut data = record(&[call, id, kind(bytes), bytes as u32], 16);
    // The value is in this machine's order, as short as its type.
    data.extend(match bytes {
        1 => vec![value as u8],
        2 => (value as u16).to_ne_bytes().to_vec(),
        _ => value.to_ne_bytes().to_vec(),
    });
    data
}
fn value(data: &[u8]) -> u32 {
    crate::kernel::number(data.get(16..)).unwrap_or(0) as u32
}
fn known(word: &[u8]) -> Result<(&'static str, u32, usize)> {
    let known = TUNABLES.iter().find(|t| t.0.as_bytes() == word);
    known.copied().ok_or_else(|| usage(""))
}
/// --get-tunable.
pub fn tunables(tool: &mut Tool, words: Words) -> Result<()> {
    let list: Vec<_> = words.iter().map(|w| known(w)).collect::<Result<_>>()?;
    if list.is_empty() {
        return Err(usage(""));
    }
    for (name, id, bytes) in list {
        let mut data = tunable(call::TUNABLE, id, bytes, 0);
        let dev = tool.dev.clone();
        if old::run(tool, &dev, &mut data)?.is_err() {
            return Err(refuse(format!("{name}: Cannot get tunable\n"), 255));
        }
        writeln!(tool.out, "{name}: {}", value(&data))?
    }
    Ok(())
}
/// --set-tunable.
pub fn set_tunables(tool: &mut Tool, words: Words) -> Result<()> {
    if words.is_empty() || words.len() % 2 != 0 {
        return Err(usage(""));
    }
    let mut list = vec![];
    for pair in words.chunks_exact(2) {
        let (name, id, bytes) = known(pair[0])?;
        let most = if bytes == 2 { 0xffff } else { u32::MAX };
        let n = number_to(pair[1], most).ok_or_else(|| usage(""))?;
        list.push((name, tunable(call::TUNABLE_SET, id, bytes, n)))
    }
    for (name, mut data) in list {
        run(tool, &mut data, name, 255)?
    }
    Ok(())
}
/// Tunables of a PHY.
const DOWNSHIFT: (u32, usize, &str) = (1, 1, "PHY downshift count");
const FAST_DOWN: (u32, usize, &str) = (2, 1, "PHY Fast Link Down value");
const ENERGY: (u32, usize, &str) = (3, 2, "PHY Energy Detect Power Down value");
/// The driver's own choice, and that nothing is sent while power is down.
const DEFAULT: u32 = 0xffff;
const SILENT: u32 = 0xfffe;
fn phy(name: &[u8]) -> Result<(u32, usize, &'static str)> {
    match name {
        b"downshift" => Ok(DOWNSHIFT),
        b"fast-link-down" => Ok(FAST_DOWN),
        b"energy-detect-power-down" => Ok(ENERGY),
        _ => Err(usage("")),
    }
}
/// --get-phy-tunable.
pub fn phy_tunable(tool: &mut Tool, words: Words) -> Result<()> {
    let (id, bytes, what) = phy(words.first().ok_or_else(|| usage(""))?)?;
    let mut data = tunable(call::PHY_TUNABLE, id, bytes, 0);
    run(tool, &mut data, &format!("Cannot Get {what}"), 87)?;
    let n = value(&data);
    let line = match (id, n) {
        (1, 0) => "Downshift disabled".into(),
        (1, n) => format!("Downshift count: {n}"),
        (2, 0) => "Fast Link Down enabled".into(),
        (2, 255) => "Fast Link Down disabled".into(),
        (2, n) => format!("Fast Link Down enabled, {n} msecs"),
        (_, 0) => "Energy Detect Power Down: disabled".into(),
        (_, SILENT) => "Energy Detect Power Down: enabled, TX disabled".into(),
        (_, n) => format!("Energy Detect Power Down: enabled, TX {n} msecs"),
    };
    writeln!(tool.out, "{line}")
}
/// --set-phy-tunable.
pub fn set_phy_tunable(tool: &mut Tool, words: Words) -> Result<()> {
    let (Some(name), Some(on)) = (words.first(), words.get(1)) else {
        return Err(usage(""));
    };
    let (id, bytes, what) = phy(name)?;
    let on = match *on {
        b"on" => true,
        b"off" => false,
        _ => return Err(words::usage_after("Invalid boolean")),
    };
    let parameter: &[u8] = if id == 1 { b"count" } else { b"msecs" };
    let given = match words.get(2..) {
        Some([p, n, ..]) if *p == parameter => {
            let n = number(n).filter(|n| *n <= 0xffff || id == 3);
            Some(n.ok_or_else(|| usage(""))?)
        }
        _ => None,
    };
    let n = match (id, on, given) {
        (1, false, Some(_)) => {
            return Err(words::usage_after("'count' may not be set when downshift is off."))
        }
        (1, true, Some(0)) => return Err(words::usage_after("'count' may not be zero.")),
        (1, true, Some(n)) if n > 255 => return Err(usage("")),
        (1, true, n) => n.map_or(255, |n| n as u32),
        (2, false, _) => 255,
        (2, true, Some(n)) if n > 254 => return Err(usage("")),
        (2, true, n) => n.unwrap_or(0) as u32,
        (3, true, None) => DEFAULT,
        (3, true, Some(0)) => SILENT,
        (3, true, Some(n)) if n >= SILENT.into() => {
            return Err(words::usage_after("'msecs' max value is 65533."))
        }
        (3, true, Some(n)) => n as u32,
        _ => 0,
    };
    let mut data = tunable(call::PHY_TUNABLE_SET, id, bytes, n);
    run(tool, &mut data, &format!("Cannot Set {what}"), 87)
}

/// -w: a driver's dump, or what is known of it.
pub fn dump(tool: &mut Tool, words: Words) -> Result<()> {
    let file = match words {
        [] => None,
        [b"data", file] => Some(*file),
        _ => return Err(usage("")),
    };
    let mut data = record(&[call::DUMP_FLAG], 16);
    run(tool, &mut data, "Can not get dump level", 1)?;
    let (version, flag, size) = (at(&data, 4), at(&data, 8), at(&data, 12));
    let Some(file) = file else {
        return writeln!(tool.out, "flag: {flag}, version: {version}, length: {size}");
    };
    let mut data = record(&[call::DUMP_DATA, 0, 0, size], 16 + size as usize);
    run(tool, &mut data, "Can not get dump data", 1)?;
    let end = 16 + (at(&data, 12) as usize).min(size as usize);
    let path = std::path::Path::new(std::ffi::OsStr::from_bytes(file));
    let write = || std::fs::File::create(path)?.write_all(&data[16..end]);
    write().map_err(|e| file_error(file, &e))
}
/// -W N.
pub fn set_dump(tool: &mut Tool, words: Words) -> Result<()> {
    let [flag] = words else {
        return Err(usage(""));
    };
    let flag = number_to(flag, u32::MAX).ok_or_else(|| usage(""))?;
    let mut data = record(&[call::DUMP_SET, 0, flag], 16);
    run(tool, &mut data, "Can not set dump level", 1)
}
/// -f FILE [REGION]: the kernel reads the file, from where it finds firmware.
pub fn flash(tool: &mut Tool, words: Words) -> Result<()> {
    let (file, region) = match words {
        [file] => (*file, 0),
        [file, region] => (*file, number_to(region, u32::MAX).ok_or_else(|| usage(""))?),
        _ => return Err(usage("")),
    };
    if file.len() > 127 {
        return Err(refuse("Filename too long\n", 99));
    }
    let mut data = record(&[call::FLASH, region], 8);
    data.extend(file);
    data.resize(136, 0);
    run(tool, &mut data, "Flashing failed", 255)
}
