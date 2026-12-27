//! The commands of each method. They run in the shell, as the ones that a
//! stanza names do, and -v shows them. A kernel without netlink gets the
//! requests in their place where it has them.
use crate::config::{hook, Stanza};
use bu_netcfg::optional;
use std::{cell::RefCell, ffi::OsStr, net::Ipv4Addr as Ip, os::unix::ffi::OsStrExt, path::Path};

pub fn family(word: &[u8]) -> bool {
    matches!(word, b"inet" | b"inet6" | b"ipx" | b"can")
}
/// The methods of interfaces(5).
pub fn known(family: &[u8], word: &[u8]) -> bool {
    match family {
        b"inet" => matches!(
            word,
            b"loopback"
                | b"static"
                | b"manual"
                | b"dhcp"
                | b"bootp"
                | b"tunnel"
                | b"ppp"
                | b"wvdial"
                | b"ipv4ll"
        ),
        b"inet6" => matches!(
            word,
            b"auto"
                | b"loopback"
                | b"static"
                | b"manual"
                | b"dhcp"
                | b"tunnel"
                | b"v4tunnel"
                | b"6to4"
        ),
        b"ipx" => matches!(word, b"static" | b"dynamic"),
        _ => word == b"static",
    }
}

/// A request to a kernel without netlink.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Native {
    Mtu(u32),
    Up(bool),
    Address(Ip, Ip),
    Flush,
    Route(bool, Ip, Option<u32>),
    Dhcp(bool),
}
#[derive(Debug, PartialEq)]
pub enum Action {
    /// A line for the shell, and the requests that do the same.
    Shell(Vec<u8>, Vec<Native>),
    /// Wait for an address to pass duplicate address detection.
    Settle,
    /// Wait for a link-local address.
    LinkLocal,
    /// Something that the stanza does not ask for: an empty line in the trace.
    Nothing,
    /// A command without an option that it needs.
    Missing(&'static str),
}
use Action::*;

/// The DHCP clients that interfaces(5) names, in their order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Client {
    Dhclient,
    Udhcpc,
    Dhcpcd,
    /// Breenix's own, in the kernel.
    Kernel,
    None,
}

/// An interface and a stanza for it.
pub struct Job<'a> {
    pub dev: &'a [u8],
    pub stanza: &'a Stanza,
    pub client: Client,
    /// Whether this is one of all interfaces that -a names.
    pub all: bool,
    /// Its parent and number, if it is a VLAN.
    pub vlan: Option<(&'a [u8], &'a [u8])>,
    pub repeated: Repeated,
}
/// The options with more than one value that the commands made so far use.
#[derive(Default)]
pub struct Repeated {
    /// Those without which the interface does not work.
    pub needed: RefCell<Vec<&'static str>>,
    /// The rest.
    pub other: RefCell<Vec<&'static str>>,
}

/// Options that end the last command of their methods. With two values, the
/// original's shell runs that command with the first one, and fails at the line
/// with the second: by then the interface works.
const AT_THE_END: [&str; 14] = [
    "gateway", "metric", "preferred-lifetime", "dstaddr", // addresses and routes
    "hostname", "client", "vendor", "leasetime", // dhcp
    "bootfile", "server", "hwaddr", // bootp
    "provider", "unit", "options", // ppp and wvdial
];

/// A VLAN's parent and number: "eth0.5" is number 5 on eth0. A name such as
/// "br.prod" can be that of any device, which must not be deleted on the way
/// down. The number of an InfiniBand partition is hexadecimal: its parent is
/// ib0 or the like, or sysfs(5) under `root` says so of another name.
pub fn vlan<'a>(dev: &'a [u8], root: &Path) -> Option<(&'a [u8], &'a [u8])> {
    let end = dev.iter().position(|b| *b == b':').unwrap_or(dev.len());
    let dot = dev[..end].iter().position(|b| *b == b'.')?;
    let (parent, rest) = (&dev[..dot], &dev[dot + 1..end]);
    let numbers = rest.split(|b| *b == b'.');
    let all = |digit: fn(&u8) -> bool| {
        let mut numbers = numbers.clone();
        numbers.all(|n| !n.is_empty() && n.iter().all(digit))
    };
    // ARPHRD_INFINIBAND of the kernel's if_arp.h.
    let partitioned = || {
        let device = root.join("sys/class/net").join(OsStr::from_bytes(parent));
        let kind = optional(device.join("type")).unwrap_or_default();
        parent.starts_with(b"ib") || kind.trim_ascii() == b"32"
    };
    let known = dot > 0
        && (all(u8::is_ascii_digit) || all(u8::is_ascii_hexdigit) && partitioned());
    known.then_some((parent, numbers.clone().next()?))
}

fn number(text: &[u8]) -> Option<u32> {
    std::str::from_utf8(text).ok()?.parse().ok()
}
fn ipv4(text: &[u8]) -> Option<Ip> {
    std::str::from_utf8(text).ok()?.parse().ok()
}
fn shell(parts: &[&[u8]]) -> Action {
    Shell(parts.concat(), Vec::new())
}

/// Take the options of the command line, give the values that a stanza leaves
/// out, and write the others as the commands take them. The environment of a
/// stanza's commands has them too, and ifquery(8) shows them in this order.
pub fn complete(stanza: &Stanza, dev: &[u8], given: &[(Vec<u8>, Vec<u8>)]) -> Stanza {
    let mut s = stanza.clone();
    let method = (&stanza.family[..], &stanza.method[..]);
    let fixed: &[(&str, &str)] = match method {
        (b"inet", b"static") => &[("broadcast", "+")],
        (b"inet6", b"static") => &[
            ("autoconf", "0"),
            ("preferred-lifetime", ""),
            ("dad-attempts", "60"),
            ("dad-interval", "0.1"),
        ],
        (b"inet6", b"auto" | b"dhcp") => &[
            ("accept_ra", if method.1 == b"auto" { "2" } else { "1" }),
            ("request_prefix", "0"),
            ("ll-attempts", "60"),
            ("ll-interval", "0.1"),
        ],
        (b"inet6", b"v4tunnel" | b"6to4") => &[("preferred-lifetime", "")],
        _ => &[],
    };
    for (name, value) in fixed {
        if s.option(name).is_none() {
            s.set(name, value.as_bytes());
        }
    }
    for (name, value) in given.iter().filter(|o| !o.1.is_empty()) {
        match std::str::from_utf8(name) {
            _ if hook(name) => s.add(name, value),
            Ok(name) => s.set(name, value),
            Err(_) => {}
        }
    }
    if let Some(value) = s.whole("hwaddress").map(<[u8]>::to_vec) {
        let value = match value.strip_prefix(b"ether ") {
            Some(address) => address.trim_ascii().to_vec(),
            None if value == b"random" => random_address(),
            None => value,
        };
        s.set("hwaddress", &value);
    }
    match method {
        (b"inet", b"static") => {
            // As in the original, the first prefix length ends the option.
            let first = s.option("address").filter(|text| text.contains(&b'/'));
            let Some(text) = first.or(s.whole("address")).map(<[u8]>::to_vec) else {
                return s;
            };
            s.hidden = s.whole("address") != Some(&text);
            let slash = text.iter().position(|b| *b == b'/');
            let (address, prefix) = text.split_at(slash.unwrap_or(text.len()));
            let (prefix, ip) = (prefix.strip_prefix(b"/").unwrap_or(b""), ipv4(address));
            // Without a mask, the address has that of its class.
            let class = ip.map(|ip| match ip.octets()[0] {
                0..=127 => 8,
                128..=191 => 16,
                192..=223 => 24,
                _ => 32,
            });
            let length = if prefix.is_empty() { class } else { number(prefix) };
            let mask = match (s.whole("netmask"), length) {
                (Some(mask), _) => mask.to_vec(),
                (None, Some(length @ 0..=32)) if ip.is_some() => {
                    dotted(length).to_string().into_bytes()
                }
                (None, Some(_)) if ip.is_some() => prefix.to_vec(),
                (None, None) if ip.and(ipv4(prefix)).is_some() => prefix.to_vec(),
                // ip(8) then says what is wrong, with the words of the file.
                _ => text.clone(),
            };
            let broadcast = s.whole("broadcast").unwrap_or(b"+").to_vec();
            let broadcast = match (&broadcast[..], ip, ipv4(&mask)) {
                (b"+" | b"-", Some(ip), Some(mask)) => {
                    let (ip, mask) = (ip.to_bits(), mask.to_bits());
                    let all = match (&broadcast[..], mask) {
                        // Both addresses of such a network are hosts' (RFC 3021).
                        (b"+", 0xffff_fffe) => u32::MAX,
                        (b"-", 0xffff_fffe) => 0,
                        (b"+", _) => ip | !mask,
                        _ => ip & mask,
                    };
                    Ip::from_bits(all).to_string().into_bytes()
                }
                _ => broadcast,
            };
            if slash.is_some() {
                s.set("address", address);
            }
            s.set("netmask", &mask);
            s.set("broadcast", &broadcast);
        }
        (b"inet6", b"static") => {
            if let Some(text) = s.whole("address").map(<[u8]>::to_vec) {
                if let Some(slash) = text.iter().position(|b| *b == b'/') {
                    s.set("address", &text[..slash]);
                    if s.option("netmask").is_none() {
                        s.set("netmask", &text[slash + 1..]);
                    }
                }
            }
            if s.option("gateway").is_some() && s.option("accept_ra").is_none() {
                s.set("accept_ra", b"0");
            }
        }
        (b"inet6", b"6to4") => {
            if let Some(local) = s.option("local") {
                let text = match ipv4(local).map(|ip| ip.octets()) {
                    Some([a, b, c, d]) => format!("{a:02x}{b:02x}:{c:02x}{d:02x}").into_bytes(),
                    // ip(8) refuses it first.
                    None => local.to_vec(),
                };
                s.set("hexaddress", &text);
            }
        }
        _ => {}
    }
    // The address of another name of a device is not one to start from.
    if dev.contains(&b':') && s.option("preferred-lifetime").is_some() {
        if let (b"inet6", b"static" | b"v4tunnel" | b"6to4") = method {
            s.set("preferred-lifetime", b"0");
        }
    }
    s
}
fn dotted(length: u32) -> Ip {
    Ip::from_bits(u32::MAX.checked_shl(32 - length).unwrap_or(0))
}
/// A local unicast hardware address.
fn random_address() -> Vec<u8> {
    use std::io::Read;
    let mut b = [0; 6];
    let read = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b));
    if read.is_err() {
        return b"random".to_vec();
    }
    b[0] = b[0] & 0xfe | 2;
    let text = b.map(|b| format!("{b:02x}")).join(":");
    text.into_bytes()
}

impl Job<'_> {
    fn note(&self, name: &'static str, list: &RefCell<Vec<&'static str>>) {
        let several = self.stanza.whole(name).is_some_and(|v| v.contains(&b'\n'));
        let mut list = list.borrow_mut();
        if several && !list.contains(&name) {
            list.push(name);
        }
    }
    /// The first value of an option, for a command that must work.
    fn option(&self, name: &'static str) -> Option<&[u8]> {
        let list = match AT_THE_END.contains(&name) {
            true => &self.repeated.other,
            false => &self.repeated.needed,
        };
        self.note(name, list);
        self.stanza.option(name)
    }
    /// The first value of an option, for a setting that may fail.
    fn setting(&self, name: &'static str) -> Option<&[u8]> {
        self.note(name, &self.repeated.other);
        self.stanza.option(name)
    }
    /// Wait for an address of IPv6. The options for that are read during the wait.
    fn waiting(&self, action: Action) -> Action {
        let names = match action {
            Settle => ["dad-attempts", "dad-interval"],
            _ => ["ll-attempts", "ll-interval"],
        };
        for name in names {
            self.setting(name);
        }
        action
    }
    /// A word and an option's value, if the stanza has it.
    fn with(&self, word: &str, name: &'static str) -> Vec<u8> {
        self.option(name).filter(|v| !v.is_empty()).map_or_else(Vec::new, |value| {
            [word.as_bytes(), b" ", value].concat()
        })
    }
    /// Whether this is another name or a VLAN of a device, which stays up.
    fn shared(&self) -> bool {
        self.dev.contains(&b':') || self.vlan.is_some()
    }
    /// The commands before all others of an interface that comes up.
    pub fn first(&self) -> Vec<Action> {
        let mut list = Vec::new();
        if self.stanza.implicit {
            list.push(Shell(
                b"ip link set up dev lo 2>/dev/null".to_vec(),
                vec![Native::Up(true)],
            ));
        }
        if let Some((parent, id)) = self.vlan {
            let end = self.dev.iter().position(|b| *b == b':');
            let dev = &self.dev[..end.unwrap_or(self.dev.len())];
            // ip(8) reads a leading zero as octal.
            let decimal = number(id).map_or(id.to_vec(), |id| id.to_string().into_bytes());
            list.push(shell(&[
                b"if test -d /sys/class/net/", parent,
                b" &&         ! ip link show ", dev,
                b" >/dev/null 2>&1;     then         if test `cat /sys/class/net/", parent,
                b"/type` -eq 32; then             echo 0x", id,
                b" > /sys/class/net/", parent,
                b"/create_child;         else             ip link set up dev ", parent,
                b";             ip link add link ", parent,
                b" name ", dev, b" type vlan id ", &decimal,
                b"; \tfi;     fi",
            ]));
        }
        list.push(match self.stanza.whole("description") {
            None => Nothing,
            Some(text) => {
                let mut quoted = Vec::new();
                for byte in text {
                    if matches!(byte, b'"' | b'$' | b'`' | b'\\') {
                        quoted.push(b'\\');
                    }
                    quoted.push(*byte);
                }
                shell(&[b"ip link set ", self.dev, b" alias \"", &quoted, b"\""])
            }
        });
        list
    }
    /// The commands after all others of an interface that goes down.
    pub fn last(&self) -> Vec<Action> {
        let mut list = Vec::new();
        if self.stanza.implicit {
            list.push(Shell(
                b"ip link set down dev lo 2>/dev/null".to_vec(),
                vec![Native::Up(false)],
            ));
        }
        // Another name of a VLAN leaves the VLAN.
        if let (Some((parent, id)), false) = (self.vlan, self.dev.contains(&b':')) {
            list.push(shell(&[
                b"if test -d /sys/class/net/", parent,
                b"/device/infiniband; then         if test `cat /sys/class/net/", parent,
                b"/type` -eq 32; then             echo 0x", id,
                b" > /sys/class/net/", parent,
                b"/delete_child;         fi     else         ip link del ", self.dev,
                b";     fi",
            ]));
        }
        list.push(Nothing);
        list
    }

    /// The options that the method cannot do without, of those that are not
    /// there.
    pub fn missing(&self, up: bool) -> Vec<&'static str> {
        let method = (&self.stanza.family[..], &self.stanza.method[..]);
        let needed: &[&'static str] = match method {
            (b"inet" | b"inet6", b"static") => &["address"],
            (b"ipx", b"static") if up => &["frame", "netnum"],
            (b"ipx", _) => &["frame"],
            _ if !up => &[],
            // As in the original, only the ones of its first line that fails.
            (b"inet", b"tunnel") => {
                let first = &["mode", "endpoint"];
                match first.iter().all(|name| self.stanza.option(name).is_some()) {
                    true => &["address", "netmask"],
                    false => first,
                }
            }
            (b"inet6", b"tunnel") => &["mode", "endpoint"],
            (b"inet6", b"v4tunnel") => &["endpoint"],
            (b"inet6", b"6to4") => &["local"],
            (b"can", _) => &["bitrate"],
            _ => &[],
        };
        let absent = |name: &&&'static str| self.stanza.option(name).is_none();
        needed.iter().filter(absent).copied().collect()
    }

    /// What the address of a tunnel cannot be. The original finds out from
    /// ip(8), when the tunnel is there already.
    pub fn wrong(&self) -> Option<&'static str> {
        let method = (&self.stanza.family[..], &self.stanza.method[..]);
        if !matches!(method, (b"inet" | b"inet6", b"tunnel") | (b"inet6", b"v4tunnel")) {
            return None;
        }
        let address = self.stanza.option("address")?;
        self.stanza.option("netmask")?;
        if address.contains(&b'/') {
            return Some("address and netmask both give a prefix length");
        }
        (method == (b"inet6", b"tunnel") && address.contains(&b':'))
            .then_some("an address with a netmask must be one of IPv4 in this method")
    }
    /// The line that makes a tunnel, and the one that brings it up.
    fn tunnel(&self, command: &str, mode: &[u8], remote: &[u8], end: &[u8]) -> [Action; 2] {
        let dev = self.dev;
        [
            shell(&[
                command.as_bytes(), b" tunnel add ", dev, b" mode ", mode, b" remote ", remote,
                b" ", &self.with("local", "local"), b"        ", &self.with("ttl", "ttl"), end,
            ]),
            shell(&[b"ip link set ", dev, b" up ", &self.with("mtu", "mtu")]),
        ]
    }
    /// The gateway's line, with the spaces of the trace.
    fn gateway(&self, before: &str, after: &str, add: bool) -> Action {
        let Some(gateway) = self.option("gateway") else {
            return Nothing;
        };
        let metric = self.with("metric", "metric");
        let text = [
            before.as_bytes(), gateway, b" ", &metric, b" dev ", self.dev, after.as_bytes(),
        ]
        .concat();
        let metric = self.option("metric").map(number);
        let native = match (ipv4(gateway), metric) {
            (Some(gateway), None | Some(Some(_))) => {
                vec![Native::Route(add, gateway, metric.flatten())]
            }
            _ => Vec::new(),
        };
        Shell(text, native)
    }
    /// `ip addr add` and `ip addr del` of the inet static method.
    fn address4(&self, verb: &str) -> Action {
        let Some(address) = self.option("address") else {
            return Missing("address");
        };
        let mask = self.option("netmask").unwrap_or_default();
        let broadcast = self.option("broadcast").unwrap_or_default();
        let (peer, scope) = (self.with("peer", "pointopoint"), self.with("scope", "scope"));
        let text = [
            b"ip addr ", verb.as_bytes(), b" ", address, b"/", mask, b" broadcast ", broadcast,
            b" \t", &peer, b" ", &scope, b" dev ", self.dev, b" label ", self.dev,
        ]
        .concat();
        // The kernel's own request sets the broadcast address by the mask.
        let mask = ipv4(mask).or_else(|| number(mask).filter(|n| *n <= 32).map(dotted));
        let plain = |ip: Ip, mask: Ip| {
            let highest = Ip::from_bits(ip.to_bits() | !mask.to_bits());
            let usual = broadcast == b"+" || ipv4(broadcast) == Some(highest);
            peer.is_empty() && scope.is_empty() && (usual || mask.to_bits() == 0xffff_fffe)
        };
        let native = match (ipv4(address), mask) {
            (Some(ip), Some(mask)) if verb == "add" && plain(ip, mask) => {
                vec![Native::Address(ip, mask)]
            }
            _ => Vec::new(),
        };
        Shell(text, native)
    }
    fn down(&self, end: &str) -> Action {
        let text = [b"ip link set dev ", self.dev, b" down", end.as_bytes()].concat();
        Shell(text, vec![Native::Up(false)])
    }
    fn flush(&self, family: &str, end: &str) -> Action {
        let text = [
            b"ip ", family.as_bytes(), b" addr flush dev ", self.dev, end.as_bytes(),
        ]
        .concat();
        let native = if family == "-4" { vec![Native::Flush] } else { Vec::new() };
        Shell(text, native)
    }
    fn set(&self, option: &'static str, word: &str) -> Action {
        let value = self.with(word, option);
        if value.is_empty() {
            return Nothing;
        }
        let mtu = self.option(option).filter(|_| option == "mtu").and_then(number);
        let text = [b"ip link set dev ", self.dev, b" ", &value].concat();
        Shell(text, mtu.map(Native::Mtu).into_iter().collect())
    }
    /// The start of a command that sets one of the device's IPv6 parameters.
    /// sysctl(8) has a slash for the dot of a VLAN's name.
    fn conf(&self) -> Vec<u8> {
        let dev = self.dev.iter().map(|b| if *b == b'.' { b'/' } else { *b });
        b"sysctl -q -e -w net.ipv6.conf.".iter().copied().chain(dev).collect()
    }
    fn sysctl(&self, name: &str, option: &'static str) -> Action {
        self.setting(option).map_or(Nothing, |value| {
            shell(&[&self.conf(), b".", name.as_bytes(), b"=", value])
        })
    }
    fn mtu6(&self) -> Action {
        self.setting("mtu").map_or(Nothing, |mtu| {
            shell(&[
                b"if [ \"$(cat /sys/class/net/", self.dev, b"/mtu)\" -lt ", mtu,
                b" ]; then ip link set dev ", self.dev, b" mtu ", mtu,
                b"; else ", &self.conf(), b".mtu=", mtu, b"; fi",
            ])
        })
    }
    /// An IPv6 address of the static method, with its prefix.
    fn address6(&self) -> Option<Vec<u8>> {
        let mut text = self.option("address")?.to_vec();
        if let Some(prefix) = self.option("netmask") {
            text.push(b'/');
            text.extend(prefix);
        }
        Some(text)
    }
    fn dhcp_options(&self) -> bool {
        let names = ["hostname", "metric", "leasetime", "vendor", "client"];
        names.iter().any(|name| self.stanza.option(name).is_some())
    }
    fn dhcp4(&self, up: bool) -> Action {
        let dev = self.dev;
        let part = |word, name| [&self.with(word, name)[..], b" "].concat();
        match self.client {
            Client::Kernel if self.dhcp_options() => shell(&[
                b"echo 'The DHCP client of the kernel takes no options.' >&2; false",
            ]),
            Client::Kernel => {
                let verb: &[u8] = if up { b"dhcp renew " } else { b"dhcp release " };
                Shell([verb, dev].concat(), vec![Native::Dhcp(up)])
            }
            Client::Dhclient => {
                let own = self.option("client").map_or(Vec::new(), |client| {
                    [b"[ \"", client, b"\" = no ] && CLIENT=\"\";"].concat()
                });
                let metric = self.option("metric").map_or(Vec::new(), |metric| {
                    [b"-e IF_METRIC=", metric].concat()
                });
                let (release, end): (&[u8], _) = match up {
                    true => (b"", [b" \t", &metric[..]].concat()),
                    false => (b"-r ", Vec::new()),
                };
                shell(&[
                    b"CLIENT=\"-i\"; ", &own, b" dhclient -4 -v $CLIENT ", release,
                    b"-pf /run/dhclient.", dev, b".pid -lf /var/lib/dhcp/dhclient.", dev,
                    b".leases -I -df /var/lib/dhcp/dhclient6.", dev, b".leases ", dev, &end,
                ])
            }
            Client::Udhcpc if up => {
                let name = self.option("hostname").map_or(Vec::new(), |name| {
                    [b"-x hostname:", name].concat()
                });
                shell(&[b"udhcpc -n -p /run/udhcpc.", dev, b".pid -i ", dev, b" ", &name])
            }
            Client::Udhcpc => {
                let file = [b"/run/udhcpc.", dev, b".pid"].concat();
                shell(&[
                    b"if test -f ", &file, b"; then kill -USR2 $(cat ", &file,
                    b"); kill -TERM $(cat ", &file, b"); fi",
                ])
            }
            Client::Dhcpcd if up => shell(&[
                b"dhcpcd ", &part("-h", "hostname"), &part("-i", "vendor"), &part("-I", "client"),
                b"           ", &part("-l", "leasetime"), &part("-m", "metric"), dev,
            ]),
            Client::Dhcpcd => shell(&[b"dhcpcd -k ", dev]),
            Client::None => shell(&[b"echo 'No DHCP client software found!' >&2; false"]),
        }
    }
    fn dhcp6(&self, flags: &str) -> Action {
        if self.client == Client::Kernel {
            // It asks a server by itself when a router says that there is one,
            // and gives an address back when it is removed.
            if flags.ends_with("-r") {
                return self.flush("-6", " dynamic");
            }
            return shell(&[
                b"test -e /proc/breenix/dhcp6 || ",
                b"{ echo 'This kernel has no DHCPv6 client.' >&2; false; }",
            ]);
        }
        if self.client != Client::Dhclient {
            return shell(&[b"echo 'No DHCPv6 client software found!' >&2; false"]);
        }
        let dev = self.dev;
        let prefix = self.setting("request_prefix") == Some(b"1");
        let (flags, prefix) = match (flags, prefix) {
            ("-1 -v -S", true) => ("-v -P", ""),
            ("-v", true) => ("-v", "-P -N "),
            (flags, _) => (flags, ""),
        };
        shell(&[
            b"dhclient -6 ", flags.as_bytes(), b" -pf /run/dhclient6.", dev,
            b".pid -lf /var/lib/dhcp/dhclient6.", dev, b".leases -I ", prefix.as_bytes(),
            b"-df /var/lib/dhcp/dhclient.", dev, b".leases ", dev,
        ])
    }

    /// The commands that bring the interface up. The method is not one that
    /// this program knows how to configure if there are none.
    pub fn commands(&self, up: bool) -> Option<Vec<Action>> {
        let s = self.stanza;
        let dev = self.dev;
        const QUIET: &str = " 2>/dev/null || true";
        const LOAD: &[u8] = b"modprobe -q net-pf-10 > /dev/null 2>&1 || true # ignore failure.";
        let link_up = |parts: &[&[u8]]| {
            shell(&[b"ip link set dev ", dev, &parts.concat(), b" up"])
        };
        let hardware = self.with("address", "hwaddress");
        // Router advertisements that no longer count leave addresses behind.
        let forget = || {
            (self.setting("accept_ra") == Some(b"0"))
                .then(|| shell(&[b"ip addr flush dev ", dev, b" mngtmpaddr"]))
        };
        let wants_dhcp = || self.setting("dhcp") == Some(b"1");
        Some(match (&s.family[..], &s.method[..], up) {
            (b"inet", b"loopback", _) if s.implicit => Vec::new(),
            (b"inet", b"loopback", _) => {
                let word: &[u8] = if up { b" up" } else { b" down" };
                let text = [b"ip link set dev ", dev, word].concat();
                vec![Shell(text, vec![Native::Up(up)])]
            }
            (b"inet", b"static", true) => {
                let mtu = self.with("mtu", "mtu");
                let link = [b"ip link set dev ", dev, b" ", &mtu, b" ", &hardware, b" up"].concat();
                let size = self.option("mtu").map(number);
                let mut native: Vec<_> = size.flatten().map(Native::Mtu).into_iter().collect();
                native.push(Native::Up(true));
                if !hardware.is_empty() || size == Some(None) {
                    native.clear();
                }
                vec![
                    self.address4("add"),
                    Shell(link, native),
                    self.gateway(" ip route add default via ", " onlink ", true),
                ]
            }
            (b"inet", b"static", false) => {
                let end = " 2>&1 1>/dev/null || true ";
                let mut list = vec![
                    self.gateway(" ip route del default via ", end, false),
                    self.address4("del"),
                ];
                if !self.shared() {
                    list.extend([self.flush("-4", ""), self.down("")]);
                }
                list
            }
            (b"inet", b"manual", true) => vec![
                self.set("mtu", "mtu"),
                self.set("hwaddress", "address"),
                Shell(
                    [b"ip link set dev ", dev, b" up", QUIET.as_bytes()].concat(),
                    vec![Native::Up(true)],
                ),
            ],
            (b"inet", b"manual", false) if self.shared() => Vec::new(),
            // Something else can use the link until the system stops.
            (b"inet", b"manual", false) if self.all => vec![self.flush("-4", QUIET)],
            (b"inet", b"manual", false) => vec![self.flush("-4", QUIET), self.down(QUIET)],
            (b"inet", b"dhcp", true) => vec![self.set("hwaddress", "address"), self.dhcp4(true)],
            (b"inet", b"dhcp", false) => {
                let mut list = vec![self.dhcp4(false)];
                if !self.shared() {
                    list.push(self.down(""));
                }
                list
            }
            (b"inet", b"bootp", true) => vec![shell(&[
                b"bootpc ", &self.with("--bootfile", "bootfile"), b" --dev ", dev, b" ",
                &self.with("--server", "server"), b"            ",
                &self.with("--hwaddr", "hwaddr"), b" --returniffail --serverbcast",
            ])],
            (b"inet", b"bootp", false) if self.shared() => Vec::new(),
            (b"inet", b"bootp", false) => vec![self.down("")],
            (b"inet", b"ppp", true) => vec![shell(&[
                b"pon ", self.option("provider").unwrap_or_default(), b" ",
                &self.with("unit", "unit"), b" ", self.option("options").unwrap_or_default(),
            ])],
            (b"inet", b"ppp", false) => {
                vec![shell(&[b"poff ", self.option("provider").unwrap_or_default()])]
            }
            (b"inet", b"wvdial", up) => {
                let (verb, end): (&[u8], _) = match up {
                    true => {
                        let provider = self.option("provider").map_or(Vec::new(), |provider| {
                            [b" ", provider, b" "].concat()
                        });
                        (b"start", [b" -b -m -- ", &provider[..]].concat())
                    }
                    false => (b"stop", b" -s 2".to_vec()),
                };
                vec![shell(&[
                    b"start-stop-daemon --", verb, b" -x /usr/bin/wvdial",
                    b"                       -p /run/wvdial.", dev, b".pid", &end,
                ])]
            }
            (b"inet", b"ipv4ll", true) => vec![shell(&[b"avahi-autoipd -D ", dev])],
            (b"inet", b"ipv4ll", false) => vec![shell(&[b"avahi-autoipd --kill ", dev])],

            (b"inet6", b"loopback", true) => vec![
                shell(&[b"ip link set dev ", dev, b" up 2>/dev/null"]),
                shell(&[b"ip addr add dev ", dev, b" ::1 2>/dev/null"]),
            ],
            (b"inet6", b"loopback", false) => vec![
                shell(&[b"ip addr del dev ", dev, b" ::1 2>/dev/null"]),
                self.down(" 2>/dev/null"),
            ],
            (b"inet6", b"static", true) => {
                let mut list = vec![
                    shell(&[LOAD]),
                    self.sysctl("use_tempaddr", "privext"),
                    self.sysctl("accept_ra", "accept_ra"),
                    self.sysctl("autoconf", "autoconf"),
                    self.mtu6(),
                ];
                list.extend(forget());
                list.push(link_up(&[b" ", &hardware]));
                let detect = self.setting("dad-attempts") != Some(b"0");
                list.push(match self.address6() {
                    None => Missing("address"),
                    Some(address) => shell(&[
                        b"ip -6 addr add ", &address, b" ", &self.with("scope", "scope"),
                        b" dev ", dev, b" ", &self.with("preferred_lft", "preferred-lifetime"),
                        if detect { b"" } else { b" nodad" },
                    ]),
                });
                list.push(self.gateway(" ip -6 route replace default via ", " onlink ", true));
                if detect {
                    list.push(self.waiting(Settle));
                }
                list
            }
            (b"inet6", b"static", false) => {
                let mut list = vec![
                    self.gateway(" ip -6 route del default via ", " ", false),
                    match self.address6() {
                        None => Missing("address"),
                        Some(address) => shell(&[
                            b"ip -6 addr del ", &address, b" ", &self.with("scope", "scope"),
                            b" dev ", dev,
                        ]),
                    },
                ];
                if !self.shared() {
                    list.extend([self.flush("-6", ""), self.down("")]);
                }
                list
            }
            (b"inet6", b"auto", true) => {
                let mut list = vec![
                    shell(&[LOAD]),
                    self.sysctl("use_tempaddr", "privext"),
                    self.sysctl("accept_ra", "accept_ra"),
                    shell(&[&self.conf(), b".autoconf=1"]),
                ];
                list.extend(forget());
                list.push(link_up(&[]));
                if wants_dhcp() {
                    list.extend([self.waiting(LinkLocal), self.dhcp6("-1 -v -S")]);
                }
                list
            }
            (b"inet6", b"auto", false) => {
                let mut list = Vec::new();
                if wants_dhcp() {
                    list.push(self.dhcp6("-v -r"));
                }
                list.push(self.flush("-6", " scope global"));
                if !self.shared() {
                    list.push(self.down(""));
                }
                list
            }
            (b"inet6", b"dhcp", true) => {
                let mut list = vec![
                    shell(&[LOAD]),
                    self.sysctl("accept_ra", "accept_ra"),
                    self.sysctl("autoconf", "autoconf"),
                ];
                list.extend(forget());
                let wait = self.waiting(LinkLocal);
                list.extend([link_up(&[b" ", &hardware]), wait, self.dhcp6("-v")]);
                list
            }
            (b"inet6", b"dhcp", false) => {
                let mut list = vec![self.dhcp6("-v -r")];
                if !self.shared() {
                    list.push(self.down(""));
                }
                list
            }
            (b"inet6", b"manual", true) => vec![
                self.mtu6(),
                self.set("hwaddress", "address"),
                shell(&[b"ip link set dev ", dev, b" up", QUIET.as_bytes()]),
            ],
            (b"inet6", b"manual", false) => {
                let mut list = vec![self.down(QUIET)];
                if !self.shared() {
                    list.insert(0, self.flush("-6", QUIET));
                }
                list
            }
            (b"inet", b"tunnel", true) => {
                let mode = self.option("mode").unwrap_or_default();
                let remote = self.option("endpoint").unwrap_or_default();
                let mut list = Vec::from(self.tunnel("ip", mode, remote, b""));
                list.extend([
                    shell(&[
                        b"ip addr add ", self.option("address").unwrap_or_default(), b"/",
                        self.option("netmask").unwrap_or_default(), b" dev ", dev, b" ",
                        &self.with("peer", "dstaddr"),
                    ]),
                    self.gateway(" ip route add default via ", " onlink ", true),
                ]);
                list
            }
            (b"inet", b"tunnel", false) | (b"inet6", b"v4tunnel", false) => {
                vec![shell(&[b"ip tunnel del ", dev])]
            }
            (b"inet6", b"tunnel", true) => {
                let mode = self.option("mode").unwrap_or_default();
                let remote = self.option("endpoint").unwrap_or_default();
                let limit = [b" ", &self.with("encaplimit", "encaplimit")[..]].concat();
                let mut list = Vec::from(self.tunnel("ip -6", mode, remote, &limit));
                // A mask is there for an IPv4 address in the tunnel. Without
                // one, the address is not used.
                let (address, route) = match self.option("netmask") {
                    None => (Nothing, "ip -6 route add ::/0 via "),
                    Some(mask) => {
                        let address = self.option("address").map_or(Nothing, |address| {
                            shell(&[
                                b"ip -4 addr add ", address, b"/", mask, b" dev ", dev, b" ",
                                &self.with("peer", "dstaddr"), b" ",
                            ])
                        });
                        (address, "ip -4 route add 0.0.0.0/0 via ")
                    }
                };
                list.extend([address, self.gateway(route, " onlink ", true)]);
                list
            }
            (b"inet6", b"tunnel", false) => vec![shell(&[b"ip -6 tunnel del ", dev])],
            (b"inet6", b"v4tunnel", true) => {
                let remote = self.option("endpoint").unwrap_or_default();
                let mut list = vec![shell(&[LOAD])];
                list.extend(self.tunnel("ip", b"sit", remote, b""));
                list.push(self.address6().map_or(Nothing, |address| {
                    let lifetime = self.with("preferred_lft", "preferred-lifetime");
                    shell(&[b" ip addr add ", &address, b" dev ", dev, b" ", &lifetime, b" "])
                }));
                list.push(self.option("gateway").map_or(Nothing, |gateway| {
                    shell(&[b" ip route add ", gateway, b" dev ", dev, b" "])
                }));
                list.push(self.gateway(" ip route add ::/0 via ", " onlink ", true));
                list
            }
            (b"inet6", b"6to4", true) => {
                let mut list = vec![shell(&[LOAD])];
                list.extend(self.tunnel("ip", b"sit", b"any", b""));
                list.push(shell(&[
                    b"ip addr add 2002:", self.option("hexaddress").unwrap_or_default(),
                    b"::1/16 dev ", dev, b" ",
                    &self.with("preferred_lft", "preferred-lifetime"),
                ]));
                // The anycast address of the relays (RFC 3068).
                list.push(shell(&[
                    b"ip route add 2000::/3 via ::192.88.99.1 ",
                    &self.with("metric", "metric"), b" dev ", dev,
                ]));
                list
            }
            (b"inet6", b"6to4", false) => vec![
                shell(&[b"ip -6 route flush dev ", dev]),
                self.down(""),
                shell(&[b"ip tunnel del ", dev]),
            ],
            (b"can", _, true) => {
                let set = [b"ip link set ", dev, b" type can "].concat();
                let bitrate = self.option("bitrate").unwrap_or_default();
                let mut list = vec![shell(&[&set, b"bitrate ", bitrate])];
                for (option, word) in [
                    ("loopback", "loopback"),
                    ("listenonly", "listen-only"),
                    ("triple", "triple-sampling"),
                    ("oneshot", "one-shot"),
                    ("berr", "berr-reporting"),
                    ("restart-ms", "restart-ms"),
                ] {
                    list.push(self.option(option).map_or(Nothing, |value| {
                        shell(&[b" ", &set, word.as_bytes(), b" ", value, b" "])
                    }));
                }
                list.push(shell(&[b"ip link set ", dev, b" up"]));
                list
            }
            (b"can", _, false) => vec![shell(&[b"ip link set ", dev, b" down"])],
            (b"ipx", method, up) => {
                let Some(frame) = self.option("frame") else {
                    return Some(vec![Missing("frame")]);
                };
                let network = match (method, up) {
                    (b"static", true) => {
                        [b" ", self.option("netnum").unwrap_or_default()].concat()
                    }
                    _ => Vec::new(),
                };
                let verb: &[u8] = if up { b"add " } else { b"del " };
                vec![shell(&[b"ipx_interface ", verb, dev, b" ", frame, &network])]
            }
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trace(family: &str, method: &str, options: &[(&str, &str)], up: bool) -> Vec<String> {
        let mut stanza = Stanza {
            family: family.into(),
            method: method.into(),
            ..Stanza::default()
        };
        for (name, value) in options {
            stanza.add(name.as_bytes(), value.as_bytes());
        }
        let job = Job {
            dev: b"e0",
            stanza: &complete(&stanza, b"e0", &[]),
            client: Client::Dhclient,
            all: false,
            vlan: None,
            repeated: Default::default(),
        };
        let text = |action| match action {
            Shell(text, _) => String::from_utf8(text).unwrap(),
            other => format!("{other:?}"),
        };
        job.commands(up).unwrap().into_iter().map(text).collect()
    }

    // The commands of the reference for the same stanzas.
    #[test]
    fn masks_and_broadcast_addresses() {
        for (address, options, shown) in [
            ("192.0.2.5/24", &[][..], "192.0.2.5/255.255.255.0 broadcast 192.0.2.255"),
            ("192.0.2.5", &[], "192.0.2.5/255.255.255.0 broadcast 192.0.2.255"),
            ("10.0.0.1", &[], "10.0.0.1/255.0.0.0 broadcast 10.255.255.255"),
            ("192.0.2.5/31", &[], "192.0.2.5/255.255.255.254 broadcast 255.255.255.255"),
            ("192.0.2.5/31", &[("broadcast", "-")], "192.0.2.5/255.255.255.254 broadcast 0.0.0.0"),
            ("192.0.2.5/32", &[], "192.0.2.5/255.255.255.255 broadcast 192.0.2.5"),
            ("192.0.2.5/24", &[("broadcast", "-")], "192.0.2.5/255.255.255.0 broadcast 192.0.2.0"),
            ("192.0.2.5/25", &[("netmask", "24")], "192.0.2.5/24 broadcast +"),
            ("192.0.2.5/24", &[("broadcast", "192.0.2.7")], "192.0.2.5/255.255.255.0 broadcast 192.0.2.7"),
        ] {
            let mut all = vec![("address", address)];
            all.extend(options);
            let first = &trace("inet", "static", &all, true)[0];
            assert_eq!(*first, format!("ip addr add {shown} \t  dev e0 label e0"));
        }
    }

    #[test]
    fn a_wrong_prefix_reaches_ip_unchanged() {
        let list = trace("inet", "static", &[("address", "192.0.2.5/33")], true);
        assert!(list[0].starts_with("ip addr add 192.0.2.5/33 broadcast + "), "{}", list[0]);
    }

    #[test]
    fn the_first_value_counts_at_the_end_of_the_last_command() {
        let once = &[("address", "192.0.2.5/24"), ("gateway", "192.0.2.1"), ("metric", "5")];
        let twice = [&once[..], &[("gateway", "192.0.2.2"), ("metric", "6")]].concat();
        assert_eq!(trace("inet", "static", &twice, true), trace("inet", "static", once, true));
        let once = &[("client", "no"), ("metric", "5")];
        let twice = [&once[..], &[("client", "no"), ("metric", "6")]].concat();
        assert_eq!(trace("inet", "dhcp", &twice, true), trace("inet", "dhcp", once, true));
    }

    #[test]
    fn an_option_of_a_wait_that_is_given_twice_is_named() {
        for (method, names) in [("static", ["dad-attempts", "dad-interval"]), ("dhcp", ["ll-attempts", "ll-interval"])] {
            let mut stanza = Stanza {
                family: b"inet6".to_vec(),
                method: method.into(),
                ..Stanza::default()
            };
            stanza.add(b"address", b"2001:db8::1/64");
            for name in names {
                stanza.add(name.as_bytes(), b"2");
                stanza.add(name.as_bytes(), b"3");
            }
            let stanza = &complete(&stanza, b"e0", &[]);
            let job = Job { dev: b"e0", stanza, client: Client::Dhclient, all: false, vlan: None, repeated: Default::default() };
            job.commands(true).unwrap();
            assert_eq!(job.repeated.other.take(), names);
            assert!(job.repeated.needed.take().is_empty());
        }
    }

    #[test]
    fn the_kernel_leases_ipv6_addresses_by_itself() {
        let stanza = Stanza {
            family: b"inet6".to_vec(),
            method: b"dhcp".to_vec(),
            ..Stanza::default()
        };
        let stanza = &complete(&stanza, b"e0", &[]);
        let job = Job { dev: b"e0", stanza, client: Client::Kernel, all: false, vlan: None, repeated: Default::default() };
        let starts = |action: &Action, with: &[u8]| match action {
            Shell(text, _) => text.starts_with(with),
            _ => false,
        };
        assert!(starts(job.commands(true).unwrap().last().unwrap(), b"test -e /proc/breenix/dhcp6 || "));
        assert!(starts(&job.commands(false).unwrap()[0], b"ip -6 addr flush dev e0 dynamic"));
    }

    #[test]
    fn a_kernel_without_netlink_gets_only_what_it_can_do() {
        let address = Native::Address(Ip::new(192, 0, 2, 5), Ip::new(255, 255, 255, 0));
        for (options, native) in [
            (&[][..], &[address][..]),
            (&[("broadcast", "192.0.2.255")], &[address]),
            (&[("broadcast", "192.0.2.7")], &[]),
            (&[("scope", "link")], &[]),
        ] {
            let mut stanza = Stanza {
                family: b"inet".to_vec(),
                method: b"static".to_vec(),
                ..Stanza::default()
            };
            stanza.add(b"address", b"192.0.2.5/24");
            for (name, value) in options {
                stanza.add(name.as_bytes(), value.as_bytes());
            }
            let job = Job {
                dev: b"e0",
                stanza: &complete(&stanza, b"e0", &[]),
                client: Client::Kernel,
                all: false,
                vlan: None,
                repeated: Default::default(),
            };
            let Shell(_, found) = &job.commands(true).unwrap()[0] else {
                panic!()
            };
            assert_eq!(found, native);
        }
    }

    #[test]
    fn vlan_names() {
        let root = std::env::temp_dir().join(format!("ifup-vlan-{}", std::process::id()));
        for (dev, kind) in [("fabric0", "32\n"), ("br", "1\n")] {
            let device = root.join("sys/class/net").join(dev);
            std::fs::create_dir_all(&device).unwrap();
            std::fs::write(device.join("type"), kind).unwrap();
        }
        let vlan = |dev: &'static [u8]| super::vlan(dev, &root);
        assert_eq!(vlan(b"fabric0.8f01"), Some((&b"fabric0"[..], &b"8f01"[..])));
        assert_eq!(vlan(b"fabric1.8f01"), None);
        assert_eq!(vlan(b"e0.5"), Some((&b"e0"[..], &b"5"[..])));
        assert_eq!(vlan(b"e0.5:1"), Some((&b"e0"[..], &b"5"[..])));
        assert_eq!(vlan(b"e0:1.5"), None);
        assert_eq!(vlan(b"e0."), None);
        assert_eq!(vlan(b".5"), None);
        assert_eq!(vlan(b"e0.5.6"), Some((&b"e0"[..], &b"5"[..])));
        assert_eq!(vlan(b"ib0.8f01"), Some((&b"ib0"[..], &b"8f01"[..])));
        for other in ["br.prod", "br.5x", "br.dead", "br.5.prod", "e0..5", "e0.5.", "ib0.x"] {
            assert_eq!(vlan(other.as_bytes()), None, "{other}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_description_is_one_word_for_the_shell() {
        let mut stanza = Stanza::default();
        stanza.add(b"description", b"a\"b $(id) `x`");
        let job = Job { dev: b"e0", stanza: &stanza, client: Client::None, all: false, vlan: None, repeated: Default::default() };
        let Shell(text, _) = &job.first()[0] else { panic!() };
        assert_eq!(text, b"ip link set e0 alias \"a\\\"b \\$(id) \\`x\\`\"");
    }
}
