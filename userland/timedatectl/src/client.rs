//! Breenix's own client of network time: the servers that it asks, and what it tells of its work.
use bu_service::{length, safe};
use bu_sys::klog::{adjtimex, Timex};
use std::{fs, io, net::IpAddr, path::Path, time::Duration};

/// The servers that the client asks. If it names none, those that DHCP tells of are asked.
/// `ntp-servers` writes a line for each interface below a comment that names it.
const SERVERS: &str = "/etc/breenix/sntp-servers";
const MARK: &str = "# timedatectl ntp-servers ";
const TOLD: &str = "/proc/net/pnp";
/// How often it set the clock since the start, when, and with whose servers.
const STATE: &str = "/run/breenix/ntp-state";
/// The client asks each hour.
const POLL: u64 = 3_600_000_000;
/// More than anybody needs, so that no list grows without an end.
const MOST: usize = 8;

#[derive(Default)]
pub struct Client {
    /// Those of the file, and those of them that were set for an interface.
    own: Vec<String>,
    links: Vec<String>,
    told: Vec<String>,
    syncs: u64,
    clock: Option<Timex>,
}

impl Client {
    pub fn read() -> Self {
        let text = |path| fs::read_to_string(path).unwrap_or_default();
        let state = text(STATE);
        let mut clock = Timex::default();
        let servers = text(SERVERS);
        Self {
            own: words(&servers),
            links: links(&servers),
            told: told(&text(TOLD)),
            syncs: state
                .split_whitespace()
                .next()
                .and_then(|word| word.parse().ok())
                .unwrap_or(0),
            clock: adjtimex(&mut clock).is_ok().then_some(clock),
        }
    }

    pub fn status(&self) -> String {
        let servers = [&self.own, &self.told];
        let servers = servers.into_iter().find(|servers| !servers.is_empty());
        let servers = servers.map(|servers| safe(&servers.join(" ")));
        let mut rows = vec![
            ("Server", servers.unwrap_or_else(|| "n/a".into())),
            ("Poll interval", length(POLL, 1)),
        ];
        let clock = self.clock.as_ref().filter(|_| self.syncs > 0);
        if let Some(clock) = clock {
            let far = u64::try_from(clock.max_error).unwrap_or(0);
            rows.push(("Root distance", length(far, 1)));
        }
        rows.push(("Packet count", self.syncs.to_string()));
        if let Some(clock) = clock {
            // Parts of a million, in 65536ths.
            let rate = clock.frequency as f64 / 65536.0;
            rows.push(("Frequency", format!("{rate:+.3}ppm")));
        }
        let row = |(label, value): &(&str, String)| format!("{label:>13}: {value}\n");
        rows.iter().map(row).collect()
    }

    pub fn properties(&self) -> Vec<(&'static str, String)> {
        let rate = self.clock.as_ref().map(|clock| clock.frequency.to_string());
        let mut system = self.own.clone();
        for link in &self.links {
            if let Some(at) = system.iter().rposition(|name| name == link) {
                system.remove(at);
            }
        }
        let links = if self.links.is_empty() {
            &self.told
        } else {
            &self.links
        };
        vec![
            ("LinkNTPServers", safe(&links.join(" "))),
            ("SystemNTPServers", safe(&system.join(" "))),
            ("PollIntervalUSec", length(POLL, 1)),
            ("Frequency", rate.unwrap_or_default()),
        ]
    }

    /// Wait until the client did more, or has other servers.
    pub fn change(&mut self) {
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let now = Self::read();
            if (now.syncs, &now.own, &now.told) != (self.syncs, &self.own, &self.told) {
                *self = now;
                return;
            }
        }
    }
}

fn is_comment(line: &str) -> bool {
    line.trim_start().starts_with('#')
}

fn words(text: &str) -> Vec<String> {
    let lines = text.lines().filter(|line| !is_comment(line));
    lines
        .flat_map(str::split_whitespace)
        .map(str::to_owned)
        .collect()
}

/// Those that were set for an interface.
fn links(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        if line.starts_with(MARK) {
            found.extend(lines.next_if(|line| !is_comment(line)).map(words));
        }
    }
    found.concat()
}

fn told(text: &str) -> Vec<String> {
    let servers = text
        .lines()
        .filter_map(|line| line.strip_prefix("ntpserver "));
    servers.map(|name| name.trim().to_owned()).collect()
}

/// Whether it can be the name or the address of a server.
fn is_server(name: &str) -> bool {
    let label = |label: &str| {
        let good = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.bytes().all(good)
    };
    name.parse::<IpAddr>().is_ok() || (name.len() <= 253 && name.split('.').all(label))
}

/// The file with other servers for one interface. All other lines stay.
fn changed(old: &[u8], interface: &str, servers: &[String]) -> Result<Vec<u8>, String> {
    if let Some(bad) = servers.iter().find(|name| !is_server(name)) {
        return Err(format!("Invalid NTP server '{}'", safe(bad)));
    }
    if servers.len() > MOST {
        return Err(format!("at most {MOST} NTP servers"));
    }
    let mark = format!("{MARK}{interface}\n");
    let mut new = Vec::new();
    let mut lines = old.split_inclusive(|&b| b == b'\n').peekable();
    while let Some(line) = lines.next() {
        if line == mark.as_bytes() {
            lines.next_if(|line| !line.trim_ascii_start().starts_with(b"#"));
        } else {
            new.extend(line);
        }
    }
    if !servers.is_empty() {
        if new.last().is_some_and(|&b| b != b'\n') {
            new.push(b'\n');
        }
        new.extend(format!("{mark}{}\n", servers.join(" ")).bytes());
    }
    Ok(new)
}

/// Have the client ask these servers for an interface, beside those of the others and of the file. Without any, those of
/// the interface go. The client asks the ones that DHCP tells of when none is left.
pub fn set_servers(interface: &str, servers: &[String]) -> io::Result<()> {
    bu_sys::icmp6::interface_index(interface.as_bytes())
        .map_err(|_| io::Error::other(format!("no interface '{}'", safe(interface))))?;
    bu_service::rewrite(Path::new(SERVERS), |old| {
        changed(old, interface, servers).map_err(io::Error::other)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_interface_has_its_own_servers() {
        let old = "# ours\n a.example  b.example\n#c.example\n192.0.2.1";
        assert_eq!(words(old), ["a.example", "b.example", "192.0.2.1"]);
        let set = |old: &str, link: &str, names: &[&str]| {
            let names: Vec<_> = names.iter().map(|&name| name.to_owned()).collect();
            changed(old.as_bytes(), link, &names).map(|new| String::from_utf8(new).unwrap())
        };
        let one = set(old, "eth0", &["x", "2001:db8::1"]).unwrap();
        assert_eq!(
            one,
            format!("{old}\n# timedatectl ntp-servers eth0\nx 2001:db8::1\n")
        );
        let two = set(&one, "eth1", &["y"]).unwrap();
        assert_eq!(links(&two), ["x", "2001:db8::1", "y"]);
        assert_eq!(words(&two)[3..], links(&two));
        let two = set(&two, "eth0", &["z"]).unwrap();
        assert_eq!(links(&two), ["y", "z"]);
        let two = set(&two, "eth0", &[]).unwrap();
        assert_eq!(links(&two), ["y"]);
        assert_eq!(set(&two, "eth1", &[]).unwrap(), format!("{old}\n"));
        for bad in ["", "a b", "#x", "a\nb", "-x", "a..b", "a_b"] {
            assert!(set(old, "eth0", &[bad]).is_err(), "{bad}");
        }
        assert!(set(old, "eth0", &["x"; 9]).is_err());
        assert_eq!(
            told("nameserver 192.0.2.3\nntpserver 192.0.2.4\n"),
            ["192.0.2.4"]
        );
    }

    #[test]
    fn the_client_has_the_rows_that_are_known() {
        let mut client = Client {
            told: vec!["192.0.2.4".into()],
            ..Client::default()
        };
        let none = "       Server: 192.0.2.4\nPoll interval: 1h\n Packet count: 0\n";
        assert_eq!(client.status(), none);
        client.own = vec!["a.example".into(), "b.example".into()];
        client.syncs = 3;
        client.clock = Some(Timex {
            max_error: 12_500,
            frequency: -123_456,
            ..Timex::default()
        });
        assert_eq!(
            client.status(),
            "       Server: a.example b.example\nPoll interval: 1h\nRoot distance: 12.500ms\n \
             Packet count: 3\n    Frequency: -1.884ppm\n"
        );
    }
}
