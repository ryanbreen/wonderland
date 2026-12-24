//! arp(8): the kernel's table of IPv4 neighbors, from proc_pid_net(5), and the
//! requests of arp(7) that change it.
#![forbid(unsafe_code)]
mod change;

use bu_netcfg::*;
use bu_opt::{Arg, Spec};
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::net::Ipv4Addr as Ip;
use std::os::unix::ffi::OsStrExt;
use std::time::Duration;

const HELP: &str = "Usage: arp [-vn] [-H TYPE] [-i IFACE] [-a] [HOST]
       arp [-v] [-i IFACE] -d HOST [WORD]...
       arp [-v] [-i IFACE] -s HOST HWADDR [WORD]...
       arp [-v] [-i IFACE] -Ds HOST IFACE [WORD]...
       arp [-vD] [-i IFACE] -f [FILE]
Show the kernel's table of IPv4 neighbors, or change it.
  -a, --display         show a sentence for each entry
  -e                    show a table, as without it
  -s, --set             add the entry of HOST, or replace it
  -d, --delete          delete the entry of HOST
  -f, --file            add the entries of FILE, or of /etc/ethers: on each line
                        a host, its address, and any words
  -i, --device IFACE    use the entries of one interface
  -D, --use-device      take the address of an interface in place of HWADDR
  -n, --numeric         show addresses in place of names
  -v, --verbose         also count the entries, or say what is done
  -H, -t, --hw-type TYPE
                        the type of the hardware address: ether by default
  -A, -p, --protocol FAMILY
                        the address family: only inet
  -N, --symbolic        accepted, and not supported
  -V, --version         show the version
  -h, --help            show this text
Words for -s, -d, and the lines of a file:
  temp                  an entry that the kernel may forget
  pub                   an address that this host answers for
  priv                  no such address, as without it
  dev IFACE             the interface
  netmask MASK          the mask, which must be 255.255.255.255
  trail, dontpub        set a flag that Linux ignores, or refuses";

const TABLE: &[Spec] = &[
    Spec::new("version", Some('V'), Arg::Flag),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("numeric", Some('n'), Arg::Flag),
    Spec::new("symbolic", Some('N'), Arg::Flag),
    Spec::new("delete", Some('d'), Arg::Flag),
    Spec::new("display", Some('a'), Arg::Flag),
    Spec::short_only("table", 'e'),
    Spec::new("file", Some('f'), Arg::Flag),
    Spec::new("set", Some('s'), Arg::Flag),
    Spec::new("protocol", Some('A'), Arg::Required),
    Spec::short_value("protocol", 'p'),
    Spec::new("hw-type", Some('H'), Arg::Required),
    Spec::short_value("hw-type", 't'),
    Spec::new("device", Some('i'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("use-device", Some('D'), Arg::Flag),
];

/// How long a name server has to name one address.
const NAME_WAIT: Duration = Duration::from_secs(2);

pub fn main(args: impl Iterator<Item = OsString>) -> std::process::ExitCode {
    entry("arp", env!("CARGO_PKG_VERSION"), HELP, args, run)
}
/// Refuse with one line, as a mistake in the words.
fn mistake(text: &str) -> io::Error {
    let more = "Try 'arp --help' for more information.";
    refuse(format!("arp: {text}\n{more}\n"), 3)
}
fn said(parts: &[&[u8]]) -> io::Error {
    refuse([&parts.concat()[..], b"\n"].concat(), 255)
}

pub(crate) const ETHER: u16 = 1;
/// The number of a hardware type that has neighbors (the rust-lang libc crate's
/// ARPHRD constants).
fn hardware(name: &[u8]) -> Result<u16> {
    Ok(match name {
        b"netrom" => 0,
        b"ether" => ETHER,
        b"ax25" => 3,
        b"arcnet" => 7,
        b"dlci" => 15,
        b"eui64" => 27,
        b"rose" => 149,
        b"x25" => 271,
        b"fddi" => 774,
        b"hippi" => 780,
        b"ash" => 781,
        b"irda" => 783,
        b"unspec" | b"loop" | b"slip" | b"cslip" | b"slip6" | b"cslip6" | b"adaptive" | b"ppp"
        | b"hdlc" | b"lapb" | b"frad" => {
            let why = b": hardware type without ARP support.";
            return Err(said(&[b"arp: ", name, why]));
        }
        _ => return Err(said(&[b"arp: ", name, b": unknown hardware type."])),
    })
}
fn family(name: &[u8]) -> Result<()> {
    let known = [
        &b"unspec"[..],
        b"unix",
        b"inet6",
        b"ax25",
        b"netrom",
        b"rose",
        b"ipx",
        b"ddp",
        b"ec",
        b"x25",
    ];
    match name {
        b"inet" => Ok(()),
        _ if known.contains(&name) => {
            Err(said(&[b"arp: ", name, b": kernel only supports 'inet'."]))
        }
        _ => Err(said(&[b"arp: ", name, b": unknown address family."])),
    }
}
/// The address of a host's name or number.
fn host(n: &Net, word: &[u8]) -> Result<Ip> {
    if word == b"default" {
        return Ok(Ip::UNSPECIFIED);
    }
    n.host_v4(word).ok_or_else(|| {
        let number = word.iter().all(|b| b.is_ascii_digit() || *b == b'.');
        let why: &[u8] = if number || word.iter().any(|b| b"/#".contains(b)) {
            b": Unknown host"
        } else {
            b": Host name lookup failure"
        };
        said(&[word, why])
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Work {
    Show,
    Set,
    Delete,
    File,
}
#[derive(Default)]
struct Options<'a> {
    all: bool,
    numeric: bool,
    verbose: bool,
    use_device: bool,
    device: Option<&'a [u8]>,
    kind: Option<u16>,
}

fn run(n: &mut Net, a: Args, w: &mut dyn Write) -> Result<()> {
    let args: Vec<_> = a.iter().map(|a| OsStr::from_bytes(a).to_owned()).collect();
    let parsed = bu_opt::getopt_native(TABLE, &args).map_err(|e| {
        let more = b"\nTry 'arp --help' for more information.\n";
        refuse([b"arp: ", e.as_bytes(), more].concat(), 3)
    })?;
    let mut o = Options::default();
    let mut work = Work::Show;
    let mut symbolic = false;
    for option in &parsed.options {
        let value = option.value.unwrap_or_default().as_bytes();
        match option.name {
            "help" => return writeln!(w, "{HELP}"),
            "version" => {
                let line = bu_diag::version_line("arp", env!("CARGO_PKG_VERSION"));
                return writeln!(w, "{line}");
            }
            "display" => o.all = true,
            "numeric" => o.numeric = true,
            "verbose" => o.verbose = true,
            "use-device" => o.use_device = true,
            "symbolic" => symbolic = true,
            // The last of these holds.
            "set" => work = Work::Set,
            "delete" => work = Work::Delete,
            "file" => work = Work::File,
            "protocol" => family(value)?,
            "hw-type" => o.kind = Some(hardware(value)?),
            "device" => o.device = Some(value),
            _ => (),
        }
    }
    let words: Vec<_> = parsed.operands.iter().map(|w| w.as_bytes()).collect();
    match work {
        Work::Show => show(n, &o, words.first().copied(), w)?,
        Work::Set => change::set(n, &o, &words)?,
        Work::Delete => change::delete(n, &o, &words, w)?,
        Work::File => change::file(n, &o, &words)?,
    }
    if symbolic {
        w.flush()?;
        io::stderr().write_all(b"arp: -N not yet supported.\n")?
    }
    Ok(())
}

fn show(n: &Net, o: &Options, name: Option<&[u8]>, w: &mut dyn Write) -> Result<()> {
    const COMPLETE: u32 = 0x2;
    const PERMANENT: u32 = 0x4;
    const PUBLIC: u32 = 0x8;
    let only = name.map(|word| host(n, word)).transpose()?;
    let names = if o.numeric {
        Names::numeric()
    } else {
        Names::load(n, |ip| bu_dns::name_of(ip, NAME_WAIT))?
    };
    let (mut entries, mut found) = (0, 0);
    for line in lines(&n.table("arp")?).skip(1) {
        let r = Neighbor::parse(line)?;
        entries += 1;
        if o.device.is_some_and(|d| r.dev != d)
            || only.is_some_and(|ip| r.ip != ip)
            || o.kind.is_some_and(|k| r.kind != k.into())
        {
            continue;
        }
        found += 1;
        let name = names.host(r.ip.into());
        let complete = r.flags & COMPLETE != 0;
        let public = r.flags & PUBLIC != 0;
        let permanent = r.flags & PERMANENT != 0;
        let mut row = vec![];
        if o.all {
            row.extend(name.as_deref().unwrap_or(b"?"));
            row.extend(format!(" ({}) at ", r.ip).into_bytes());
            if complete {
                row.extend(r.mac);
                row.extend(b" [ether]")
            } else {
                let what: &[u8] = if public {
                    b"<from_interface>"
                } else {
                    b"<incomplete>"
                };
                row.extend(what)
            }
            for (set, word) in [(permanent, &b" PERM"[..]), (public, b" PUB")] {
                if set {
                    row.extend(word)
                }
            }
            row.extend(b" on ")
        } else {
            if found == 1 {
                writeln!(w, "Address                  HWtype  HWaddress           Flags Mask            Iface")?;
            }
            let name = name.unwrap_or_else(|| r.ip.to_string().into());
            padded(&mut row, &name[..name.len().min(23)], 25)?;
            if complete || public {
                let (kind, address) = if complete {
                    (&b"ether"[..], r.mac)
                } else {
                    (&b"*"[..], &b"<from_interface>"[..])
                };
                padded(&mut row, kind, 8)?;
                padded(&mut row, address, 20)?;
                let flags: Vec<u8> = [(complete, b'C'), (permanent, b'M'), (public, b'P')]
                    .iter()
                    .filter(|f| f.0)
                    .map(|f| f.1)
                    .collect();
                padded(&mut row, &flags, 22)?
            } else {
                padded(&mut row, b"        (incomplete)", 50)?
            }
        }
        row.extend(r.dev);
        row.push(b'\n');
        w.write_all(&row)?
    }
    if o.verbose {
        let skipped = entries - found;
        writeln!(w, "Entries: {entries}\tSkipped: {skipped}\tFound: {found}")?
    }
    if found == 0 {
        match (name, only) {
            (Some(name), Some(ip)) if !o.all => {
                w.write_all(name)?;
                writeln!(w, " ({ip}) -- no entry")?
            }
            _ if only.is_some() || o.device.is_some() || o.kind.is_some() => {
                writeln!(w, "arp: in {entries} entries no match found.")?
            }
            _ => (),
        }
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn help_names_every_option() {
    assert_eq!(bu_opt::unlisted(TABLE, HELP), Vec::<String>::new());
}
