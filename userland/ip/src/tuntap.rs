//! ip tuntap: ip-tuntap(8), the devices whose packets a program handles.
use crate::args::*;
use crate::kinds::put;
use crate::out::{Fields, Row};
use crate::{netns, Ip, Json, Paint};
use bu_netcfg::kernel::{strerror, Attrs};
use bu_netcfg::{fields, lines, optional, refuse, Net, Result};
use bu_sys::accounts;
use bu_sys::tuntap::*;
use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

const HELP: &str = "Usage: ip tuntap [show]
       ip tuntap {add | del} [[dev] NAME] mode {tun | tap} [user USER]
          [group GROUP] [one_queue] [pi] [vnet_hdr] [multi_queue]
";
/// A device's flags in the order that they print, after its kind.
const FLAGS: [(u16, &str); 4] = [
    (ONE_QUEUE, "one_queue"),
    (MULTI_QUEUE, "multi_queue"),
    (VIRTUAL_HEADER, "vnet_hdr"),
    (PERSIST, "persist"),
];
/// The flags that this command knows. The kernel has others for a program
/// that is attached.
const KNOWN: u16 = TUN | TAP | MULTI_QUEUE | PERSIST | NO_INFORMATION | ONE_QUEUE | VIRTUAL_HEADER;

impl Ip<'_> {
    pub fn tuntap(&mut self, mut words: Words) -> Result<()> {
        let command = words.next().unwrap_or(b"show");
        let is = |full: &str| !command.is_empty() && full.as_bytes().starts_with(command);
        if is("add") {
            self.tuntap_change(true, words)
        } else if is("delete") {
            self.tuntap_change(false, words)
        } else if is("show") || is("list") || matches!(command, b"lst" | b"ls") {
            // The original reads no word after this either.
            self.tuntap_show()
        } else if is("help") {
            Err(refuse(HELP, 255))
        } else {
            Err(unknown(command, "tuntap"))
        }
    }

    fn tuntap_change(&mut self, add: bool, mut words: Words) -> Result<()> {
        // A packet has no information before it, unless `pi` asks for it.
        let mut flags = NO_INFORMATION;
        let mut mode = None;
        let (mut name, mut user, mut group) = (None, None, None);
        while let Some(key) = words.next() {
            match key {
                b"mode" => {
                    if mode.is_some() {
                        let text = b"You managed to ask for more than one tunnel mode.";
                        return Err(say(&[text], 255));
                    }
                    mode = Some(match words.value()? {
                        b"tun" => TUN,
                        b"tap" => TAP,
                        word => return Err(say(&[b"Unknown tunnel mode \"", word, b"\""], 255)),
                    })
                }
                b"user" => {
                    let word = words.value()?;
                    let id = number(word).or_else(|| accounts::user(word).map(|u| u.uid));
                    user = Some(id.ok_or_else(|| say(&[b"invalid user \"", word, b"\""], 255))?)
                }
                b"group" => {
                    let word = words.value()?;
                    let id = number(word).or_else(|| accounts::group(word).map(|g| g.gid));
                    group = Some(id.ok_or_else(|| say(&[b"invalid group \"", word, b"\""], 255))?)
                }
                b"pi" => flags &= !NO_INFORMATION,
                b"one_queue" => flags |= ONE_QUEUE,
                b"vnet_hdr" => flags |= VIRTUAL_HEADER,
                b"multi_queue" => flags |= MULTI_QUEUE,
                _ => {
                    let word = match key {
                        b"dev" | b"name" => words.value()?,
                        _ if name.is_some() => return Err(garbage("name", key)),
                        _ => key,
                    };
                    name = Some(interface(word, "\"dev\"", LONGEST)?)
                }
            }
        }
        flags |= mode.ok_or_else(|| say(&[b"You failed to specify a tunnel mode"], 1))?;
        netns::real(self.net)?;
        let failed = |request: &str, e: io::Error| {
            let why = strerror(e.raw_os_error().unwrap_or(0));
            refuse(format!("ioctl({request}): {why}\n"), 1)
        };
        let device =
            Device::open().map_err(|e| io::Error::new(e.kind(), format!("{DEVICE}: {e}")))?;
        let new = if add { EXCLUSIVE } else { 0 };
        device
            .attach(name.unwrap_or_default(), flags | new)
            .map_err(|e| failed("TUNSETIFF", e))?;
        if let Some(id) = user.filter(|_| add) {
            device.owner(id).map_err(|e| failed("TUNSETOWNER", e))?
        }
        if let Some(id) = group.filter(|_| add) {
            device.group(id).map_err(|e| failed("TUNSETGROUP", e))?
        }
        device.persist(add).map_err(|e| failed("TUNSETPERSIST", e))
    }

    fn tuntap_show(&mut self) -> Result<()> {
        let links = self.net.root.join("sys/class/net");
        let list = match &self.opt.network {
            Some(name) if !self.opt.dressed && !self.net.fixture() => {
                netns::with_sys(name, || devices(&links))?
            }
            _ => devices(&links),
        };
        let holders = if self.opt.details {
            attached(self.net)
        } else {
            vec![]
        };
        for (_, name, flags, user, group) in list {
            let name = name.as_bytes();
            let mut row = self.out.row();
            row.paint(Some(Paint::Name), [name, b":"].concat());
            row.put("ifname", name);
            let mut words = vec![if flags & TAP != 0 { "tap" } else { "tun" }.to_string()];
            let information = flags & NO_INFORMATION == 0;
            if information {
                words.push("pi".into())
            }
            for (bit, word) in FLAGS {
                if flags & bit != 0 {
                    words.push(word.into())
                }
            }
            // The kernel's flag for a device without packet information is
            // also the one for a device without a filter.
            if information {
                words.push("filter".into())
            }
            if flags & !KNOWN != 0 {
                words.push(format!("{:#x}", flags & !KNOWN))
            }
            row.text(format!(" {}", words.join(" ")));
            row.put("flags", Json::words(words));
            for (word, id) in [("user", user), ("group", group)] {
                if let Some(n) = id {
                    row.text(format!(" {word} {n}"));
                    row.put(word, n)
                }
            }
            if self.opt.details {
                row.text("\n\tAttached to processes:");
                let mut json = vec![];
                for (_, pid, command) in holders.iter().filter(|h| h.0 == name) {
                    row.text(format!("{}({pid})", command.escape_ascii()));
                    json.push(Json::Object(vec![
                        ("name", command.clone().into()),
                        ("pid", (*pid).into()),
                    ]))
                }
                row.put("processes", Json::Array(json))
            }
            self.out.emit(self.w, row)?
        }
        self.out.close(self.w)
    }
}

/// IFLA_TUN_* of if_link.h: how a TUN or TAP device was made.
pub fn shown(row: &mut Row, a: &Attrs) -> Fields {
    let mut json = vec![];
    if let Some(n) = a.u8(3) {
        let kind = match n {
            1 => "tun",
            2 => "tap",
            _ => "unknown",
        };
        put(row, &mut json, "type", &format!("type {kind}"), kind)
    }
    let is = |attr| a.u8(attr).map(|n| n != 0);
    let state = |on| if on { "on" } else { "off" };
    for (word, attr) in [("pi", 4), ("vnet_hdr", 5)] {
        if let Some(on) = is(attr) {
            put(row, &mut json, word, &format!("{word} {}", state(on)), on)
        }
    }
    if let Some(on) = is(7) {
        json.push(("multi_queue", on.into()));
        if on {
            row.text("multi_queue ");
            for (word, attr) in [("numqueues", 8), ("numdisabled", 9)] {
                if let Some(n) = a.u32(attr) {
                    put(row, &mut json, word, &format!("{word} {n}"), n)
                }
            }
        }
    }
    if let Some(on) = is(6) {
        put(
            row,
            &mut json,
            "persist",
            &format!("persist {}", state(on)),
            on,
        )
    }
    let user = a
        .u32(1)
        .map(|id| (id, accounts::user_by_id(id).map(|u| u.name)));
    let group = a
        .u32(2)
        .map(|id| (id, accounts::group_by_id(id).map(|g| g.name)));
    for (word, owner) in [("user", user), ("group", group)] {
        let Some((id, name)) = owner else { continue };
        let name = name.unwrap_or_else(|| id.to_string().into());
        row.text([word.as_bytes(), b" ", &name, b" "].concat());
        json.push((word, name.into()))
    }
    json
}

/// A device's index, name, flags, user, and group.
type Tunnel = (i64, OsString, u16, Option<u32>, Option<u32>);
/// The TUN and TAP devices among the links of a sysfs, by index.
fn devices(links: &Path) -> Vec<Tunnel> {
    let mut list = vec![];
    for entry in std::fs::read_dir(links).into_iter().flatten().flatten() {
        let of = |what: &str| -> Option<i64> {
            let text = std::fs::read_to_string(entry.path().join(what)).ok()?;
            let text = text.trim();
            match text.strip_prefix("0x") {
                Some(hex) => i64::from_str_radix(hex, 16).ok(),
                None => text.parse().ok(),
            }
        };
        // Only these devices have such a file.
        if let Some(flags) = of("tun_flags") {
            let id = |what| of(what).and_then(|n| u32::try_from(n).ok());
            list.push((
                of("ifindex").unwrap_or(0),
                entry.file_name(),
                flags as u16,
                id("owner"),
                id("group"),
            ))
        }
    }
    list.sort();
    list
}
/// The processes that hold a descriptor of a device: its name, the process,
/// and the process's command. proc(5)'s fdinfo names the device in `iff:`.
fn attached(net: &Net) -> Vec<(Vec<u8>, u32, Vec<u8>)> {
    let mut list = vec![];
    let all = std::fs::read_dir(net.root.join("proc"));
    for process in all.into_iter().flatten().flatten() {
        let pid = process.file_name();
        let Some(pid) = pid.to_str().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        let files = std::fs::read_dir(process.path().join("fdinfo"));
        for file in files.into_iter().flatten().flatten() {
            let text = optional(file.path()).unwrap_or_default();
            let device = lines(&text).find_map(|l| {
                let mut words = fields(l);
                (words.next() == Some(b"iff:"))
                    .then(|| words.next())
                    .flatten()
            });
            if let Some(device) = device {
                let mut name = optional(process.path().join("comm")).unwrap_or_default();
                name.truncate(name.trim_ascii_end().len());
                list.push((device.into(), pid, name))
            }
        }
    }
    list.sort();
    list.dedup();
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_shows_its_queues_only_with_several() {
        let shown_as = |list: &[(u16, &[u8])]| {
            let attrs = Attrs(list.to_vec());
            let mut row = Row::default();
            shown(&mut row, &attrs);
            String::from_utf8(row.text).unwrap()
        };
        let tun: [(u16, &[u8]); 5] = [(3, &[1]), (4, &[1]), (5, &[0]), (6, &[1]), (7, &[0])];
        assert_eq!(shown_as(&tun), "type tun pi on vnet_hdr off persist on ");
        // An owner without an account shows as a number.
        let (one, nobody) = (1u32.to_ne_bytes(), 4_000_000_001u32.to_ne_bytes());
        let tap: [(u16, &[u8]); 8] = [
            (3, &[2]),
            (4, &[0]),
            (5, &[1]),
            (6, &[0]),
            (7, &[1]),
            (8, &one),
            (9, &one),
            (1, &nobody),
        ];
        assert_eq!(
            shown_as(&tap),
            "type tap pi off vnet_hdr on multi_queue numqueues 1 numdisabled 1 persist off user 4000000001 "
        );
    }
}
