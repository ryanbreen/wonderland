//! ip tcp_metrics: ip-tcp_metrics(8), what the kernel remembers of the hosts
//! that it had TCP connections to. Attribute numbers are those of messages that
//! the reference sent and read.
use crate::args::*;
use crate::{Ip, Json};
use bu_netcfg::kernel::{Attrs, Message, Netlink, Request, DUMP};
use bu_netcfg::{invalid, refuse, Result};

const HELP: &str = "Usage: ip tcp_metrics [show [SELECTOR]...]
       ip tcp_metrics flush [SELECTOR]...
       ip tcp_metrics delete [address] ADDRESS [source ADDRESS]

  SELECTOR  [address] PREFIX | source ADDRESS
";
const FAMILY: &[u8] = b"tcp_metrics";
const GET: u8 = 1;
const DELETE: u8 = 2;
/// struct genlmsghdr.
const HEADER: usize = 4;
/// The address, and the one of this host, over IPv4. IPv6 has the next number.
const TO: u16 = 1;
const FROM: u16 = 11;
const AGE: u16 = 3;
const METRICS: u16 = 6;
const FAST_SIZE: u16 = 7;
const FAST_DROPS: u16 = 8;
const FAST_DROP_AGE: u16 = 9;
const FAST_COOKIE: u16 = 10;

#[derive(Default)]
struct Wanted {
    to: Option<Prefix>,
    from: Option<Prefix>,
}
/// Which address an attribute holds, by the first of its two numbers.
fn end<'a>(attrs: &Attrs<'a>, first: u16) -> Option<&'a [u8]> {
    attrs.get(first).or_else(|| attrs.get(first + 1))
}
fn put(r: &mut Request, first: u16, address: &[u8]) {
    r.attr(first + u16::from(address.len() == 16), address);
}
/// A number with six digits, as "%g" of printf(3) has it.
fn general(n: f64) -> String {
    let text = format!("{n:.5e}");
    let (digits, power) = text.split_once('e').unwrap_or((&text, "0"));
    let power: i32 = power.parse().unwrap_or(0);
    let trim = |s: &str| match s.contains('.') {
        true => s.trim_end_matches('0').trim_end_matches('.').to_owned(),
        false => s.to_owned(),
    };
    if (-4..6).contains(&power) {
        return trim(&format!("{n:.*}", (5 - power) as usize));
    }
    let sign = if power < 0 { '-' } else { '+' };
    format!("{}e{sign}{:02}", trim(digits), power.abs())
}

impl Ip<'_> {
    pub fn tcp_metrics(&mut self, mut words: Words) -> Result<()> {
        let command = words.next().unwrap_or(b"show");
        let is = |full: &str| !command.is_empty() && full.as_bytes().starts_with(command);
        let (delete, flush) = (is("delete"), is("flush"));
        if is("help") {
            return Err(refuse(HELP, 255));
        }
        let show = is("show") || is("list") || matches!(command, b"lst" | b"ls");
        if !(show || delete || flush) {
            return Err(unknown(command, "tcp_metrics"));
        }
        let mut wanted = Wanted::default();
        let whole = |word, p: Prefix| {
            let text: &[u8] = b"Error: a specific IP address is expected rather than \"";
            let whole = p.whole || usize::from(p.len) == 8 * p.bytes.len();
            whole
                .then_some(p)
                .ok_or_else(|| say(&[text, word, b"\""], 1))
        };
        while let Some(key) = words.next() {
            if key.len() > 1 && b"source".starts_with(key) || key == b"src" {
                let word = words.value()?;
                let p = whole(word, Prefix::parse(word, self.opt.family)?)?;
                once(&mut wanted.from, "source", word, p)?;
                continue;
            }
            let word = if key.len() > 1 && b"address".starts_with(key) {
                words.value()?
            } else {
                key
            };
            let mut p = Prefix::parse(word, self.opt.family)?;
            if delete {
                p = whole(word, p)?
            }
            if wanted.to.is_some() {
                return Err(garbage("address", word));
            }
            wanted.to = Some(p)
        }
        if delete && wanted.to.is_none() {
            let text = "Error: argument \"address\" is required\n";
            return Err(refuse(text, 255));
        }
        if !self.net.netlink() {
            return Err(unsupported());
        }
        let family = self.net.family(FAMILY)?;
        let family = family.ok_or_else(|| say(&[b"This kernel keeps no TCP metrics."], 1))?;
        let request = |command, flags| Request::new(family, flags, &[command, 1, 0, 0]);
        // The kernel finds one address by itself.
        let one = wanted
            .to
            .as_ref()
            .filter(|p| usize::from(p.len) == 8 * p.bytes.len());
        if let Some(to) = one.filter(|_| wanted.from.is_none() || delete || flush) {
            let mut r = request(if show { GET } else { DELETE }, 0);
            put(&mut r, TO, &to.bytes);
            if let Some(from) = &wanted.from {
                put(&mut r, FROM, &from.bytes);
            }
            for m in self.net.ask(Netlink::Generic, r)?.check()? {
                self.metrics_row(&m, "")?
            }
        } else if show {
            for m in self.metrics(request(GET, DUMP), &wanted)? {
                self.metrics_row(&m, "")?
            }
        } else if self.opt.family == 0
            && wanted.from.is_none()
            && wanted.to.as_ref().is_none_or(|p| p.family == 0)
        {
            // Without an address, the kernel forgets them all.
            let answer = self.net.ask(Netlink::Generic, request(DELETE, 0))?;
            return answer.check().map(|_| ());
        } else {
            return self.flush_over(Netlink::Generic, "entries", |ip, first| {
                let mut list = vec![];
                for m in ip.metrics(request(GET, DUMP), &wanted)? {
                    if first && ip.opt.stats > 1 {
                        ip.metrics_row(&m, "Deleted ")?
                    }
                    let attrs = Attrs::parse(&m.body[HEADER..])?;
                    let mut r = request(DELETE, 0);
                    for first in [TO, FROM] {
                        if let Some(address) = end(&attrs, first) {
                            put(&mut r, first, address)
                        }
                    }
                    list.push(r)
                }
                Ok(list)
            });
        }
        if show {
            self.out.close(self.w)?
        }
        Ok(())
    }
    /// The entries that a selector takes.
    fn metrics(&mut self, all: Request, wanted: &Wanted) -> Result<Vec<Message>> {
        let family = self.opt.family;
        let mut list = self.net.ask(Netlink::Generic, all)?.check()?;
        let fits = |wanted: &Option<Prefix>, address: Option<&[u8]>| {
            let kind = match address.map(<[u8]>::len) {
                Some(4) => INET,
                Some(16) => INET6,
                _ => return wanted.is_none(),
            };
            let named = family == 0 || family == kind;
            let within = |p: &Prefix| p.suits(kind) && p.contains(address.unwrap_or_default());
            named && wanted.as_ref().is_none_or(within)
        };
        list.retain(|m| {
            let attrs = Attrs::parse(m.body.get(HEADER..).unwrap_or_default());
            attrs.is_ok_and(|a| fits(&wanted.to, end(&a, TO)) && fits(&wanted.from, end(&a, FROM)))
        });
        Ok(list)
    }
    fn metrics_row(&mut self, m: &Message, lead: &str) -> Result<()> {
        let attrs = Attrs::parse(m.body.get(HEADER..).ok_or_else(invalid)?)?;
        let to = end(&attrs, TO).ok_or_else(invalid)?;
        let mut row = self.out.row();
        row.text(lead);
        let text = self.address_text(to);
        row.paint(Self::paint(to), &text);
        row.put("dst", text);
        // Milliseconds, in seconds.
        let age = |attr| Some(u64::from_ne_bytes(attrs.get(attr)?.try_into().ok()?));
        let seconds = |ms: u64| format!("{}.{:03}sec", ms / 1000, ms % 1000);
        let decimal = |n: f64| Json::Raw(general(n));
        if let Some(ms) = age(AGE) {
            row.text(format!(" age {}", seconds(ms)));
            row.put("age", decimal(ms as f64 / 1000.0))
        }
        let metrics = attrs.nest(METRICS)?;
        for (attr, name) in [(3, "ssthresh"), (4, "cwnd"), (5, "reordering")] {
            if let Some(n) = metrics.u32(attr) {
                row.text(format!(" {name} {n}"));
                row.put(name, n)
            }
        }
        // Microseconds, or an older kernel's milliseconds: eighths of the one,
        // and quarters of the other.
        for (micro, milli, name, part) in [(6, 1, "rtt", 8), (7, 2, "rttvar", 4)] {
            let old = || metrics.u32(milli).map(|n| u64::from(n) * 1000);
            if let Some(n) = metrics.u32(micro).map(u64::from).or_else(old) {
                let n = n / part;
                row.text(format!(" {name} {n}us"));
                row.put(name, decimal(n as f64 / 1e6))
            }
        }
        if let Some(n) = attrs.u16(FAST_SIZE) {
            row.text(format!(" fo_mss {n}"));
            row.put("fopen_miss", u32::from(n))
        }
        if let Some(n) = attrs.u16(FAST_DROPS) {
            row.text(format!(" fo_syn_drops {n}"));
            row.put("fopen_syn_drops", u32::from(n));
            if let Some(ms) = age(FAST_DROP_AGE) {
                row.text(format!("/{} ago", seconds(ms)));
                row.put("fopen_syn_drop_ts", decimal(ms as f64 / 1000.0))
            }
        }
        if let Some(cookie) = attrs.get(FAST_COOKIE) {
            let hex: String = cookie.iter().map(|b| format!("{b:02x}")).collect();
            row.text(format!(" fo_cookie {hex}"));
            row.put("fo_cookie", hex)
        }
        if let Some(from) = end(&attrs, FROM) {
            let text = self.address_text(from);
            row.text(" source ");
            row.paint(Self::paint(from), &text);
            row.put("source", text)
        }
        self.out.emit(self.w, row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn six_digits() {
        for (n, text) in [
            (0.0, "0"),
            (0.58, "0.58"),
            (2.5e-5, "2.5e-05"),
            (0.000877, "0.000877"),
            (0.035001, "0.035001"),
            (123456.789, "123457"),
            (1234567.0, "1.23457e+06"),
            (100.0, "100"),
        ] {
            assert_eq!(general(n), text)
        }
    }
}
