//! The names that this system gives numbers: interfaces, services, protocols, users, hosts, marks,
//! and times of its clock.
use crate::types::{number, Look};
use crate::link::{self, place, Link};
use bu_sys::netcfg::Netlink;
use bu_time::{Timestamp, Zone};
use std::cell::OnceCell;
use std::net::IpAddr;

/// The protocols that a system without `/etc/protocols` still knows.
const PROTOCOLS: &[(&str, u8)] = &[
    ("icmp", 1), ("igmp", 2), ("tcp", 6), ("udp", 17), ("dccp", 33), ("gre", 47), ("esp", 50), ("ah", 51),
    ("ipv6-icmp", 58), ("comp", 108), ("sctp", 132), ("udplite", 136),
];
const DAY: i64 = 86400;

#[derive(Default)]
pub struct Names {
    interfaces: OnceCell<Vec<(u32, String)>>,
    protocols: OnceCell<Vec<(String, u8)>>,
    /// The lines of `/etc/services`.
    services: OnceCell<Vec<Vec<String>>>,
    zone: OnceCell<Option<Zone>>,
}

/// The lines of a table such as `/etc/protocols`, as words without their comments.
fn table(path: &str) -> Vec<Vec<String>> {
    let text = bu_inet::config(&place(path)).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let lines = text.lines().map(|l| l.split('#').next().unwrap_or(""));
    lines.map(|l| l.split_whitespace().map(String::from).collect()).filter(|l: &Vec<_>| l.len() > 1).collect()
}

impl Names {
    fn interfaces(&self) -> &[(u32, String)] {
        self.interfaces.get_or_init(|| interfaces().unwrap_or_default())
    }
    pub fn interface_names(&self) -> Vec<String> {
        self.interfaces().iter().map(|i| i.1.clone()).collect()
    }
    pub fn interface(&self, name: &str) -> Option<u32> {
        self.interfaces().iter().find(|i| i.1 == name).map(|i| i.0)
    }
    pub fn interface_name(&self, index: u32) -> Option<&str> {
        self.interfaces().iter().find(|i| i.0 == index).map(|i| &i.1[..])
    }
    fn protocols(&self) -> &[(String, u8)] {
        self.protocols.get_or_init(|| {
            let own = table("/etc/protocols").into_iter().filter_map(|l| Some((l[0].clone(), l[1].parse().ok()?)));
            let mut all: Vec<_> = own.collect();
            // Another name of a protocol stands on its line, after the number.
            for line in table("/etc/protocols") {
                if let Ok(n) = line[1].parse() {
                    all.extend(line[2..].iter().map(|name| (name.clone(), n)));
                }
            }
            if all.is_empty() {
                all.extend(PROTOCOLS.iter().map(|p| (p.0.into(), p.1)));
            }
            all
        })
    }
    pub fn protocol(&self, name: &str) -> Option<u8> {
        let extra = [("icmpv6", 58), ("comp", 108)];
        let known = self.protocols().iter().find(|p| p.0 == name).map(|p| p.1);
        known.or_else(|| extra.iter().find(|p| p.0 == name).map(|p| p.1))
    }
    /// Whether a protocol has this name everywhere, so that it needs no quotes.
    pub fn is_protocol(name: &str) -> bool {
        PROTOCOLS.iter().any(|p| p.0 == name)
    }
    pub fn protocol_name(&self, n: u8) -> Option<String> {
        self.protocols().iter().find(|p| p.1 == n).map(|p| p.0.clone())
    }
    /// Every protocol with its first name, for `describe`.
    pub fn all_protocols(&self) -> Vec<(String, u8)> {
        let lines = table("/etc/protocols").into_iter();
        lines.filter_map(|l| Some((l[0].clone(), l[1].parse().ok()?))).collect()
    }
    pub fn service(&self, name: &str) -> Option<u16> {
        let all = self.services();
        let find = |kind: &str| {
            let is_it = |l: &&Vec<String>| l[1].ends_with(kind) && (l[0] == name || l[2..].iter().any(|n| n == name));
            all.iter().find(is_it)?[1].split('/').next()?.parse().ok()
        };
        find("/tcp").or_else(|| find("/udp"))
    }
    pub fn service_name(&self, port: u16) -> Option<String> {
        let is_it = |l: &&Vec<String>| l[1].split('/').next().and_then(|n| n.parse().ok()) == Some(port);
        self.services().iter().find(is_it).map(|l| l[0].clone())
    }
    fn services(&self) -> &[Vec<String>] {
        self.services.get_or_init(|| table("/etc/services"))
    }
    pub fn user(&self, name: &str) -> Option<u32> {
        account("/etc/passwd", |l| l[0] == name).and_then(|l| l[2].parse().ok())
    }
    pub fn group(&self, name: &str) -> Option<u32> {
        account("/etc/group", |l| l[0] == name).and_then(|l| l[2].parse().ok())
    }
    pub fn user_name(&self, id: u32) -> Option<String> {
        account("/etc/passwd", |l| l[2].parse() == Ok(id)).map(|l| l[0].clone())
    }
    pub fn group_name(&self, id: u32) -> Option<String> {
        account("/etc/group", |l| l[2].parse() == Ok(id)).map(|l| l[0].clone())
    }
    /// The address of a host, or why it has none.
    pub fn address(&self, name: &str, six: bool) -> Result<u128, String> {
        let trouble = |why: &str| format!("Could not resolve hostname: {why}");
        let number = |ip: IpAddr| match ip {
            IpAddr::V4(ip) => u32::from(ip).into(),
            IpAddr::V6(ip) => u128::from(ip),
        };
        if name.parse::<IpAddr>().is_ok() {
            return Err(trouble("Address family for hostname not supported"));
        }
        if name.is_empty() || name.contains(['/', '*', ':']) {
            return Err(trouble("Name or service not known"));
        }
        // A name of digits and dots is an address that is wrong.
        if name.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
            return Err(trouble("Name or service not known"));
        }
        // A test asks no name server.
        if link::is_replay() {
            return Err(trouble("Temporary failure in name resolution"));
        }
        match bu_inet::host(name.as_bytes()) {
            Ok((_, mut found)) => {
                found.retain(|ip| ip.is_ipv6() == six);
                found.dedup();
                match &found[..] {
                    [] => Err(trouble("No address associated with hostname")),
                    [one] => Ok(number(*one)),
                    _ => Err("Hostname resolves to multiple addresses".into()),
                }
            }
            Err(error) => Err(trouble(bu_inet::lookup_reason(&error))),
        }
    }
    pub fn host_name(&self, ip: IpAddr) -> Option<String> {
        bu_inet::hosts_name(ip).map(|n| String::from_utf8_lossy(&n).into_owned())
    }
    /// A number that the administrator has given a name in a file.
    pub fn listed(&self, kind: Look, name: &str) -> Option<u32> {
        listed(kind).into_iter().find(|l| l.1 == name).map(|l| l.0)
    }
    pub fn listed_name(&self, kind: Look, value: u32) -> Option<String> {
        listed(kind).into_iter().find(|l| l.0 == value).map(|l| l.1)
    }
    /// Every number of a kind that has a name in a file, and the file.
    pub fn whole_list(&self, kind: Look) -> (&'static str, Vec<(String, u64)>) {
        let all = |of: Look| listed(of).into_iter().map(|(n, name)| (name, n.into())).collect();
        match kind {
            Look::Realm => ("/usr/share/iproute2/rt_realms", all(kind)),
            Look::DeviceGroup => ("/usr/share/iproute2/group", all(kind)),
            Look::Mark => ("/etc/iproute2/rt_marks", all(kind)),
            Look::Label => (CONNLABELS, all(kind)),
            _ => ("", Vec::new()),
        }
    }
    /// The number of a control group, which is the inode of its folder.
    pub fn cgroup(&self, path: &str) -> Option<u64> {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(cgroup_path(path)).ok().map(|m| m.ino())
    }
    pub fn cgroup_trouble(&self, path: &str) -> String {
        let error = std::fs::metadata(cgroup_path(path)).err();
        error.map_or_else(String::new, |e| bu_inet::reason(&e))
    }
    /// The path of a control group, found by walking them.
    pub fn cgroup_name(&self, id: u64) -> Option<String> {
        use std::os::unix::fs::MetadataExt;
        let root = std::path::Path::new(CGROUPS);
        let mut folders = vec![root.to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    let path = entry.path();
                    if entry.metadata().is_ok_and(|m| m.ino() == id) {
                        return path.strip_prefix(root).ok().map(|p| p.to_string_lossy().into_owned());
                    }
                    folders.push(path);
                }
            }
        }
        None
    }
    fn zone(&self) -> Option<&Zone> {
        let zone = self.zone.get_or_init(|| Zone::load(std::env::var("TZ").ok().as_deref()).ok());
        zone.as_ref()
    }
    /// Nanoseconds since 1970 of a date such as `2019-06-06 17:00`, in the local zone.
    pub fn date(&self, text: &str) -> Option<u64> {
        if let Some(n) = number(text) {
            return u64::try_from(n).ok()?.checked_mul(1_000_000_000);
        }
        let (day, clock) = text.split_once([' ', 'T']).unwrap_or((text, "00:00"));
        let day: Vec<i64> = day.split('-').map(|p| p.parse().ok()).collect::<Option<_>>()?;
        let [year, month, day] = day[..] else { return None };
        if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
            return None;
        }
        let wall = days(year, month, day) * DAY + i64::from(wall_clock(clock)?);
        let zone = self.zone()?;
        let seconds = zone.told(wall, None, &mut 0).ok()?;
        u64::try_from(seconds).ok()?.checked_mul(1_000_000_000)
    }
    pub fn show_date(&self, ns: u64) -> String {
        let time = i64::try_from(ns / 1_000_000_000).ok().and_then(|s| Timestamp::new(s, 0).ok());
        let shown = time.and_then(|t| self.zone()?.format(t, "%Y-%m-%d %H:%M:%S").ok());
        shown.unwrap_or_else(|| "Error converting timestamp to printed time".into())
    }
    /// How far the local clock is ahead of UTC now.
    fn ahead(&self) -> i64 {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let time = i64::try_from(now.as_secs()).ok().and_then(|s| Timestamp::new(s, 0).ok());
        let shown = time.and_then(|t| self.zone()?.format(t, "%z").ok());
        let n: i64 = shown.and_then(|t| t.parse().ok()).unwrap_or(0);
        (n / 100 * 60 + n % 100) * 60
    }
    /// The second of the day in UTC of a local time such as `17:00`.
    pub fn hour(&self, text: &str) -> Result<u32, String> {
        let seconds = match wall_clock(text) {
            Some(n) => n,
            None => match number(text) {
                Some(n) if n < 86400 => return Ok(n as u32),
                _ => return Err(format!("Can't parse trailing input: \"{text}\"")),
            },
        };
        Ok((i64::from(seconds) - self.ahead()).rem_euclid(DAY) as u32)
    }
    pub fn show_hour(&self, seconds: u64) -> String {
        let local = (seconds as i64 + self.ahead()).rem_euclid(DAY);
        let (hour, minute, second) = (local / 3600, local / 60 % 60, local % 60);
        if second == 0 { format!("{hour:02}:{minute:02}") } else { format!("{hour:02}:{minute:02}:{second:02}") }
    }
}

pub const CONNLABELS: &str = "/etc/connlabel.conf";
const CGROUPS: &str = "/sys/fs/cgroup";

fn cgroup_path(path: &str) -> String {
    format!("{CGROUPS}/{path}")
}

/// The second of the day of `17:00` or `17:00:05`.
fn wall_clock(text: &str) -> Option<u32> {
    let parts: Vec<u32> = text.split(':').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    let (hour, minute, second) = match parts[..] {
        [hour, minute] => (hour, minute, 0),
        [hour, minute, second] => (hour, minute, second),
        _ => return None,
    };
    (hour < 24 && minute < 60 && second < 60).then_some(hour * 3600 + minute * 60 + second)
}

/// The days from 1970 to a date of the Gregorian calendar.
fn days(year: i64, month: i64, day: i64) -> i64 {
    // A year that starts in March ends with its leap day.
    let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + (month * 153 + 2) / 5 + day - 1 - 719_468
}

/// The fields of the first account that `is` picks.
fn account(path: &str, is: impl Fn(&[String]) -> bool) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(place(path)).ok()?;
    let mut lines = text.lines().map(|l| l.split(':').map(String::from).collect::<Vec<_>>());
    lines.find(|l| l.len() > 2 && is(l))
}

fn listed(kind: Look) -> Vec<(u32, String)> {
    let paths: &[&str] = match kind {
        Look::Realm => &["/etc/iproute2/rt_realms", "/usr/share/iproute2/rt_realms"],
        Look::DeviceGroup => &["/etc/iproute2/group", "/usr/share/iproute2/group"],
        Look::Mark => &["/etc/iproute2/rt_marks"],
        _ => &[CONNLABELS],
    };
    let mut all: Vec<_> = match paths.iter().map(|p| table(p)).find(|t| !t.is_empty()) {
        Some(lines) => lines
            .into_iter()
            .filter_map(|l| Some((u32::try_from(number(&l[0])?).ok()?, l[1].clone())))
            .collect(),
        None => Vec::new(),
    };
    if all.is_empty() {
        match kind {
            Look::Realm => all.push((0, "cosmos".into())),
            Look::DeviceGroup => all.push((0, "default".into())),
            _ => {}
        }
    }
    all
}

/// Every interface of this system by its number.
fn interfaces() -> std::io::Result<Vec<(u32, String)>> {
    const GET: u16 = 18;
    const REQUEST_ALL: u16 = 0x301;
    let mut channel = Link::open(Netlink::Route)?;
    // struct ifinfomsg, all zero, asks for every interface.
    let request = crate::wire::message(GET, REQUEST_ALL, 1, 0, 0, &[0; 12]);
    channel.send(&request)?;
    let mut all = Vec::new();
    loop {
        let datagram = channel.answer()?;
        for message in crate::wire::Messages(&datagram) {
            match message.kind {
                2 | 3 => return Ok(all),
                16 => {
                    let index = message.body.get(4..8).and_then(|b| b.try_into().ok()).map(u32::from_ne_bytes);
                    let name = crate::wire::Reader(message.body.get(16..).unwrap_or(&[])).text(3);
                    all.extend(index.zip(name));
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{self, Shown};

    /// What a list says is read back as the same number, whatever something is called.
    #[test]
    fn a_name_is_shown_only_if_it_is_read_back() {
        let names = Names::default();
        let all = [(1, "lo"), (7, "lo\";counter;#"), (8, "a\"b'c"), (9, "eth0"), (10, "eth0")];
        names.interfaces.set(all.map(|(n, name)| (n, name.to_string())).to_vec()).unwrap();
        let show = |n| types::show(&types::IFACE_INDEX, n, 32, &names, Shown::default());
        assert_eq!(show(1), "\"lo\"");
        assert_eq!(show(7), "'lo\";counter;#'");
        assert_eq!(show(8), r#"'a"b'"'"'c'"#);
        // Another interface has the name first, and there is none.
        assert_eq!([show(10), show(11)], ["10", "11"]);
    }
}
