//! The command line.
use crate::show::{Kind, Options as Look};
use bu_opt::{Arg, Spec};
use std::{ffi::OsString, os::unix::ffi::OsStrExt};

pub const USAGE: &str = "\
Usage: tcpdump [-AbdDefhIJKlLnNOpqStUvxX#] [ -B size ] [ -c count ] [--count]
		[ -C file_size ] [ -F file ] [ -G seconds ] [ -i interface ]
		[ --immediate-mode ] [ -j tstamptype ] [ -M secret ] [ --number ]
		[ --print ] [ -Q in|out|inout ] [ -r file ] [ -s snaplen ] [ -T type ]
		[ --version ] [ -V file ] [ -w file ] [ -W filecount ]
		[ -y datalinktype ] [ --time-stamp-precision precision ]
		[ --micro ] [ --nano ] [ -z postrotate-command ] [ -Z user ]
		[ expression ]
";
pub const HELP: &str = "
Show the packets of a network interface or of a file, or write them into a file.

Which packets:
  -i, --interface=NAME        capture on this interface, or on any
  -D, --list-interfaces       list the interfaces, and stop
  -r FILE                     read a file, or standard input for -
  -V FILE                     read the files that this file names
  -c COUNT                    stop after this many packets
  -F FILE                     read the expression from a file
  -Q, --direction=WAY         only what comes in, goes out, or both (inout)
  -p, --no-promiscuous-mode   take only what is meant for this host
  -s, --snapshot-length=N     take this many bytes of each packet (262144)
  -B, --buffer-size=KIB       the size of the kernel's buffer
      --immediate-mode        get each packet as soon as it arrives
  -y, --linktype=NAME         take this link type
  -L, --list-data-link-types  list the link types of the interface, and stop
  -I, --monitor-mode          capture all frames of a wireless channel
  -j, --time-stamp-type=NAME  take times from this clock
  -J, --list-time-stamp-types list the clocks of the interface, and stop
  -d                          print the compiled expression, and stop; -dd
                              prints it for C, and -ddd as numbers
  -O, --no-optimize           do not optimize the expression

Writing:
  -w FILE                     write the packets to a file, or - for standard output
      --print                 show the packets too
  -U, --packet-buffered       write each packet at once
  -C SIZE                     start a new file after this many million bytes
  -G SECONDS                  start a new file after this time
  -W COUNT                    keep this many files
  -z COMMAND                  run this command with each finished file
  -Z, --relinquish-privileges=USER  become this user after opening

Showing:
  -A                          print the data as text; -AA with the link header
  -x                          print the data in hex; -xx with the link header
  -X                          print both; -XX with the link header
  -b                          print the AS numbers of BGP with a dot
  -e                          print the link header
  -E KEYS                     decrypt packets of ESP: SPI@ADDRESS ALGORITHM:SECRET
                              or 'file NAME'
  -f                          print foreign addresses as numbers
  -K, --dont-verify-checksums do not check the checksums
  -l                          write each line at once
  -n                          do not look up names of hosts and ports
  -M SECRET                   check the digests of TCP, RSVP, and IS-IS with this secret
  -N                          print only the first part of a host's name
  -q                          print less
  -S, --absolute-tcp-sequence-numbers  print the numbers of TCP as they are
  -t                          no time; -tt seconds since 1970, -ttt since the line
                              before, -tttt with the date, -ttttt since the first
  -T TYPE                     what the data are: aodv, carp, cnfp, domain, pgm, ptp,
                              radius, resp, rtcp, rtp, snmp, someip, tftp, or vxlan
  -v                          print more; -vv and -vvv print still more
  -#, --number                number the packets
      --count                 print only how many packets of a file there are
      --micro, --nano         print micro- or nanoseconds
      --time-stamp-precision=WHAT  micro or nano
  -h, --help                  print this help
      --version               print the version

See pcap-filter(7) for the expression.
";

const VERSION: &str = "version";
pub const TABLE: &[Spec] = &[
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new(VERSION, None, Arg::Flag),
    Spec::new("number", Some('#'), Arg::Flag),
    Spec::new("count", None, Arg::Flag),
    Spec::new("print", None, Arg::Flag),
    Spec::new("micro", None, Arg::Flag),
    Spec::new("nano", None, Arg::Flag),
    Spec::new("buffer-size", Some('B'), Arg::Required),
    Spec::new("list-interfaces", Some('D'), Arg::Flag),
    Spec::new("interface", Some('i'), Arg::Required),
    Spec::new("monitor-mode", Some('I'), Arg::Flag),
    Spec::new("immediate-mode", None, Arg::Flag),
    Spec::new("time-stamp-type", Some('j'), Arg::Required),
    Spec::new("list-time-stamp-types", Some('J'), Arg::Flag),
    Spec::new("dont-verify-checksums", Some('K'), Arg::Flag),
    Spec::new("list-data-link-types", Some('L'), Arg::Flag),
    Spec::new("no-optimize", Some('O'), Arg::Flag),
    Spec::new("no-promiscuous-mode", Some('p'), Arg::Flag),
    Spec::new("direction", Some('Q'), Arg::Required),
    Spec::new("absolute-tcp-sequence-numbers", Some('S'), Arg::Flag),
    Spec::new("snapshot-length", Some('s'), Arg::Required),
    Spec::new("time-stamp-precision", None, Arg::Required),
    Spec::new("packet-buffered", Some('U'), Arg::Flag),
    Spec::new("linktype", Some('y'), Arg::Required),
    Spec::new("relinquish-privileges", Some('Z'), Arg::Required),
    Spec::short_only("a", 'a'),
    Spec::short_only("A", 'A'),
    Spec::short_only("b", 'b'),
    Spec::short_value("c", 'c'),
    Spec::short_value("C", 'C'),
    Spec::short_only("d", 'd'),
    Spec::short_only("e", 'e'),
    Spec::short_value("E", 'E'),
    Spec::short_only("f", 'f'),
    Spec::short_value("F", 'F'),
    Spec::short_value("G", 'G'),
    Spec::short_only("H", 'H'),
    Spec::short_only("l", 'l'),
    Spec::short_value("m", 'm'),
    Spec::short_value("M", 'M'),
    Spec::short_only("n", 'n'),
    Spec::short_only("N", 'N'),
    Spec::short_only("q", 'q'),
    Spec::short_value("r", 'r'),
    Spec::short_only("t", 't'),
    Spec::short_value("T", 'T'),
    Spec::short_only("u", 'u'),
    Spec::short_only("v", 'v'),
    Spec::short_value("V", 'V'),
    Spec::short_value("w", 'w'),
    Spec::short_value("W", 'W'),
    Spec::short_only("x", 'x'),
    Spec::short_only("X", 'X'),
    Spec::short_value("z", 'z'),
];
/// Options of the original that are refused, and that the help does not name.
#[cfg(test)]
const REFUSED: [&str; 4] = ["-H", "-m", "-u", "-a"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Way {
    In,
    Out,
    Both,
}

#[derive(Default)]
pub struct Settings {
    pub look: Look,
    pub interface: Option<Vec<u8>>,
    pub read: Option<OsString>,
    pub list: Option<OsString>,
    pub write: Option<OsString>,
    pub expression: Vec<u8>,
    pub from_file: Option<OsString>,
    pub count: Option<u64>,
    pub only_count: bool,
    pub print: bool,
    /// The number of `-d`.
    pub dump: u8,
    pub plain_filter: bool,
    pub line_by_line: bool,
    pub packet_by_packet: bool,
    pub file_size: Option<u64>,
    pub seconds: Option<u64>,
    pub files: Option<u32>,
    pub command: Option<OsString>,
    pub user: Option<OsString>,
    pub link: Option<u16>,
    pub snap: Option<usize>,
    pub buffer: Option<usize>,
    pub way: Option<Way>,
    pub modest: bool,
    pub immediate: bool,
    pub monitor: bool,
    pub clock: Option<Vec<u8>>,
    pub list_interfaces: bool,
    pub list_links: bool,
    pub list_clocks: bool,
    pub foreign: bool,
    /// `-E`.
    pub keys: Option<OsString>,
}

pub enum Asked {
    Help,
    Version,
    Run(Box<Settings>),
}
pub enum Wrong {
    /// A mistake in the options themselves, after which the usage helps.
    Usage(OsString),
    Value(String),
}

fn said(value: &OsString) -> String {
    bu_diag::option_value(value).to_string()
}
fn number(value: &OsString) -> Option<i64> {
    let text = value.to_str()?.trim_start();
    text.strip_prefix('+').unwrap_or(text).parse().ok()
}

pub fn read(args: &[OsString]) -> Result<Asked, Wrong> {
    let parsed = bu_opt::getopt_native(TABLE, args).map_err(Wrong::Usage)?;
    let mut s = Settings::default();
    let look = &mut s.look;
    let wrong = |text: String| Err(Wrong::Value(text));
    for option in &parsed.options {
        let value = option.value.map(OsString::from).unwrap_or_default();
        let more = |n: &mut u8| *n = n.saturating_add(1);
        match option.name {
            "help" => return Ok(Asked::Help),
            VERSION => return Ok(Asked::Version),
            "number" => look.number = true,
            "count" => s.only_count = true,
            "print" => s.print = true,
            "micro" => look.nano = false,
            "nano" => look.nano = true,
            "time-stamp-precision" => match value.as_bytes().to_ascii_lowercase().as_slice() {
                b"micro" => look.nano = false,
                b"nano" => look.nano = true,
                _ => return wrong("unsupported time stamp precision".into()),
            },
            "buffer-size" => match number(&value) {
                Some(n @ 1..=2_097_151) => s.buffer = Some(n as usize * 1024),
                _ => return wrong(format!("invalid packet buffer size {}", said(&value))),
            },
            "list-interfaces" => s.list_interfaces = true,
            "interface" => s.interface = Some(value.as_bytes().to_vec()),
            "monitor-mode" => s.monitor = true,
            "immediate-mode" => s.immediate = true,
            "time-stamp-type" => match value.as_bytes() {
                b"host"
                | b"host_lowprec"
                | b"host_hiprec"
                | b"adapter"
                | b"adapter_unsynced"
                | b"host_hiprec_unsynced" => s.clock = Some(value.as_bytes().to_vec()),
                _ => return wrong(format!("invalid time stamp type {}", said(&value))),
            },
            "list-time-stamp-types" => s.list_clocks = true,
            "dont-verify-checksums" => look.no_sums = true,
            "list-data-link-types" => s.list_links = true,
            "no-optimize" => s.plain_filter = true,
            "no-promiscuous-mode" => s.modest = true,
            "direction" => match value.as_bytes().to_ascii_lowercase().as_slice() {
                b"in" => s.way = Some(Way::In),
                b"out" => s.way = Some(Way::Out),
                b"inout" => s.way = Some(Way::Both),
                _ => return wrong(format!("unknown capture direction '{}'", said(&value))),
            },
            "absolute-tcp-sequence-numbers" => look.absolute = true,
            "snapshot-length" => match number(&value) {
                Some(0) => s.snap = Some(crate::MAX_LENGTH),
                Some(n) if (1..=crate::MAX_LENGTH as i64).contains(&n) => s.snap = Some(n as usize),
                _ => {
                    return wrong(format!(
                        "invalid snaplen {} (must be >= 0 and <= 262144)",
                        said(&value)
                    ));
                }
            },
            "packet-buffered" => s.packet_by_packet = true,
            "linktype" => match crate::links::number(value.as_bytes()) {
                Some(link) => s.link = Some(link),
                None => return wrong(format!("invalid data link type {}", said(&value))),
            },
            "relinquish-privileges" => s.user = Some(value),
            // `-a` has shown nothing for a long time.
            "a" | "b" => look.as_dots |= option.name == "b",
            "A" => more(&mut look.ascii),
            "c" => match number(&value) {
                Some(n) if n > 0 => s.count = Some(n as u64),
                _ => return wrong(format!("invalid packet count {}", said(&value))),
            },
            "C" => match number(&value) {
                Some(n) if n > 0 => s.file_size = Some((n as u64).saturating_mul(1_000_000)),
                _ => return wrong(format!("invalid file size {}", said(&value))),
            },
            "d" => more(&mut s.dump),
            "e" => look.ether = true,
            "f" => s.foreign = true,
            "F" => s.from_file = Some(value),
            "G" => match number(&value) {
                Some(n) if n >= 0 => s.seconds = Some(n as u64).filter(|n| *n > 0),
                None => s.seconds = None,
                _ => return wrong(format!("invalid number of seconds {}", said(&value))),
            },
            "E" => s.keys = Some(value),
            "H" => {
                return wrong("cannot detect draft mesh headers: option -H is not supported".into())
            }
            "M" => look.secret = Some(value.into_encoded_bytes()),
            "u" => return wrong("NFS handles are not shown: option -u is not supported".into()),
            "l" => s.line_by_line = true,
            // The original does the same when it was built without the library that reads modules.
            "m" => {
                use std::io::Write;
                let _ = writeln!(
                    bu_sys::messages(),
                    "tcpdump: ignoring option '-m {}' (no libsmi support)",
                    said(&value)
                );
            }
            "n" => more(&mut look.numeric),
            "N" => look.no_domain = true,
            "q" => look.quiet = true,
            "r" => s.read = Some(value),
            "t" => more(&mut look.times),
            "T" => match Kind::named(value.as_bytes()) {
                Some(kind) => look.kind = Some(kind),
                None => return wrong(format!("unknown packet type '{}'", said(&value))),
            },
            "v" => more(&mut look.verbose),
            "V" => s.list = Some(value),
            "w" => s.write = Some(value),
            "W" => match number(&value) {
                Some(n) if n > 0 && n <= i32::MAX.into() => s.files = Some(n as u32),
                _ => return wrong(format!("invalid number of output files {}", said(&value))),
            },
            "x" => more(&mut look.hex),
            "X" => more(&mut look.both),
            "z" => s.command = Some(value),
            _ => {}
        }
    }
    if s.look.times > 5 {
        return wrong("only -t, -tt, -ttt, -tttt and -ttttt are supported".into());
    }
    if s.foreign && (s.read.is_some() || s.list.is_some()) {
        return wrong("-f can not be used with -V or -r".into());
    }
    if s.read.is_some() && s.list.is_some() {
        return wrong("-V and -r are mutually exclusive.".into());
    }
    // A live capture prints its count on standard error alone.
    let counts = s.only_count && (s.read.is_some() || s.list.is_some());
    if s.write.as_ref().is_some_and(|name| name == "-") && (s.print || counts) {
        let option = if s.print { "--print" } else { "--count" };
        return wrong(format!(
            "{option} can not be used with '-w -': both write to standard output"
        ));
    }
    for (i, word) in parsed.operands.iter().enumerate() {
        if i > 0 {
            s.expression.push(b' ');
        }
        s.expression.extend(word.as_bytes());
    }
    Ok(Asked::Run(Box::new(s)))
}

#[test]
fn help_names_every_option() {
    let missing: Vec<_> = bu_opt::unlisted(TABLE, HELP)
        .into_iter()
        .filter(|o| !REFUSED.contains(&o.as_str()))
        .collect();
    assert!(missing.is_empty(), "{missing:?}");
}
