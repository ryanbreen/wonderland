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
        // The time of the export.
        ("ncdu", "export" | "export-extended" | "export-names" | "says-import") => &[(0, &[4])],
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
    if program == "nft" {
        // The number of the process that changed the rules.
        const BY: &[u8] = b" by process ";
        for text in lines.iter_mut().filter(|l| l.starts_with(b"# new generation ")) {
            if let Some(at) = text.windows(BY.len()).position(|w| w == BY).map(|at| at + BY.len()) {
                let count = text[at..].iter().take_while(|b| b.is_ascii_digit()).count();
                text.splice(at..at + count, *b"{time}");
            }
        }
    }
    if program == "rsync" {
        // The speed, how long the list took, and how many bytes crossed, which depends on how many
        // frames they were put in.
        for text in &mut lines {
            let starts = [&b"sent "[..], b"Total bytes ", b"File list generation time: ", b"File list transfer time: "];
            if !starts.iter().any(|start| text.starts_with(start)) {
                continue;
            }
            let words = text.split(|b| *b == b' ').map(|word| match word.first() {
                Some(b'0'..=b'9') => {
                    let parts = word.split(|b| *b == b',').count();
                    let end = if word.ends_with(b"\n") { &b"\n"[..] } else { b"" };
                    [&vec![&b"{time}"[..]; parts].join(&b',')[..], end].concat()
                }
                _ => word.to_vec(),
            });
            *text = words.collect::<Vec<_>>().join(&b' ');
        }
    }
    if matches!(program, "dig" | "host") {
        // How long a reply took, where a line ends with it, and a message's ID,
        // which only dig has an option for.
        for text in &mut lines {
            const ID: &[u8] = b", id: ";
            let id = text.windows(ID.len()).position(|w| w == ID);
            if let Some(at) = id.filter(|_| program == "host") {
                let end = text.len() - 1;
                text.splice(at + ID.len()..end, *b"{time}");
            }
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

/// Replace the round-trip times of ping and traceroute, and the time of day of
/// ping -D.
pub fn trips(text: &[u8]) -> Vec<u8> {
    let number = |c: &u8| c.is_ascii_digit() || *c == b'.';
    let mut out = Vec::new();
    for line in text.split_inclusive(|b| *b == b'\n') {
        // Only a time that is always zero stays, the deviation of one reply.
        let totals = line.starts_with(b"rtt ");
        let mut at = 0;
        while at < line.len() {
            let (before, rest) = (&line[..at], &line[at..]);
            let count = rest.iter().take_while(|c| number(c)).count();
            let tail = &rest[count..];
            let time = before.ends_with(b"time=")
                || before.ends_with(b" loss, time ")
                || before == b"["
                || before.ends_with(b"  ") && tail.starts_with(b" ms")
                || totals && !rest.starts_with(b"0.000 ms");
            let time = time && !before.last().is_some_and(number);
            if count > 0 && time {
                out.extend(b"{time}");
            } else {
                out.extend(&rest[..count.max(1)]);
            }
            at += count.max(1);
        }
    }
    out
}

/// Replace the address that a case names, and the hops that its replies had
/// left.
pub fn gateway(text: Vec<u8>) -> Vec<u8> {
    let text = String::from_utf8_lossy(&text);
    text.replace("127.0.0.1", "{gateway}")
        .replace("ttl=64", "ttl={time}")
        .into()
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

/// Replace the IDs of processes and users, and the times, in what strace shows. The number of -r has
/// spaces before it that align it, which the field of a speed accepts, and that after `[pid` has a field of its own.
pub fn trace(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for line in text.split_inclusive(|b| *b == b'\n') {
        let mut at = 0;
        while at < line.len() {
            let (before, rest) = line.split_at(at);
            let blanks = rest.iter().take_while(|b| **b == b' ').count();
            let digits = rest[blanks..].iter().take_while(|b| b.is_ascii_digit()).count();
            let is_id = [&b": Process "[..], b"si_pid=", b"si_uid=", b"kill(", b"pidfd_open("].iter().any(|lead| before.ends_with(lead));
            let since = before.is_empty() && blanks > 0 && follows(&rest[blanks + digits..], b".000000 ");
            if before.is_empty() && follows(rest, b"0000000000.000000 ") {
                out.extend(b"{time}");
                at += 17;
            } else if before.is_empty() && follows(rest, b"00:00:00 ") {
                out.extend(b"{time}:{time}:{time}");
                at += 8;
            } else if digits > 0 && before.ends_with(b"[pid ") {
                out.extend(b"{pid}");
                at += blanks + digits;
            } else if digits > 0 && since {
                // The field takes the space after the number too.
                out.extend(b"{rate}");
                at += blanks + digits + 8;
            } else if digits > 0 && before.ends_with(b" <") && follows(&rest[digits..], b".000000>") {
                out.extend(b"{time}");
                at += digits + 7;
            } else if digits > 0 && blanks == 0 && is_id {
                out.extend(b"{time}");
                at += digits;
            } else {
                out.push(line[at]);
                at += 1;
            }
        }
    }
    out
}

/// Replace the time and the speed after each transfer of ftp.
pub fn speeds(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for line in text.split_inclusive(|b| *b == b'\n') {
        let text = std::str::from_utf8(line).unwrap_or_default();
        let parts = text.split_once(" in ").and_then(|(start, rest)| {
            let (_, rest) = rest.split_once(" seconds (")?;
            let (_, end) = rest.split_once("bytes/s)")?;
            let known = start.ends_with(" bytes received") || start.ends_with(" bytes sent");
            known.then_some((start, end))
        });
        match parts {
            Some((start, end)) => {
                out.extend(format!("{start} in {{time}} seconds ({{rate}}){end}").bytes());
            }
            None => out.extend(line),
        }
    }
    out
}

/// Replace what changes in a log of wget: the clock, times, speeds, and the
/// process ID of a download in the background.
pub fn log(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for line in text.split_inclusive(|b| matches!(b, b'\n' | b'\r')) {
        let mut at = 0;
        while at < line.len() {
            let (before, rest) = (&line[..at], &line[at..]);
            let edge = !before.last().is_some_and(u8::is_ascii_digit);
            let count = rest
                .iter()
                .take_while(|c| c.is_ascii_digit() || **c == b'.')
                .count();
            let seconds = count > 0 && rest[count..].starts_with(b"s");
            if edge && follows(rest, b"0000-00-00 00:00:00") {
                out.extend(b"{time}-{time}-{time} {time}:{time}:{time}");
                at += 19;
            } else if let Some((size, spent)) = rate(before, rest) {
                out.extend(b"{rate}");
                if spent > 0 {
                    out.extend(b"={time}s");
                }
                at += size + spent;
            } else if edge && seconds && before.ends_with(b"    in ") {
                out.extend(b"{spent}");
                at += count + 1;
                at += line[at..].iter().take_while(|b| **b == b' ').count();
            } else if edge
                && seconds
                && [&b"time: "[..], b" in "]
                    .iter()
                    .any(|w| before.ends_with(w))
                || edge && before.ends_with(b" in ") && rest[count..].starts_with(b" seconds.")
                || edge && before.ends_with(b", pid ")
            {
                let stop = before.ends_with(b", pid ") && rest[..count].ends_with(b".");
                out.extend(b"{time}");
                at += count - usize::from(stop);
            } else {
                out.push(line[at]);
                at += 1;
            }
        }
    }
    out
}
/// Whether text starts with this form, in which a 0 is any digit.
fn follows(text: &[u8], form: &[u8]) -> bool {
    text.len() >= form.len()
        && text.iter().zip(form).all(|(c, form)| match form {
            b'0' => c.is_ascii_digit(),
            _ => c == form,
        })
}
/// The length of a speed that starts here, which has parentheses around it or
/// ends a row of dots, and the length of the time after it there.
fn rate(before: &[u8], rest: &[u8]) -> Option<(usize, usize)> {
    let row = before.trim_ascii_start();
    let row = row.first().is_some_and(u8::is_ascii_digit) && row.contains(&b'K');
    if !before.ends_with(b"(") && !(row && rest[0] == b' ') {
        return None;
    }
    let run = |text: &[u8], own: &dyn Fn(&u8) -> bool| text.iter().take_while(|c| own(c)).count();
    let number = |c: &u8| c.is_ascii_digit() || *c == b'.';
    let mut size = run(rest, &|c| *c == b' ');
    let count = run(&rest[size..], &number);
    if count == 0 || !rest[size].is_ascii_digit() {
        return None;
    }
    size += count;
    size += usize::from(rest.get(size) == Some(&b' '));
    size += usize::from(matches!(rest.get(size), Some(b'K' | b'M' | b'G' | b'T')));
    let after = &rest[size..];
    if row {
        let time = run(after.strip_prefix(b"=")?, &number);
        return after[1 + time..]
            .starts_with(b"s")
            .then_some((size, time + 2));
    }
    let unit = after.starts_with(b"B/s)") || after.starts_with(b"b/s)");
    unit.then_some((size + 3, 0))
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
    use super::{log, replace, trace, transfer, trips};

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
    fn a_report_of_ftp_loses_its_time_and_speed() {
        let raw = b"5 in 1 seconds (2 bytes/s)\n5 bytes sent in 0.01 seconds (2.5 kbytes/s)\n";
        let golden = b"5 in 1 seconds (2 bytes/s)\n5 bytes sent in {time} seconds ({rate})\n";
        assert_eq!(super::speeds(raw), golden);
    }

    #[test]
    fn traces_lose_only_ids_and_times() {
        for (raw, golden) in [
            ("[pid    17] read(3) = 17 <0.000120>\n", "[pid {pid}] read(3) = 17 <{time}>\n"),
            ("{prog}: Process 17 attached\n", "{prog}: Process {time} attached\n"),
            ("{si_pid=17, si_uid=0, si_status=17}\n", "{si_pid={time}, si_uid={time}, si_status=17}\n"),
            ("     0.000034 read(3) = 0.5\n", "{rate}read(3) = 0.5\n"),
            ("1798499108.284892 read()\n01:02:03 read()\n", "{time} read()\n{time}:{time}:{time} read()\n"),
        ] {
            assert_eq!(String::from_utf8(trace(raw.as_bytes())).unwrap(), golden);
        }
    }

    #[test]
    fn logs_lose_only_what_changes() {
        for (raw, golden) in [
            (
                "--2026-12-23 01:02:03--  http://h/2026\n",
                "--{time}-{time}-{time} {time}:{time}:{time}--  http://h/2026\n",
            ),
            (
                "2026-12-23 01:02:03 (1.23 MB/s) - 'a' saved [2/2]\n",
                "{time}-{time}-{time} {time}:{time}:{time} ({rate}) - 'a' saved [2/2]\n",
            ),
            (
                "     0K ..  100%  123M=0s\n",
                "     0K ..  100%{rate}={time}s\n",
            ),
            (
                "     0K ..  100% 6.00 =1.8s\n",
                "     0K ..  100%{rate}={time}s\n",
            ),
            (
                "\ra  100%[===>]  2  --.-KB/s    in 0.001s  \n",
                "\ra  100%[===>]  2  --.-KB/s    in {spent}\n",
            ),
            (
                "Total wall clock time: 0.02s\nDownloaded: 5 files, 120 in 0s (980 KB/s)\n",
                "Total wall clock time: {time}s\nDownloaded: 5 files, 120 in {time}s ({rate})\n",
            ),
            (
                "Converted links in 2 files in 0.001 seconds.\n",
                "Converted links in 2 files in {time} seconds.\n",
            ),
            ("Continuing, pid 123.\n", "Continuing, pid {time}.\n"),
            (
                "Length: 11 (1.2K) [text/plain]\n",
                "Length: 11 (1.2K) [text/plain]\n",
            ),
        ] {
            assert_eq!(String::from_utf8(log(raw.as_bytes())).unwrap(), golden);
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
            (
                "rsync",
                "stats",
                "File list transfer time: 0.001 seconds\nsent 1 bytes  received 2,345 bytes  4,692.00 bytes/sec\n".into(),
                "File list transfer time: {time} seconds\nsent {time} bytes  received {time},{time} bytes  {time},{time} bytes/sec\n".into(),
            ),
            (
                "nft",
                "echo",
                "# new generation 3 by process 95 (nft)\n".into(),
                "# new generation 3 by process {time} (nft)\n".into(),
            ),
            // Every other case keeps its bytes.
            ("ls", "sizes", "12 f2\n".into(), "12 f2\n".into()),
        ] {
            let out = replace(program, id, raw.into_bytes()).unwrap();
            assert_eq!(String::from_utf8(out).unwrap(), golden, "{id}");
        }
    }

    #[test]
    fn round_trips_become_times() {
        for (raw, golden) in [
            (
                "64 bytes from 127.0.0.1: icmp_seq=1 ttl=64 time=0.021 ms\n",
                "64 bytes from 127.0.0.1: icmp_seq=1 ttl=64 time={time} ms\n",
            ),
            (
                "0% packet loss, time 1023ms\n",
                "0% packet loss, time {time}ms\n",
            ),
            (
                "rtt min/avg/max/mdev = 0.021/0.021/0.021/0.000 ms\n",
                "rtt min/avg/max/mdev = {time}/{time}/{time}/0.000 ms\n",
            ),
            (
                " 1  127.0.0.1  0.081 ms  0.011 ms *\n",
                " 1  127.0.0.1  {time} ms  {time} ms *\n",
            ),
        ] {
            assert_eq!(String::from_utf8(trips(raw.as_bytes())).unwrap(), golden);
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
