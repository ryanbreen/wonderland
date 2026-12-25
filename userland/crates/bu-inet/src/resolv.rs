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
                    let server = words.next().and_then(|a| crate::numeric(a, port));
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
                Some(("ndots", n)) => self.ndots = n.parse().ok(),
                Some(("timeout", n)) => self.timeout = n.parse().ok(),
                Some(("attempts", n)) => self.attempts = n.parse().ok(),
                _ => self.switches.push(word.to_vec()),
            }
        }
    }
    pub fn has(&self, switch: &str) -> bool {
        self.switches.iter().any(|own| own == switch.as_bytes())
    }
}
