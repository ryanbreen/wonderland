//! access.conf(5): who comes from where.
use super::*;
use std::{
    ffi::OsStr,
    net::{IpAddr, Ipv4Addr, ToSocketAddrs},
};

/// What is different in the two systems that have such rules.
pub(super) struct Way {
    file: &'static str,
    /// The folder with more files.
    folder: Option<&'static str>,
    /// Whether the own group of a user counts like the others.
    own_group: bool,
}
const LINUX: Way = Way { file: "/etc/security/access.conf", folder: Some("/etc/security/access.d"), own_group: true };
/// login.access(5).
pub(super) const FREEBSD: Way = Way { file: "/etc/login.access", folder: None, own_group: false };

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
    own_group: bool,
    separators: Vec<u8>,
    /// The file and the line of the rule.
    rule: String,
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
    fn is_in(&self, group: Wanted) -> Option<bool> {
        if self.own_group {
            return member(self.call, &self.user, &group);
        }
        let Wanted::Name(name) = group else { return Some(false) };
        let has = |group: Group| group.members.contains(&self.user.name);
        known(self.call, database::find_group(&name).map(|group| group.is_some_and(has)))
    }
    fn is_user(&self, word: &[u8]) -> Option<bool> {
        if let Some(group) = word.strip_prefix(b"@") {
            // With two signs, the triple has to be for this host too.
            let (group, host) = match group.strip_prefix(b"@") {
                Some(group) => (group, Some(host_name())),
                None => (group, None),
            };
            return in_netgroup(self.call, &self.rule, group, host.as_deref(), Some(&self.user.name));
        }
        let id = |text: &[u8]| std::str::from_utf8(text).ok()?.parse::<u32>().ok();
        if let Some(group) = word.strip_prefix(b"(").and_then(|word| word.strip_suffix(b")")) {
            let number = id(group).map(|gid| self.is_in(Wanted::Number(gid)));
            return any(number.into_iter().chain([self.is_in(Wanted::Name(group.to_vec()))]));
        }
        // Ann is not ann: only the names of hosts have no case.
        if word.eq_ignore_ascii_case(b"ALL") || word == self.user.name || id(word) == Some(self.user.uid) {
            return Some(true);
        }
        if self.groups { self.is_in(Wanted::Name(word.to_vec())) } else { Some(false) }
    }
    fn is_origin(&self, word: &[u8]) -> Option<bool> {
        if let Some(group) = word.strip_prefix(b"@") {
            return in_netgroup(self.call, &self.rule, group, Some(&self.from), None);
        }
        if word.eq_ignore_ascii_case(b"ALL") {
            return Some(true);
        }
        if word.eq_ignore_ascii_case(b"LOCAL") {
            return Some(!self.remote);
        }
        if !self.remote {
            return Some(word == self.from);
        }
        if word.eq_ignore_ascii_case(&self.from) {
            return Some(true);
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
    check_in(call, &LINUX)
}
pub(super) fn check_in(call: &mut Call, way: &Way) -> Code {
    let user = match user(call) {
        Ok(user) => user,
        Err(code) => return code,
    };
    let own = call.value("accessfile=").map(|file| PathBuf::from(OsStr::from_bytes(file)));
    let mut files = vec![own.clone().unwrap_or(way.file.into())];
    if let Some(folder) = way.folder.filter(|_| own.is_none()) {
        match drop_ins(folder) {
            Ok(more) => files.extend(more),
            Err(error) => {
                call.log(ERROR, &why(folder, &error));
                return Code::Abort;
            }
        }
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
    let mut who = Who { call, user, from: host.unwrap_or(local), remote, addresses, names, groups: !call.has("nodefgroup"), own_group: way.own_group, separators, rule: String::new() };
    let mut yes = None;
    for file in files {
        let text = rules::bytes(&file);
        let file = file.display().to_string();
        let text = match text {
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
            who.rule = format!("{file}: line {}", at + 1);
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
