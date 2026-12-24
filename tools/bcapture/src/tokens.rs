//! Tokens for the fields of a capture that change from run to run, or from
//! file system to file system. compare.rs in bu-harness expands them at replay.

type Fields = &'static [(usize, &'static [usize])];

/// The numbers a case replaces with `{time}`: each line, counted from 0, with
/// the runs of digits on it, also counted from 0.
fn numbers(program: &str, id: &str) -> Fields {
    match (program, id) {
        // The inode number, the owner, and the author.
        ("ls", "numeric") => &[(0, &[0, 2, 3])],
        // The blocks allocated. userland/ls/tests/block_unit.rs checks their unit.
        ("ls", "kibibytes") => &[(0, &[0])],
        // The inode numbers of the two output pipes, and the process ID.
        ("ls", "proc-self-fd") => &[(2, &[3]), (3, &[3]), (4, &[3])],
        // The date and the time in the page header.
        ("diff", "paginate") => &[(2, &[0, 1, 2, 3, 4])],
        // Every socket open in the network, the command's own too.
        ("ss", "summary") => &[(0, &[0])],
        // The seconds left to a route.
        ("ip", "route6-change") => &[(0, &[2])],
        _ => &[],
    }
}

/// Replace the changing fields of one case's standard output. A capture
/// without a field that its case names is an error.
pub fn replace(program: &str, id: &str, out: Vec<u8>) -> Result<Vec<u8>, String> {
    let mut lines: Vec<Vec<u8>> = out
        .split_inclusive(|&b| b == b'\n')
        .map(Into::into)
        .collect();
    for &(line, fields) in numbers(program, id) {
        let text = lines.get_mut(line).ok_or(format!("{id}: no line {line}"))?;
        let runs = digits(text);
        // Work from the end, so that the earlier ranges stay valid.
        for &field in fields.iter().rev() {
            let run = runs
                .get(field)
                .ok_or(format!("{id}: no number {field} on line {line}"))?;
            text.splice(run.clone(), *b"{time}");
        }
    }
    if program == "ss" {
        // The milliseconds since a connection last sent or received.
        for text in &mut lines {
            for name in [&b" lastsnd:"[..], b" lastrcv:", b" lastack:"] {
                if let Some(at) = text.windows(name.len()).position(|w| w == name) {
                    let start = at + name.len();
                    let count = text[start..]
                        .iter()
                        .take_while(|b| b.is_ascii_digit())
                        .count();
                    text.splice(start..start + count, *b"{time}");
                }
            }
        }
    }
    if program == "dig" {
        // How long a reply took, where a line ends with it.
        for text in &mut lines {
            let ends: [&[u8]; 2] = [b" ms\n", b" ms.\n"];
            let ends = ends.iter().find(|e| text.ends_with(e));
            if let Some(end) = ends {
                let end = text.len() - end.len();
                let count = text[..end]
                    .iter()
                    .rev()
                    .take_while(|b| b.is_ascii_digit())
                    .count();
                if count > 0 && text[..end - count].ends_with(b" in ") {
                    text.splice(end - count..end, *b"{time}");
                }
            }
        }
    }
    let mut out = lines.concat();
    if (program, id) == ("ls", "hyperlink") {
        let scheme = b"file://";
        let host = out
            .windows(scheme.len())
            .position(|w| w == scheme)
            .map(|at| at + scheme.len())
            .ok_or(format!("{id}: no file URI"))?;
        let len = out[host..].iter().position(|&b| b == b'/').unwrap_or(0);
        if len == 0 {
            return Err(format!("{id}: no host name"));
        }
        out.splice(host..host + len, *b"{uname:n}");
    }
    Ok(out)
}

/// Replace what changes in the output and the messages of a timed curl or wget
/// case: times, speeds, the port of this side, and the random boundary of a
/// form inside a form.
pub fn transfer(text: &[u8]) -> Vec<u8> {
    // What stands before such a number, and after it.
    const FIELDS: [(&[u8], &[u8]); 7] = [
        (b" after ", b" ms"),
        (b" after ", b" milliseconds"),
        (b"\"local_port\":", b","),
        (b"\"speed_download\":", b","),
        (b"\"speed_upload\":", b","),
        (b" from 127.0.0.1 port ", b" "),
        (b" (127.0.0.1) from 127.0.0.1 port ", b" "),
    ];
    const DASHES: &[u8] = &[b'-'; 24];
    let number = |c: &u8| c.is_ascii_digit() || *c == b'.';
    let mut out = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let (before, rest) = (&text[..at], &text[at..]);
        let count = rest.iter().take_while(|c| number(c)).count();
        let starts = count > 0 && !before.last().is_some_and(number);
        let field = FIELDS
            .iter()
            .any(|(lead, tail)| before.ends_with(lead) && rest[count..].starts_with(tail));
        let line = before.rsplit(|b| *b == b'\n').next().unwrap_or_default();
        // "time_total":0.001 and the like.
        let key = line.rsplit(|b| matches!(b, b',' | b'{')).next();
        let time = key.is_some_and(|key| key.starts_with(b"\"time_") && key.ends_with(b"\":"));
        // The clock of --trace-time, as in 01:02:03.456789.
        let clock = rest.get(..15).filter(|_| line.is_empty());
        let clock = clock.is_some_and(|clock| {
            let mut parts = clock.iter().zip(b"00:00:00.000000");
            parts.all(|(c, form)| {
                if *form == b'0' {
                    c.is_ascii_digit()
                } else {
                    c == form
                }
            })
        });
        let word = rest
            .iter()
            .take_while(|c| c.is_ascii_alphanumeric())
            .count();
        if clock {
            out.extend(b"{time}:{time}:{time}");
            at += 15;
        } else if starts && (field || time) {
            out.extend(b"{time}");
            at += count;
        } else if word == 22 && before.ends_with(DASHES) {
            out.extend(b"{random:22}");
            at += word;
        } else {
            out.push(text[at]);
            at += 1;
        }
    }
    out
}

fn digits(text: &[u8]) -> Vec<std::ops::Range<usize>> {
    let mut runs: Vec<std::ops::Range<usize>> = Vec::new();
    for (at, _) in text.iter().enumerate().filter(|(_, b)| b.is_ascii_digit()) {
        match runs.last_mut() {
            Some(run) if run.end == at => run.end += 1,
            _ => runs.push(at..at + 1),
        }
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::{replace, transfer};

    #[test]
    fn transfers_lose_only_what_changes() {
        for (raw, golden) in [
            (
                "curl: (7) Failed to connect to 127.0.0.1 port 80 after 12 ms: x\n",
                "curl: (7) Failed to connect to 127.0.0.1 port 80 after {time} ms: x\n",
            ),
            (
                "{\"a\":1,\"time_total\":0.0012,\"local_port\":51234,\"size\":3}",
                "{\"a\":1,\"time_total\":{time},\"local_port\":{time},\"size\":3}",
            ),
            (
                "01:02:03.456789 * Trying 127.0.0.1:80...\n10: ab\n",
                "{time}:{time}:{time} * Trying 127.0.0.1:80...\n10: ab\n",
            ),
            (
                "------------------------abcdefghijklmnopqrst12\n",
                "------------------------{random:22}\n",
            ),
        ] {
            let out = String::from_utf8(transfer(raw.as_bytes())).unwrap();
            assert_eq!(out, golden);
        }
    }

    #[test]
    fn raw_captures_become_the_committed_goldens() {
        let header = " ".repeat(17) + "diff -l old new" + &" ".repeat(18) + "Page 1\n";
        for (program, id, raw, golden) in [
            (
                "ls",
                "numeric",
                "3 -rw-r--r-- 1 0 0 3 2001 a.txt\n".to_owned(),
                "{time} -rw-r--r-- 1 {time} {time} 3 2001 a.txt\n".to_owned(),
            ),
            ("ls", "kibibytes", "4 big\n".into(), "{time} big\n".into()),
            (
                "ls",
                "hyperlink",
                "\x1b]8;;file://1d280384bb33/\x07/\x1b]8;;\x07\n".into(),
                "\x1b]8;;file://{uname:n}/\x07/\x1b]8;;\x07\n".into(),
            ),
            (
                "diff",
                "paginate",
                format!("\n\n2026-12-23 09:36{header}9,10c9\n"),
                format!("\n\n{{time}}-{{time}}-{{time}} {{time}}:{{time}}{header}9,10c9\n"),
            ),
            (
                "ss",
                "tcp-info",
                "\t cubic lastsnd:1012 lastack:9\n".into(),
                "\t cubic lastsnd:{time} lastack:{time}\n".into(),
            ),
            (
                "dig",
                "trace",
                "MX 5 . from server ::1 in 12 ms.\n;; Received 5 bytes in 0 ms\n".into(),
                "MX 5 . from server ::1 in {time} ms.\n;; Received 5 bytes in {time} ms\n".into(),
            ),
            // Every other case keeps its bytes.
            ("ls", "sizes", "12 f2\n".into(), "12 f2\n".into()),
        ] {
            let out = replace(program, id, raw.into_bytes()).unwrap();
            assert_eq!(String::from_utf8(out).unwrap(), golden, "{id}");
        }
    }

    #[test]
    fn a_capture_without_the_field_is_refused() {
        for (program, id, raw) in [
            ("ls", "kibibytes", "big\n"),
            ("ls", "kibibytes", ""),
            ("ls", "hyperlink", "/\n"),
            ("ls", "hyperlink", "file:///\n"),
            ("diff", "paginate", "\n\n2026-12-23\n"),
        ] {
            assert!(replace(program, id, raw.into()).is_err(), "{id}: {raw:?}");
        }
    }
}
