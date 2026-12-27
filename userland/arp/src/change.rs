//! Adding and deleting entries: arp(7), SIOCSARP and SIOCDARP.
use super::*;

/// The flags of arp(7) that a word sets.
const COMPLETE: u32 = 0x2;
const PERMANENT: u32 = 0x4;
const PUBLIC: u32 = 0x8;
const TRAILERS: u32 = 0x10;
const NO_PUBLIC: u32 = 0x40;
const ENOENT: i32 = 2;
const ENXIO: i32 = 6;

fn trace(o: &Options, text: &[u8]) -> Result<()> {
    if o.verbose {
        io::stderr().write_all(&[text, b"\n"].concat())?
    }
    Ok(())
}
/// The kernel's refusal, in the reference's words.
fn refused(what: &str, e: io::Error) -> io::Error {
    match e.raw_os_error() {
        Some(errno) => said(&[what.as_bytes(), b": ", kernel::strerror(errno).as_bytes()]),
        None => e,
    }
}
/// The words after a host, which change the entry.
fn words<'a>(
    n: &Net,
    request: &mut NeighborRequest<'a>,
    list: &[&'a [u8]],
    mut each: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let mut list = list.iter().copied();
    while let Some(word) = list.next() {
        each(word)?;
        let mut value = || {
            let word = word.escape_ascii();
            let missing = || mistake(&format!("`{word}' needs a value"));
            list.next().ok_or_else(missing)
        };
        match word {
            b"temp" => request.flags &= !PERMANENT,
            b"pub" => request.flags |= PUBLIC,
            b"priv" => request.flags &= !PUBLIC,
            b"trail" => request.flags |= TRAILERS,
            b"dontpub" => request.flags |= NO_PUBLIC,
            b"dev" => request.device = Some(value()?),
            b"netmask" => request.mask = Some(host(n, value()?)?),
            _ => {
                let word = word.escape_ascii();
                return Err(mistake(&format!("`{word}' is not a word of an entry")));
            }
        }
    }
    Ok(())
}

/// Six octets, as pairs of digits or with colons between them.
fn ethernet(word: &[u8]) -> Option<[u8; 6]> {
    let mut octets = vec![];
    for part in word.split(|&b| b == b':') {
        let pairs = match part.len() {
            0 => return None,
            1 => vec![part],
            n if n % 2 == 0 => part.chunks(2).collect(),
            _ => return None,
        };
        for pair in pairs {
            let mut digits = pair.iter().map(|&b| char::from(b).to_digit(16));
            octets.push(digits.try_fold(0, |n, d| Some(n * 16 + d? as u8))?)
        }
    }
    octets.try_into().ok()
}

pub fn set(n: &mut Net, o: &Options, list: &[&[u8]]) -> Result<()> {
    let (&name, rest) = list
        .split_first()
        .ok_or_else(|| said(&[b"arp: need host name"]))?;
    let ip = host(n, name)?;
    let (&address, rest) = rest
        .split_first()
        .ok_or_else(|| said(&[b"arp: need hardware address"]))?;
    let mut hardware = [0; 14];
    let kind = if o.use_device {
        let found = n.hardware(address).map_err(|e| match e.raw_os_error() {
            Some(errno) => {
                let why = kernel::strerror(errno);
                let what = b"arp: cant get HW-Address for `";
                said(&[what, address, b"': ", why.as_bytes(), b"."])
            }
            None => e,
        })?;
        hardware = found.1;
        if found.0 == ETHER {
            let text = hardware[..6].iter().map(|b| format!("{b:02x}"));
            let text = text.collect::<Vec<_>>().join(":");
            let end = format!("' has HW address ether `{text}'.");
            trace(o, &[b"arp: device `", address, end.as_bytes()].concat())?
        }
        found.0
    } else {
        let kind = o.kind.unwrap_or(ETHER);
        if kind != ETHER {
            return Err(said(&[
                b"arp: only the address of an ether type can be set",
            ]));
        }
        let octets = ethernet(address);
        let octets = octets.ok_or_else(|| said(&[b"arp: invalid hardware address"]))?;
        hardware[..6].copy_from_slice(&octets);
        kind
    };
    let mut request = NeighborRequest {
        hardware,
        flags: COMPLETE | PERMANENT,
        device: o.device,
        ..NeighborRequest::new(ip, kind)
    };
    words(n, &mut request, rest, |_| Ok(()))?;
    trace(o, b"arp: SIOCSARP()")?;
    n.set_neighbor(&request).map_err(|e| refused("SIOCSARP", e))
}

pub fn delete(n: &mut Net, o: &Options, list: &[&[u8]], w: &mut dyn Write) -> Result<()> {
    let (&name, rest) = list
        .split_first()
        .ok_or_else(|| said(&[b"arp: need host name"]))?;
    let mut request = NeighborRequest {
        device: o.device,
        ..NeighborRequest::new(host(n, name)?, ETHER)
    };
    words(n, &mut request, rest, |word| {
        trace(o, &[b"args=", word].concat())
    })?;
    // An address that this host answers for is in a table of its own.
    let tries = [(0, "SIOCDARP(dontpub)"), (PUBLIC, "SIOCDARP(pub)")];
    for (flag, what) in tries {
        if request.flags & PUBLIC != flag {
            continue;
        }
        trace(o, &[b"arp: ", what.as_bytes()].concat())?;
        match n.delete_neighbor(&request) {
            Ok(()) => return Ok(()),
            Err(e) if matches!(e.raw_os_error(), Some(ENOENT | ENXIO)) => request.flags |= PUBLIC,
            Err(e) => return Err(refused(what, e)),
        }
    }
    w.write_all(b"No ARP entry for ")?;
    w.write_all(name)?;
    writeln!(w)?;
    w.flush()?;
    Err(refuse("", 255))
}

/// A host and its hardware address, in either order (ethers(5) has the address
/// first), and any words, on each line. A line that fails is named, and the rest
/// are still read.
pub fn file(n: &mut Net, o: &Options, list: &[&[u8]]) -> Result<()> {
    let (name, path) = match list {
        [] => (&b"/etc/ethers"[..], n.root.join("etc/ethers")),
        [name] => (*name, OsStr::from_bytes(name).into()),
        _ => return Err(mistake("one file at a time")),
    };
    let data = read(path);
    let data = data.map_err(|_| said(&[b"arp: cannot open etherfile ", name, b" !"]))?;
    let text = data.strip_suffix(b"\n").unwrap_or(&data);
    for (i, line) in text.split(|&b| b == b'\n').enumerate() {
        let why = |what: &str| {
            let what = format!("arp: {what} on line {} of etherfile ", i + 1);
            io::stderr().write_all(&[what.as_bytes(), name, b" !\n"].concat())
        };
        if !data.is_empty() {
            trace(o, &[b">> ", line].concat())?
        }
        let mut words: Vec<_> = fields(line).collect();
        if words.is_empty() || line.first() == Some(&b'#') {
            continue;
        }
        if words.len() < 2 {
            why("format error")?;
            continue;
        }
        if words[0].contains(&b':') {
            words.swap(0, 1)
        }
        let Err(e) = set(n, o, &words) else { continue };
        match e.get_ref().and_then(|x| x.downcast_ref::<Refusal>()) {
            Some(r) if r.status == 255 => io::stderr().write_all(&r.text)?,
            // A mistake in the words ends the run, as in the reference.
            Some(_) => {
                why("cannot set entry")?;
                return Err(e);
            }
            None => return Err(e),
        }
        why("cannot set entry")?
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::ethernet;

    #[test]
    fn an_address_has_six_octets() {
        let read = |s: &str| ethernet(s.as_bytes());
        for text in ["2:0:0:0:a:F", "020000000a0f", "02000000:0a:f"] {
            assert_eq!(read(text), Some([2, 0, 0, 0, 10, 15]), "{text}");
        }
        for text in [
            "",
            "2",
            "02:00:00:00:00",
            "02:00:00:00:00:03:",
            "02:00:00:00:00:003",
        ] {
            assert_eq!(read(text), None, "{text}");
        }
        assert_eq!(read("02:00:00:00:00:03:04"), None);
        assert_eq!(read("+2:0:0:0:0:3"), None);
    }
}
