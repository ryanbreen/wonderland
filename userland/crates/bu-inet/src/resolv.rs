//! What resolv.conf(5) says.
use std::net::SocketAddr;

#[derive(Default)]
pub struct Resolver {
    pub servers: Vec<SocketAddr>,
    pub search: Vec<Vec<u8>>,
    /// How many dots let a name do without the search list.
    pub ndots: Option<usize>,
    /// How many seconds to wait for a reply.
    pub timeout: Option<u64>,
    /// How often to ask all the servers.
    pub attempts: Option<u32>,
    /// The other options, each as its word.
    pub switches: Vec<Vec<u8>>,
    /// Whether a server or a number is not one. The C library passes over
    /// such a word, and some programs refuse the file for it.
    pub broken: bool,
}
impl Resolver {
    pub fn load(port: u16) -> Self {
        let mut r = Self::default();
        for path in ["/etc/resolv.conf", "/proc/net/pnp"] {
            r.read(&crate::config(path).unwrap_or_default(), port);
            if !r.servers.is_empty() {
                break;
            }
        }
        r
    }
    pub fn read(&mut self, text: &[u8], port: u16) {
        for line in text.split(|b| *b == b'\n') {
            let mut words = crate::fields(line);
            match words.next() {
                Some(b"nameserver") if self.servers.len() < 3 => {
                    let short = |a| crate::inet_aton(a).map(|ip| (ip, port).into());
                    let server = words
                        .next()
                        .and_then(|a| crate::numeric(a, port).or_else(|| short(a)));
                    self.broken |= server.is_none();
                    self.servers.extend(server);
                }
                Some(b"search") => self.search = words.map(Vec::from).collect(),
                Some(b"domain") => self.search = words.take(1).map(Vec::from).collect(),
                Some(b"options") => self.options(words),
                _ => {}
            }
        }
    }
    pub fn options<'a>(&mut self, words: impl Iterator<Item = &'a [u8]>) {
        for word in words {
            let text = String::from_utf8_lossy(word);
            match text.split_once(':') {
                Some((what @ ("ndots" | "timeout" | "attempts"), n)) => {
                    self.broken |= !n.bytes().all(|b| b.is_ascii_digit());
                    match what {
                        "ndots" => self.ndots = n.parse().ok(),
                        "timeout" => self.timeout = n.parse().ok(),
                        _ => self.attempts = n.parse().ok(),
                    }
                }
                _ => self.switches.push(word.to_vec()),
            }
        }
    }
    pub fn has(&self, switch: &str) -> bool {
        self.switches.iter().any(|own| own == switch.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Resolver {
        let mut r = Resolver::default();
        r.read(text.as_bytes(), 53);
        r
    }
    #[test]
    fn a_file_is_broken_by_a_server_or_a_number_that_is_none() {
        let r = read("nameserver 192.0.2.1\noptions timeout:2 attempts:1 rotate\nname x\n");
        assert_eq!((r.timeout, r.attempts, r.broken), (Some(2), Some(1), false));
        for text in [
            "nameserver\n",
            "nameserver 192.0.2.300\n",
            "options attempts:two\n",
            "options ndots:-1\n",
        ] {
            let r = read(&format!("{text}nameserver 192.0.2.1\n"));
            assert!(r.broken && r.servers.len() == 1, "{text}");
        }
        // An address in its short form is one.
        let r = read("nameserver 127.1\n");
        assert_eq!(r.servers, [([127, 0, 0, 1], 53).into()]);
        // A fourth server is never asked.
        assert!(
            !read(&format!(
                "{}nameserver x\n",
                "nameserver 192.0.2.1\n".repeat(3)
            ))
            .broken
        );
    }
}
