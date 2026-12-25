//! Messages as `+yaml` shows them, for a program to read.
use crate::{
    options::{Lookup, Session},
    show::{self, Transfer},
    way::Way,
};
use bu_dns::{
    talk,
    text::{self, duration, question, record, Layout, Style},
    wire::{Message, Record},
};
use std::{fmt::Write, net::SocketAddr, time::Duration};

/// How a message came or went. The times are those since 1970.
pub struct Trip {
    pub way: Way,
    pub server: SocketAddr,
    pub asked: Duration,
    /// None for a query.
    pub answered: Option<Duration>,
    pub size: usize,
}
fn time(at: Duration) -> String {
    let second = bu_time::Timestamp::new(at.as_secs() as i64, 0);
    let second = second.and_then(|t| bu_time::Zone::utc().format(t, "%Y-%m-%dT%H:%M:%S"));
    let second = second.unwrap_or_default();
    format!("!!timestamp {second}.{:03}Z", at.subsec_millis())
}
/// Text between single quotation marks, where one inside stands twice.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}
/// Text between double quotation marks.
fn visible(data: &[u8]) -> String {
    show::visible(data)
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}
fn dump(data: &[u8]) -> String {
    if data.is_empty() {
        return String::new();
    }
    let hex: String = data.iter().map(|b| format!(" {b:02x}")).collect();
    format!("{hex} (\"{}\")", visible(data))
}
/// Seconds with what they come to.
fn seconds(data: &[u8]) -> Option<String> {
    let n = u32::from_be_bytes(data.try_into().ok()?);
    Some(format!("{n} # {}", duration(n, false)))
}
/// One option of the EDNS record, from its name on.
fn option(code: u16, data: &[u8], sent: Option<&[u8]>) -> String {
    let parts = |name: &str, parts: Vec<(&str, String)>| {
        let line = |(name, value)| format!("\n            {name}: {value}");
        let parts: String = parts.into_iter().map(line).collect();
        format!("{name}:{parts}")
    };
    if let Some([version, opcode, error, lease]) = show::long_lived(code, data) {
        let id = data[6..14].iter().fold(0, |n, b| n << 8 | u64::from(*b));
        let all = vec![
            ("LLQ-VERSION", version.to_string()),
            ("LLQ-OPCODE", opcode.to_string()),
            ("LLQ-ERROR", error.to_string()),
            ("LLQ-ID", id.to_string()),
            ("LLQ-LEASE", lease.to_string()),
        ];
        return parts("LLQ", all);
    }
    match (code, data.len()) {
        (2, 4 | 8) => {
            let names = ["LEASE", "KEY-LEASE"].into_iter();
            let all = names.zip(data.chunks(4).filter_map(seconds));
            parts("UPDATE-LEASE", all.collect())
        }
        (9, 4) => format!("EXPIRE: {}", seconds(data).unwrap_or_default()),
        (10, 8..) => {
            let (client, server) = data.split_at(8);
            let mut all = vec![("CLIENT", text::hex(client).to_lowercase())];
            if !server.is_empty() {
                all.push(("SERVER", text::hex(server).to_lowercase()));
            }
            if let Some(sent) = sent {
                let state = match server {
                    _ if data == sent => "echoed",
                    [_, _, _, _, _, _, _, _, ..] if sent.get(..8) == Some(client) => "good",
                    _ => "bad",
                };
                all.push(("STATUS", state.into()));
            }
            parts("COOKIE", all)
        }
        (12, _) => format!("PADDING:{}", dump(data)),
        (15, 2..) => {
            let n = u16::from_be_bytes([data[0], data[1]]);
            let known = show::ERRORS.get(usize::from(n));
            let mut code = n.to_string();
            if let Some(what) = known {
                let _ = write!(code, " ({what})");
            }
            let mut all = vec![("INFO-CODE", code)];
            if data.len() == 2 {
                // An empty line stands in for the text.
                return parts("EDE", all) + "\n";
            }
            all.push(("EXTRA-TEXT", format!("\"{}\"", visible(&data[2..]))));
            parts("EDE", all)
        }
        _ => match show::option(code, data, sent) {
            Some((name, value)) if code == 14 => format!("{name}: [ {value} ]"),
            // These are bytes that nothing here takes apart.
            Some((name @ ("LLQ" | "NSID" | "DAU" | "DHU" | "N3U"), _)) => {
                format!("{name}:{}", dump(data))
            }
            Some((name, value)) if value.is_empty() => format!("{name}:"),
            Some((name, value)) => format!("{name}: {value}"),
            None => format!("OPT={code}:{}", dump(data)),
        },
    }
}
fn edns(opt: &Record, sent: Option<&[u8]>) -> String {
    let flags = opt.ttl as u16;
    let mut out = format!(
        "      OPT_PSEUDOSECTION:\n        EDNS:\n          version: {}\n          flags:",
        opt.ttl >> 16 & 255
    );
    for (bit, name) in [(0x8000, " do"), (0x4000, " co")] {
        if flags & bit != 0 {
            out += name;
        }
    }
    if flags & 0x3fff != 0 {
        let _ = write!(out, "\n          MBZ: {:#06x}", flags & 0x3fff);
    }
    let _ = writeln!(out, "\n          udp: {}", opt.class);
    for (code, data) in show::options(opt) {
        let _ = writeln!(out, "          {}", option(code, data, sent));
    }
    out
}
/// One message, and how it came. `brief` leaves out its sections.
pub fn message(
    m: &Message,
    l: &Lookup,
    s: &Session,
    trip: &Trip,
    sent: Option<&[u8]>,
    transfer: Option<&mut Transfer>,
    brief: bool,
) -> String {
    let query = trip.answered.is_none();
    let kind = match (query, m.flags & 0x100 != 0, m.flags & 0x80 != 0) {
        (true, true, _) => "RECURSIVE_QUERY",
        (true, false, _) => "AUTH_QUERY",
        (false, _, true) => "RECURSIVE_RESPONSE",
        (false, _, false) => "AUTH_RESPONSE",
    };
    let mut out = format!(
        "- type: MESSAGE\n  message:\n    type: {kind}\n    query_time: {}\n",
        time(trip.asked)
    );
    if let Some(at) = trip.answered {
        let _ = writeln!(out, "    response_time: {}", time(at));
    }
    let four = trip.server.is_ipv4();
    let protocol = if trip.way == Way::Udp { "UDP" } else { "TCP" };
    let (from, port) = match s.source {
        Some(own) => (talk::address(own), own.port()),
        None if four => ("0.0.0.0".into(), 0),
        None => ("::0".into(), 0),
    };
    let _ = write!(
        out,
        "    message_size: {}b\n    socket_family: {}\n    socket_protocol: {protocol}\n    \
         response_address: \"{}\"\n    response_port: {}\n    query_address: \"{from}\"\n    \
         query_port: {port}\n    {}_message_data:\n      opcode: {}\n      status: {}\n      \
         id: {}\n      flags:",
        trip.size,
        if four { "INET" } else { "INET6" },
        talk::address(trip.server),
        trip.server.port(),
        if query { "query" } else { "response" },
        text::opcode_name(m.opcode()),
        text::rcode(m.rcode()),
        m.id
    );
    out += &text::flags(m);
    if m.flags & 0x40 != 0 {
        out += "\n      MBZ: 0x4";
    }
    let titles = match m.opcode() {
        5 => ["ZONE", "PREREQ", "UPDATE", "ADDITIONAL"],
        _ => ["QUESTION", "ANSWER", "AUTHORITY", "ADDITIONAL"],
    };
    for (title, count) in titles.iter().zip(m.counts) {
        let _ = write!(out, "\n      {title}: {count}");
    }
    out.push('\n');
    if brief {
        return out;
    }
    if let Some(opt) = m.opt.as_ref().filter(|_| l.comments) {
        out += &edns(opt, sent);
    }
    // The options for a person's eyes change nothing here.
    let style = Style {
        letters: l.style.letters,
        ..Style::default()
    };
    let layout = Layout {
        style: &style,
        split: s.split,
        short: false,
    };
    let columns = |line: String| {
        let columns: Vec<_> = line.split('\t').filter(|c| !c.is_empty()).collect();
        quoted(&columns.join(" "))
    };
    if l.question && !m.questions.is_empty() {
        let _ = writeln!(out, "      {}_SECTION:", titles[0]);
        for q in &m.questions {
            let line = columns(question(&q.name, q.ty, q.class, &style));
            let _ = writeln!(out, "        - {line}");
        }
    }
    for (i, records) in show::sections(m, l, transfer) {
        let _ = writeln!(out, "      {}_SECTION:", titles[i + 1]);
        for r in records {
            let _ = writeln!(out, "        - {}", columns(record(r, &layout)));
        }
    }
    if let Some((tsig, _)) = m.tsig.as_ref().filter(|_| l.additional && l.comments) {
        let line = columns(record(tsig, &layout));
        let _ = writeln!(out, "      TSIG_PSEUDOSECTION:\n      - {line}\n");
    }
    out
}
/// Why there is no message.
pub fn error(why: &str) -> String {
    format!("- type: DIG_ERROR\n  message: |\n    {why}\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The text is what the original prints for these bytes.
    #[test]
    fn a_reply_is_a_document() {
        let name = |name: &str| -> Vec<u8> {
            let labels = name.split('.').chain([""]);
            labels
                .flat_map(|label| [&[label.len() as u8], label.as_bytes()].concat())
                .collect()
        };
        let mut bytes = b"\0\x07\x85\x80\0\x01\0\x02\0\x01\0\x01".to_vec();
        bytes.extend([name("www.test"), b"\0\x01\0\x01".to_vec()].concat());
        for (owner, ty, ttl, data) in [
            ("www.test", 1, 3600u32, vec![192, 0, 2, 1]),
            ("www.test", 16, 60, b"\x06it's \"".to_vec()),
            ("test", 2, 86400, name("ns1.test")),
        ] {
            bytes.extend(name(owner));
            bytes.extend([0, ty, 0, 1]);
            bytes.extend(ttl.to_be_bytes());
            bytes.extend([0, data.len() as u8]);
            bytes.extend(data);
        }
        let options = b"\0\x03\0\x03one\0\x08\0\x07\0\x01\x18\x18\xc0\0\x02";
        bytes.extend(b"\0\0\x29\x04\xd0\0\0\x80\0\0");
        bytes.push(options.len() as u8);
        bytes.extend(options);
        let trip = Trip {
            way: Way::Udp,
            server: "127.0.0.1:853".parse().unwrap(),
            asked: Duration::from_millis(1766674634007),
            answered: Some(Duration::from_millis(1766674634770)),
            size: bytes.len(),
        };
        let m = Message::read(&bytes);
        let text = message(
            &m,
            &Lookup::default(),
            &Session::default(),
            &trip,
            None,
            None,
            false,
        );
        assert_eq!(text, EXPECTED);
    }
    const EXPECTED: &str = r#"- type: MESSAGE
  message:
    type: RECURSIVE_RESPONSE
    query_time: !!timestamp 2025-12-25T14:57:14.007Z
    response_time: !!timestamp 2025-12-25T14:57:14.770Z
    message_size: 132b
    socket_family: INET
    socket_protocol: UDP
    response_address: "127.0.0.1"
    response_port: 853
    query_address: "0.0.0.0"
    query_port: 0
    response_message_data:
      opcode: QUERY
      status: NOERROR
      id: 7
      flags: qr aa rd ra
      QUESTION: 1
      ANSWER: 2
      AUTHORITY: 1
      ADDITIONAL: 1
      OPT_PSEUDOSECTION:
        EDNS:
          version: 0
          flags: do
          udp: 1232
          NSID: 6f 6e 65 ("one")
          CLIENT-SUBNET: 192.0.2.0/24/24
      QUESTION_SECTION:
        - 'www.test. IN A'
      ANSWER_SECTION:
        - 'www.test. 3600 IN A 192.0.2.1'
        - 'www.test. 60 IN TXT "it''s \""'
      AUTHORITY_SECTION:
        - 'test. 86400 IN NS ns1.test.'
"#;
}
