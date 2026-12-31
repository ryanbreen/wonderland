//! timedatectl over D-Bus, where systemd runs: org.freedesktop.timedate1(5) has the clock,
//! org.freedesktop.timesync1(5) the client of network time, and org.freedesktop.network1(5) the
//! servers of an interface.
use crate::{truth, zone, zones, State, ZONES};
use bu_dbus::{Error, Link, Object, Place, Properties, Value, Watch};
use bu_opt::{Arg, Spec};
use bu_service::{length, safe, Program};
use bu_time::Zone;
use std::{
    ffi::OsString,
    io::{self, IsTerminal, Write},
    net::{Ipv4Addr, Ipv6Addr},
    path::Path,
    process::ExitCode,
};

const HELP: &str = "\
Usage: timedatectl [OPTION]... [COMMAND]
Show and set the clock, the time zone, and network time.

  status                the clock and its settings, as without a command
  show                  the same as properties for scripts
  set-time TIME         set the clock, as to \"2026-12-30 18:17:16\"
  set-timezone ZONE     set the time zone of the system
  list-timezones        the time zones that are installed
  set-local-rtc BOOL    keep local time in the hardware clock, or UTC
  set-ntp BOOL          turn network time on or off

  timesync-status       what the client of network time does
  show-timesync         the same as properties for scripts
  ntp-servers INTERFACE SERVER...  set the time servers of an interface
  revert INTERFACE      take its own time servers again

  -p, --property=NAME   show only these properties, and -P NAME only the value
      --value           no names before the values
  -a, --all             also empty properties
      --adjust-system-clock  set-local-rtc sets the clock from the hardware clock
      --monitor         timesync-status goes on, and shows each change
      --no-pager        no pager
      --no-ask-password  do not ask for a password
  -H, --host=HOST       do it on another machine, over ssh(1)
  -M, --machine=NAME    do it in a container that systemd-machined(8) knows
  -h, --help
      --version
";

const PROGRAM: Program = Program {
    name: "timedatectl",
    version: env!("CARGO_PKG_VERSION"),
    help: HELP,
    options: &[
        Spec::new("property", Some('p'), Arg::Required),
        Spec::short_value("P", 'P'),
        Spec::new("value", None, Arg::Flag),
        Spec::new("all", Some('a'), Arg::Flag),
        Spec::new("adjust-system-clock", None, Arg::Flag),
        Spec::new("monitor", None, Arg::Flag),
        Spec::new("no-pager", None, Arg::Flag),
        Spec::new("no-ask-password", None, Arg::Flag),
        Spec::new("host", Some('H'), Arg::Required),
        Spec::new("machine", Some('M'), Arg::Required),
        Spec::new("help", Some('h'), Arg::Flag),
        Spec::new("version", None, Arg::Flag),
    ],
    foreign: &[],
    refused: &[],
    verbs: &[
        ("status", 0, 0),
        ("show", 0, 0),
        ("set-time", 1, 1),
        ("set-timezone", 1, 1),
        ("list-timezones", 0, 0),
        ("set-local-rtc", 1, 1),
        ("set-ntp", 1, 1),
        ("timesync-status", 0, 0),
        ("show-timesync", 0, 0),
        ("ntp-servers", 2, usize::MAX),
        ("revert", 1, 1),
    ],
};

const CLOCK: Object = Object {
    at: "org.freedesktop.timedate1",
    path: "/org/freedesktop/timedate1",
    interface: "org.freedesktop.timedate1",
};
const CLIENT: Object = Object {
    at: "org.freedesktop.timesync1",
    path: "/org/freedesktop/timesync1",
    interface: "org.freedesktop.timesync1.Manager",
};
const NETWORK: Object = Object {
    at: "org.freedesktop.network1",
    path: "/org/freedesktop/network1",
    interface: "org.freedesktop.network1.Manager",
};
const CHANGES: Watch = Watch {
    of: Object {
        interface: bu_dbus::PROPERTIES,
        ..CLIENT
    },
    below: false,
};

fn wrong<T>(text: impl AsRef<str>) -> Result<T, ExitCode> {
    bu_sys::eprintln!("{}", text.as_ref());
    Err(ExitCode::FAILURE)
}

fn failed<T>(what: &str, e: &Error) -> Result<T, ExitCode> {
    wrong(format!("Failed to {what}: {}", safe(&e.to_string())))
}

pub fn main(args: &[OsString]) -> ExitCode {
    run(args).map_or_else(|status| status, |()| ExitCode::SUCCESS)
}

/// The properties to show, and how.
struct Wanted {
    names: Vec<String>,
    all: bool,
    bare: bool,
}

impl Wanted {
    /// The lines of properties, whose names and values are in their order.
    fn lines(&self, own: Vec<(&str, String)>) -> String {
        let shown = own
            .into_iter()
            .filter(|(name, value)| match &self.names[..] {
                [] => self.all || !value.is_empty(),
                names => names.iter().any(|asked| asked == name),
            });
        shown
            .map(|(name, value)| match self.bare {
                true => value + "\n",
                false => format!("{name}={value}\n"),
            })
            .collect()
    }
}

fn run(args: &[OsString]) -> Result<(), ExitCode> {
    let line = PROGRAM.read(args)?;
    let has = |name| line.options.iter().any(|(option, _)| *option == name);
    let mut place = Place::Here;
    for (name, value) in &line.options {
        match *name {
            "host" => place = Place::Host(value.to_string_lossy().into_owned()),
            "machine" => place = Place::Machine(value.to_string_lossy().into_owned()),
            _ => {}
        }
    }
    let word = line.words.first().map_or("", String::as_str);
    let bad = |what: &str| {
        wrong(format!(
            "Failed to parse {what} '{}': Invalid argument",
            safe(word)
        ))
    };
    let truth = truth(word);
    let time = match line.verb {
        "set-time" => {
            let now = bu_service::now() as i64 * 1000;
            match bu_service::when::parse(word, &zone().1, now) {
                None => return bad("time specification"),
                time => time,
            }
        }
        "set-ntp" if truth.is_none() => return bad("NTP setting"),
        "set-local-rtc" if truth.is_none() => return bad("local RTC setting"),
        _ => None,
    };
    let on = Value::Bool(truth == Some(true));
    let mut link = Link::system(&place).map_err(|why| {
        why.lines()
            .for_each(|line| bu_sys::eprintln!("{}", safe(line)));
        ExitCode::FAILURE
    })?;
    let ask = !has("no-ask-password");
    let asks = line.verb.starts_with("set-") || ["ntp-servers", "revert"].contains(&line.verb);
    if ask && asks {
        link.ask(true);
    }
    let agreed = Value::Bool(ask);
    let mut set = |member, what: &str, mut body: Vec<Value>| {
        body.push(agreed.clone());
        match link.bus.call(CLOCK, member, body) {
            Ok(_) => Ok(()),
            Err(e) => failed(&format!("set {what}"), &e),
        }
    };
    let names = line.options.iter();
    let names = names.filter(|(option, _)| ["property", "P"].contains(option));
    let names = names.flat_map(|(_, value)| {
        let names = value.to_string_lossy().into_owned();
        names.split(',').map(str::to_owned).collect::<Vec<_>>()
    });
    let wanted = Wanted {
        names: names.collect(),
        all: has("all"),
        bare: has("value") || has("P"),
    };
    let text = match line.verb {
        "set-time" => {
            let time = Value::I64(time.unwrap_or_default());
            return set("SetTime", "time", vec![time, Value::Bool(false)]);
        }
        "set-timezone" => return set("SetTimezone", "time zone", vec![word.into()]),
        "set-local-rtc" => {
            let body = vec![on, Value::Bool(has("adjust-system-clock"))];
            return set("SetLocalRTC", "local RTC", body);
        }
        "set-ntp" => return set("SetNTP", "ntp", vec![on]),
        "ntp-servers" | "revert" => return servers(&mut link, line.verb, word, &line.words[1..]),
        "timesync-status" => return client(&mut link, has("monitor")),
        "status" => match link.bus.all(CLOCK) {
            Ok(own) => state(&Properties(own)).status(),
            Err(e) => return failed("query server", &e),
        },
        "show" => match link.bus.all(CLOCK) {
            Ok(own) => {
                let own = Properties(own);
                let here = Zone::load(std::env::var("TZ").ok().as_deref());
                wanted.lines(state(&own).properties(&here.unwrap_or_else(|_| Zone::utc())))
            }
            Err(e) => return failed("query server", &e),
        },
        "show-timesync" => match link.bus.all(CLIENT) {
            Ok(own) => match properties(&Properties(own)) {
                Some(own) => wanted.lines(own),
                None => return wrong("Failed to parse bus message: Invalid argument"),
            },
            Err(e) => return failed("query server", &e),
        },
        _ => match link.bus.call(CLOCK, "ListTimezones", vec![]) {
            Ok(found) => {
                let found = found.first().map(Value::words).unwrap_or_default();
                found.iter().map(|name| safe(name) + "\n").collect()
            }
            // An older service has no list of them.
            Err(e) if e.name() == "UnknownMethod" => {
                let mut found = Vec::new();
                zones(Path::new(ZONES), "", &mut found);
                found.iter().map(|name| format!("{name}\n")).collect()
            }
            Err(e) => return failed("request list of time zones", &e),
        },
    };
    let write = |out: &mut dyn Write| -> io::Result<()> { out.write_all(text.as_bytes()) };
    bu_page::show(!has("no-pager"), write).map_err(|e| bu_sys::finish(PROGRAM.name, Err(e)))
}

fn state(own: &Properties) -> State {
    let name = Some(own.text("Timezone")).filter(|name| !name.is_empty());
    let zone = match name {
        Some(name) => Zone::load(Some(name)).unwrap_or_else(|_| Zone::utc()),
        None => zone().1,
    };
    let now = own.time("TimeUSec").map(|us| us / 1000);
    State {
        zone,
        name: name.map(str::to_owned),
        now: now.unwrap_or_else(bu_service::now),
        hardware: own.time("RTCTimeUSec").map(|us| us / 1000),
        synchronized: own.is("NTPSynchronized"),
        network: own.is("CanNTP").then(|| own.is("NTP")),
        local: own.is("LocalRTC"),
    }
}

/// Set the time servers of an interface, or take them back.
fn servers(link: &mut Link, verb: &str, name: &str, words: &[String]) -> Result<(), ExitCode> {
    let index = match name.parse::<i32>() {
        Ok(index) if index > 0 => index,
        _ => match link.bus.call(NETWORK, "GetLinkByName", vec![name.into()]) {
            Ok(found) => {
                let index = found.first().and_then(Value::signed);
                index.and_then(|i| i32::try_from(i).ok()).unwrap_or(0)
            }
            Err(e) => {
                return failed(&format!("get ifindex of interfaces {}", safe(name)), &e);
            }
        },
    };
    let index = Value::I32(index);
    let (member, body, what) = if verb == "revert" {
        let what = "revert interface configuration";
        ("RevertLinkNTP", vec![index], what)
    } else {
        let body = vec![index, Value::strings(words)];
        ("SetLinkNTP", body, "set NTP servers")
    };
    match link.bus.call(NETWORK, member, body) {
        Ok(_) => Ok(()),
        Err(e) => failed(what, &e),
    }
}

/// The last answer of a time server, as RFC 5905 has it, and what the client counts.
struct Answer {
    leap: u64,
    version: u64,
    mode: u64,
    stratum: u64,
    precision: i64,
    delay: u64,
    dispersion: u64,
    reference: Vec<u8>,
    /// When the client asked, the server heard it and answered, and the client heard that.
    times: [u64; 4],
    ignored: bool,
    count: u64,
    jitter: u64,
}

impl Answer {
    /// None for one that has another form.
    fn read(value: &Value) -> Option<Self> {
        let Value::Struct(parts) = value.plain() else {
            return None;
        };
        let number = |at: usize| parts.get(at)?.number();
        let reference = match parts.get(7)? {
            Value::Bytes(bytes) if bytes.len() == 4 => bytes.clone(),
            _ => return None,
        };
        Some(Self {
            leap: number(0)?,
            version: number(1)?,
            mode: number(2)?,
            stratum: number(3)?,
            precision: parts.get(4)?.signed()?,
            delay: number(5)?,
            dispersion: number(6)?,
            reference,
            times: [number(8)?, number(9)?, number(10)?, number(11)?],
            ignored: parts.get(12)?.truth()?,
            count: number(13)?,
            jitter: number(14)?,
        })
    }

    /// The clock of the server: a word of letters up to a stratum, and a number above it.
    fn source(&self, letters: std::ops::RangeInclusive<u64>) -> String {
        if letters.contains(&self.stratum) {
            let word = self.reference.split(|&b| b == 0).next();
            let word = word.unwrap_or_default().iter();
            return word
                .filter(|b| b.is_ascii_graphic())
                .map(|&b| char::from(b))
                .collect();
        }
        let number = self.reference.iter();
        format!("{:X}", number.fold(0u32, |all, &b| all << 8 | u32::from(b)))
    }

    /// 2^precision seconds, rounded up to microseconds.
    fn precision(&self) -> u64 {
        match self.precision {
            power if power <= -64 => 0,
            power if power < 0 => 1_000_000u64.div_ceil(1 << -power),
            power if power <= 43 => 1_000_000 << power,
            _ => u64::MAX,
        }
    }

    /// How far the clock is from the server's, and how long the way there and back is.
    fn distance(&self) -> (i128, u64) {
        let [asked, heard, answered, back] = self.times.map(i128::from);
        let offset = (heard - asked + answered - back) / 2;
        let delay = (back - asked) - (answered - heard);
        (offset, u64::try_from(delay).unwrap_or(0))
    }
}

fn span(us: u64) -> String {
    length(us, 1)
}

fn address(value: Option<&Value>) -> String {
    let Some(Value::Struct(parts)) = value.map(Value::plain) else {
        return String::new();
    };
    let Some(Value::Bytes(bytes)) = parts.get(1) else {
        return String::new();
    };
    if let Ok(four) = <[u8; 4]>::try_from(&bytes[..]) {
        return Ipv4Addr::from(four).to_string();
    }
    let six = <[u8; 16]>::try_from(&bytes[..]).map(|six| Ipv6Addr::from(six).to_string());
    six.unwrap_or_default()
}

/// The properties of the client. None if the answer of the server has another form.
fn properties(own: &Properties) -> Option<Vec<(&'static str, String)>> {
    let here = Zone::load(std::env::var("TZ").ok().as_deref());
    let here = here.unwrap_or_else(|_| Zone::utc());
    let mut rows = Vec::new();
    for name in [
        "LinkNTPServers",
        "SystemNTPServers",
        "RuntimeNTPServers",
        "FallbackNTPServers",
    ] {
        rows.push((name, safe(&own.words(name).join(" "))));
    }
    rows.push(("ServerName", safe(own.text("ServerName"))));
    rows.push(("ServerAddress", address(own.get("ServerAddress"))));
    for name in [
        "RootDistanceMaxUSec",
        "PollIntervalMinUSec",
        "PollIntervalMaxUSec",
        "PollIntervalUSec",
    ] {
        let value = own.get(name).and_then(Value::number);
        rows.push((name, value.map(span).unwrap_or_default()));
    }
    let answer = match own.get("NTPMessage") {
        Some(value) => Some(Answer::read(value)?),
        None => None,
    };
    if let Some(a) = answer.filter(|answer| answer.count > 0) {
        let [asked, heard, answered, back] = a.times.map(|us| bu_service::stamp(us / 1000, &here));
        let text = format!(
            "{{ Leap={}, Version={}, Mode={}, Stratum={}, Precision={}, RootDelay={}, \
             RootDispersion={}, Reference={}, OriginateTimestamp={asked}, ReceiveTimestamp={heard}, \
             TransmitTimestamp={answered}, DestinationTimestamp={back}, Ignored={}, \
             PacketCount={}, Jitter={} }}",
            a.leap,
            a.version,
            a.mode,
            a.stratum,
            a.precision,
            span(a.delay),
            span(a.dispersion),
            a.source(1..=1),
            crate::yes(a.ignored),
            a.count,
            span(a.jitter)
        );
        rows.push(("NTPMessage", text));
    }
    let frequency = own.get("Frequency").and_then(Value::signed);
    rows.push((
        "Frequency",
        frequency.map(|f| f.to_string()).unwrap_or_default(),
    ));
    Some(rows)
}

/// What the client does, or None if the answer of the server has another form.
fn told(own: &Properties) -> Option<String> {
    let or = |text: String| if text.is_empty() { "n/a".into() } else { text };
    let time = |name| span(own.get(name).and_then(Value::number).unwrap_or(0));
    let answer = Answer::read(own.get("NTPMessage")?)?;
    let server = or(address(own.get("ServerAddress")));
    let name = or(safe(own.text("ServerName")));
    let mut rows = vec![
        ("Server", format!("{server} ({name})")),
        (
            "Poll interval",
            format!(
                "{} (min: {}; max {})",
                time("PollIntervalUSec"),
                time("PollIntervalMinUSec"),
                time("PollIntervalMaxUSec")
            ),
        ),
    ];
    if answer.count > 0 {
        let leap = match answer.leap {
            0 => "normal",
            1 => "last minute of the day has 61 seconds",
            2 => "last minute of the day has 59 seconds",
            3 => "not synchronized",
            _ => "",
        };
        let (offset, delay) = answer.distance();
        let sign = if offset > 0 { '+' } else { '-' };
        let offset = span(u64::try_from(offset.unsigned_abs()).unwrap_or(u64::MAX));
        let precision = format!("{} ({})", span(answer.precision()), answer.precision);
        let far = answer.dispersion.saturating_add(answer.delay / 2);
        let far = format!("{} (max: {})", span(far), time("RootDistanceMaxUSec"));
        rows.extend([
            ("Leap", leap.into()),
            ("Version", answer.version.to_string()),
            ("Stratum", answer.stratum.to_string()),
            ("Reference", answer.source(0..=1)),
            ("Precision", precision),
            ("Root distance", far),
            ("Offset", format!("{sign}{offset}")),
            ("Delay", span(delay)),
            ("Jitter", span(answer.jitter)),
        ]);
    }
    rows.push(("Packet count", answer.count.to_string()));
    let frequency = own.get("Frequency").and_then(Value::signed);
    if let Some(frequency) = frequency.filter(|_| answer.count > 0 && !answer.ignored) {
        // Parts of a million, in 65536ths.
        let text = format!("{:+.3}ppm", frequency as f64 / 65536.0);
        rows.push(("Frequency", text));
    }
    let row = |(label, value): &(&str, String)| format!("{label:>13}: {value}\n");
    Some(rows.iter().map(row).collect())
}

fn client(link: &mut Link, on: bool) -> Result<(), ExitCode> {
    if on {
        if let Err(e) = link.bus.listen(CHANGES) {
            return failed("listen to the time client", &e);
        }
    }
    loop {
        let text = match link.bus.all(CLIENT) {
            Ok(own) => told(&Properties(own)),
            Err(e) => return failed("query server", &e),
        };
        let Some(text) = text else {
            return wrong("Failed to query server: Invalid argument");
        };
        // Each state takes the place of the one before.
        let clear = on && io::stdout().is_terminal();
        let clear = if clear { "\x1b[H\x1b[2J" } else { "" };
        let mut out = bu_sys::stdout();
        let wrote = write!(out, "{clear}{text}").and_then(|()| out.flush());
        if let Err(e) = wrote {
            return Err(bu_sys::finish(PROGRAM.name, Err(e)));
        }
        if !on {
            return Ok(());
        }
        loop {
            match link.bus.signal(None) {
                // The service ends when it has nothing to do, and the next question starts it.
                Ok(Some(change)) if !bu_dbus::lost(&change) => break,
                Ok(_) => {}
                Err(e) => return failed("listen to the time client", &e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_lists_every_option() {
        assert_eq!(
            bu_opt::unlisted(PROGRAM.options, HELP),
            Vec::<String>::new()
        );
    }

    fn client(stratum: u32, precision: i32, reference: &[u8], count: u64) -> Properties {
        let number = Value::U64;
        let time = 1_798_700_000_000_000;
        let answer = Value::Struct(vec![
            Value::U32(0),
            Value::U32(4),
            Value::U32(4),
            Value::U32(stratum),
            Value::I32(precision),
            number(15_258),
            number(1_220_703),
            Value::Bytes(reference.to_vec()),
            number(time),
            number(time + 5_000),
            number(time + 5_100),
            number(time + 20_000),
            Value::Bool(false),
            number(count),
            number(1_234),
        ]);
        let address = Value::Struct(vec![Value::I32(2), Value::Bytes(vec![192, 0, 2, 1])]);
        let rows = [
            ("ServerName", "0.example".into()),
            ("ServerAddress", address),
            ("RootDistanceMaxUSec", number(5_000_000)),
            ("PollIntervalMinUSec", number(32_000_000)),
            ("PollIntervalMaxUSec", number(2_048_000_000)),
            ("PollIntervalUSec", number(64_000_000)),
            ("NTPMessage", answer),
            ("Frequency", Value::I64(-123_456)),
        ];
        Properties(rows.map(|(k, v)| (k.to_owned(), v)).into())
    }

    #[test]
    fn the_client_is_shown_as_debian_shows_it() {
        // From Debian 13's program, for a service that answers this.
        let text = "       Server: 192.0.2.1 (0.example)
Poll interval: 1min 4s (min: 32s; max 34min 8s)
         Leap: normal
      Version: 4
      Stratum: 2
    Reference: C0000207
    Precision: 1us (-24)
Root distance: 1.228332s (max: 5s)
       Offset: -4.950ms
        Delay: 19.900ms
       Jitter: 1.234ms
 Packet count: 3
    Frequency: -1.884ppm
";
        assert_eq!(told(&client(2, -24, &[192, 0, 2, 7], 3)).unwrap(), text);
        let none = told(&client(2, -24, &[192, 0, 2, 7], 0)).unwrap();
        assert!(
            none.ends_with("max 34min 8s)\n Packet count: 0\n"),
            "{none}"
        );
        for (precision, shown) in [
            (-70, "0"),
            (-16, "16us"),
            (-7, "7.813ms"),
            (0, "1s"),
            (16, "18h 12min 16s"),
            (i32::MAX, "infinity"),
            (i32::MIN, "0"),
        ] {
            let text = told(&client(1, precision, b"GPS\0", 1)).unwrap();
            let line = format!("Precision: {shown} ({precision})\n");
            assert!(
                text.contains(&line) && text.contains("Reference: GPS\n"),
                "{text}"
            );
        }
    }

    #[test]
    fn an_answer_of_another_form_is_an_error() {
        assert!(told(&client(2, 0, &[1, 2, 3], 1)).is_none());
        assert!(told(&Properties::default()).is_none());
        let short = vec![("NTPMessage".to_owned(), Value::Struct(vec![Value::U32(0)]))];
        assert!(properties(&Properties(short)).is_none());
    }
}
