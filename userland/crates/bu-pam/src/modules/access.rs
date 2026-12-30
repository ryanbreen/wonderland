//! access.conf(5): who comes from where.
use super::*;
use std::net::{IpAddr, Ipv4Addr, ToSocketAddrs};

const FILE: &str = "/etc/security/access.conf";
const FOLDER: &str = "/etc/security/access.d";

struct Who<'a, 'b> {
    call: &'a Call<'b>,
    user: User,
    /// The host, or else the terminal, or else the service.
    from: Vec<u8>,
    remote: bool,
    /// The addresses of the host.
    addresses: Vec<IpAddr>,
    names: bool,
    /// Whether a name without brackets can be that of a group.
    groups: bool,
    separators: Vec<u8>,
}

/// An IPv4 address stays one inside IPv6.
fn plain(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V6(six) => six.to_ipv4_mapped().map_or(address, IpAddr::V4),
        four => four,
    }
}
fn address(text: &str) -> Option<IpAddr> {
    text.split('%').next()?.parse().ok().map(plain)
}
fn resolved(name: &str) -> Vec<IpAddr> {
    let found = (name, 0).to_socket_addrs();
    found.map(|all| all.map(|one| plain(one.ip())).collect()).unwrap_or_default()
}
/// Whether an address is in a network. A mask that is none has nobody.
fn within(address: IpAddr, network: IpAddr, mask: &str) -> bool {
    let bits = |ip: IpAddr| match ip {
        IpAddr::V4(four) => (u128::from(u32::from(four)) << 96, 32),
        IpAddr::V6(six) => (u128::from(six), 128),
    };
    let ((address, long), (network, size)) = (bits(address), bits(network));
    if long != size {
        return false;
    }
    let mask = match mask.parse::<Ipv4Addr>() {
        Ok(mask) if size == 32 => u128::from(u32::from(mask)) << 96,
        _ => match mask.parse::<u32>() {
            Ok(count) if (1..=size).contains(&count) => u128::MAX << (128 - count),
            _ => return false,
        },
    };
    address & mask == network & mask
}

impl Who<'_, '_> {
    /// Whether an item of a list is found, and not one behind the word EXCEPT. An item that
    /// nobody can judge counts for a rule that says no, which is `unsure`.
    fn listed(&self, list: &[u8], one: &dyn Fn(&Self, &[u8]) -> Option<bool>, unsure: bool) -> bool {
        let words: Vec<_> = list.split(|b| self.separators.contains(b)).filter(|word| !word.is_empty()).collect();
        let except = words.iter().position(|word| word.eq_ignore_ascii_case(b"EXCEPT"));
        let (own, rest) = words.split_at(except.unwrap_or(words.len()));
        let found = own.iter().any(|word| one(self, word).unwrap_or(unsure));
        found && !(rest.len() > 1 && self.listed(&rest[1..].join(&self.separators[0]), one, !unsure))
    }
    fn is_user(&self, word: &[u8]) -> Option<bool> {
        if word.starts_with(b"@") {
            self.call.log(ERROR, "netgroups are not known here");
            return None;
        }
        let id = |text: &[u8]| std::str::from_utf8(text).ok()?.parse::<u32>().ok();
        if let Some(group) = word.strip_prefix(b"(").and_then(|word| word.strip_suffix(b")")) {
            return Some(in_named_group(&self.user, group) || id(group).is_some_and(|gid| in_group(&self.user, gid)));
        }
        let own = word.eq_ignore_ascii_case(b"ALL") || word.eq_ignore_ascii_case(&self.user.name);
        // Only a group that names the user counts here.
        let group = || database::group(word).is_some_and(|group| group.members.contains(&self.user.name));
        Some(own || id(word) == Some(self.user.uid) || self.groups && group())
    }
    fn is_origin(&self, word: &[u8]) -> Option<bool> {
        if word.starts_with(b"@") {
            self.call.log(ERROR, "netgroups are not known here");
            return None;
        }
        if word.eq_ignore_ascii_case(b"ALL") {
            return Some(true);
        }
        if word.eq_ignore_ascii_case(b"LOCAL") {
            return Some(!self.remote);
        }
        if word.eq_ignore_ascii_case(&self.from) {
            return Some(true);
        }
        if !self.remote {
            return Some(false);
        }
        if word.starts_with(b".") {
            let start = self.from.len().checked_sub(word.len());
            return Some(start.is_some_and(|start| self.from[start..].eq_ignore_ascii_case(word)));
        }
        let Ok(word) = std::str::from_utf8(word) else {
            return Some(false);
        };
        if word.ends_with('.') {
            return Some(self.addresses.iter().any(|own| own.to_string().starts_with(word)));
        }
        Some(match word.split_once('/') {
            Some((network, mask)) => {
                address(network).is_some_and(|network| self.addresses.iter().any(|own| within(*own, network, mask)))
            }
            None => match address(word) {
                Some(address) => self.addresses.contains(&address),
                None => self.names && resolved(word).iter().any(|own| self.addresses.contains(own)),
            },
        })
    }
}

pub fn check(call: &mut Call) -> Code {
    let user = match user(call) {
        Ok(user) => user,
        Err(code) => return code,
    };
    let own = call.value("accessfile=").map(|file| String::from_utf8_lossy(file).into_owned());
    let mut files = vec![own.clone().unwrap_or(FILE.into())];
    if own.is_none() {
        let more = std::fs::read_dir(FOLDER).into_iter().flatten().flatten();
        let mut more: Vec<_> = more.filter_map(|entry| entry.path().into_os_string().into_string().ok()).collect();
        more.retain(|path| path.ends_with(".conf"));
        more.sort();
        files.extend(more);
    }
    let host = call.item(Item::RemoteHost).filter(|host| !host.is_empty()).map(<[u8]>::to_vec);
    let local = match terminal(call) {
        b"" => call.pam.service().as_bytes().to_vec(),
        terminal => terminal.to_vec(),
    };
    let names = !call.has("nodns");
    let addresses = match host.as_deref().map(String::from_utf8_lossy) {
        Some(host) => address(&host).map_or_else(|| if names { resolved(&host) } else { Vec::new() }, |own| vec![own]),
        None => Vec::new(),
    };
    let separators = call.value("listsep=").filter(|sep| !sep.is_empty()).unwrap_or(b", \t").to_vec();
    let field = call.value("fieldsep=").and_then(<[u8]>::first).copied().unwrap_or(b':');
    let remote = host.is_some();
    let who = Who { call, user, from: host.unwrap_or(local), remote, addresses, names, groups: !call.has("nodefgroup"), separators };
    let mut yes = None;
    for file in files {
        let text = match text(&file) {
            Ok(Some(text)) => text,
            Ok(None) if own.is_none() => continue,
            text => {
                let error = text.err().unwrap_or_else(|| io::ErrorKind::NotFound.into());
                call.log(ERROR, &why(&file, &error));
                return Code::Abort;
            }
        };
        for (at, line) in text.split(|&b| b == b'\n').enumerate() {
            if line.starts_with(b"#") || line.trim_ascii().is_empty() {
                continue;
            }
            let fields: Vec<_> = line.splitn(3, |&b| b == field).collect();
            let sign = fields[0].trim_ascii_end();
            let &[_, users, origins] = &fields[..] else {
                call.log(ERROR, &format!("{file}: line {}: there are not three fields", at + 1));
                continue;
            };
            if !matches!(sign, b"+" | b"-") {
                call.log(ERROR, &format!("{file}: line {}: neither + nor -", at + 1));
                continue;
            }
            let no = sign == b"-";
            if who.listed(users, &Who::is_user, no) && who.listed(origins, &Who::is_origin, no) {
                yes = Some(!no);
                break;
            }
        }
        if yes.is_some() {
            break;
        }
    }
    if yes.unwrap_or(true) {
        return Code::Success;
    }
    if !call.has("quiet_log") {
        let (user, from) = (who.user.name.escape_ascii(), who.from.escape_ascii());
        call.log(ERROR, &format!("access denied for user `{user}' from `{from}'"));
    }
    Code::PermDenied
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn networks() {
        let is = |own: &str, net: &str, mask: &str| within(address(own).unwrap(), address(net).unwrap(), mask);
        assert!(is("192.0.2.9", "192.0.2.0", "24") && is("::ffff:192.0.2.9", "192.0.2.0", "255.255.255.0"));
        assert!(is("2001:db8::1", "2001:db8::", "32"));
        assert!(!is("192.0.3.9", "192.0.2.0", "24") && !is("2001:db9::1", "2001:db8::", "32"));
        // As in Debian's module, a mask without bits has nobody.
        for wrong in ["0", "33", "", "x", "-1", "255.255"] {
            assert!(!is("192.0.2.9", "192.0.2.0", wrong), "{wrong}");
        }
    }
}
