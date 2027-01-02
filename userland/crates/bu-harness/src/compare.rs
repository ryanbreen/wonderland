use bu_case::{first_difference, normalize_stderr, renamed, Case, Goldens};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::ExitStatus;

/// The lines of `ldd` without the address of each library, which differs in each run of the original.
fn without_addresses(out: &[u8]) -> Vec<u8> {
    let mut kept = Vec::with_capacity(out.len());
    for line in out.split_inclusive(|&b| b == b'\n') {
        match line.split_last_chunk::<22>() {
            Some((name, address))
                if address.starts_with(b" (0x")
                    && address[4..20].iter().all(u8::is_ascii_hexdigit)
                    && address.ends_with(b")\n") =>
            {
                kept.extend_from_slice(name);
                kept.push(b'\n');
            }
            _ => kept.extend_from_slice(line),
        }
    }
    kept
}

pub fn check(
    case: &Case,
    binary: &Path,
    scratch: &Path,
    mut goldens: Goldens,
    status: ExitStatus,
    out: &[u8],
    err: &[u8],
) -> Result<Option<String>, String> {
    let status = match status.code() {
        Some(code) => code.to_string(),
        None => format!("signal:{}", status.signal().ok_or("unknown exit status")?),
    };
    // Drain stdout normally so a variable-length map cannot trigger SIGPIPE.
    // Compare whole lines, including their terminators, after fixture expansion.
    let out = if let Some(lines) = case.env.get("BTEST_STDOUT_LINES") {
        // Column widths and optional counters vary by process and kernel.
        // Both Linux and Breenix expose these fields only in the -XX view.
        if case.id == "all-fields" && binary.ends_with("pmap") {
            let heading = out.split(|&b| b == b'\n').nth(1).unwrap_or_default();
            for field in ["Shared_Clean", "VmFlags"] {
                if !heading
                    .split(u8::is_ascii_whitespace)
                    .any(|w| w == field.as_bytes())
                {
                    return Ok(Some(format!("pmap -XX heading lacks {field}")));
                }
            }
        }
        let count = lines
            .to_str()
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|&n| n > 0)
            .ok_or("invalid stdout line count")?;
        let end = |bytes: &[u8]| {
            bytes
                .iter()
                .enumerate()
                .filter(|(_, b)| **b == b'\n')
                .nth(count - 1)
                .map(|(i, _)| i + 1)
        };
        if end(&goldens.out) != Some(goldens.out.len()) {
            return Err("wrong number of golden lines".into());
        }
        &out[..end(out).unwrap_or(out.len())]
    } else {
        out
    };
    if let Some(spec) = &case.fuzz {
        spec.check(&status)?;
    }
    let err = normalize_stderr(err, binary);
    let listed;
    let out = if binary.ends_with("ldd") {
        listed = without_addresses(out);
        &listed[..]
    } else {
        out
    };
    if case.env.contains_key("LOOPBACK_PEER") {
        for (key, address) in [
            ("{loopback}", std::net::Ipv4Addr::LOCALHOST),
            ("{wildcard}", std::net::Ipv4Addr::UNSPECIFIED),
        ] {
            replace(
                &mut goldens.out,
                key.as_bytes(),
                address.to_string().as_bytes(),
            );
        }
    }
    if let Some(program) = binary.file_name().and_then(|name| name.to_str()) {
        for text in [&mut goldens.out, &mut goldens.err] {
            *text = renamed::expected(program, std::mem::take(text));
        }
    }
    // These commands print canonical paths. Require the exact case root
    // in place of the capture container's private working directory.
    let absolute =
        ["parted", "partprobe", "mount", "nano", "rsync", "sudo", "sudoedit", "systemctl", "waxseal"];
    if absolute
        .iter()
        .any(|name| binary.ends_with(name))
    {
        let path = [scratch.as_os_str().as_encoded_bytes(), b"/"].concat();
        for text in [&mut goldens.out, &mut goldens.err] {
            replace(text, b"/work/", &path);
        }
    }
    // mandb and catman name each hierarchy by its absolute path. bcapture's
    // unprivileged account works in one of these two directories.
    if binary.ends_with("mandb") || binary.ends_with("catman") {
        for directory in ["/tmp/pages", "/tmp/index"] {
            for text in [&mut goldens.out, &mut goldens.err] {
                replace(
                    text,
                    directory.as_bytes(),
                    scratch.as_os_str().as_encoded_bytes(),
                );
            }
        }
    }
    goldens.out = pipes(&goldens.out, out, scratch)?;
    goldens.err = pipes(&goldens.err, &err, scratch)?;
    random(&mut goldens, out)?;
    if case.env.contains_key("BTEST_TIME") {
        goldens.out = times(&goldens.out, out)?;
        goldens.err = times(&goldens.err, &err)?;
    }
    if let Some(diff) = first_difference(
        &goldens.out,
        out,
        &goldens.err,
        &err,
        &goldens.status,
        &status,
    ) {
        return Ok(Some(diff));
    }
    goldens.compare_tree(case, scratch)
}

/// Fill `{uname:X}` with the system field that uname(1) prints for `-X`.
/// The golden fixes which fields appear, their order, and the separators.
pub fn system(
    text: &mut Vec<u8>,
    query: impl Fn(char) -> Result<Vec<u8>, String>,
) -> Result<(), String> {
    let short = b"{uname:short}";
    if text.windows(short.len()).any(|s| s == short) {
        let node = query('n')?;
        replace(
            text,
            short,
            node.split(|b| *b == b'.').next().unwrap_or_default(),
        );
    }
    for field in ['s', 'n', 'r', 'v', 'm'] {
        let key = format!("{{uname:{field}}}");
        if text.windows(key.len()).any(|w| w == key.as_bytes()) {
            replace(text, key.as_bytes(), &query(field)?);
        }
    }
    Ok(())
}

pub fn gateway(text: &mut Vec<u8>, ip: std::net::Ipv4Addr) {
    replace(text, b"{gateway}", ip.to_string().as_bytes());
}

fn replace(text: &mut Vec<u8>, key: &[u8], value: &[u8]) {
    let mut at = 0;
    while let Some(n) = text[at..].windows(key.len()).position(|w| w == key) {
        at += n;
        text.splice(at..at + key.len(), value.iter().copied());
        at += value.len();
    }
}

/// `{pipe:N}` accepts either operand that bu-sys's `inherit_pipe` gives a child:
/// `/dev/fd/N`, with the reference's own number, or, on a host whose
/// descriptors above 2 have no names, a named pipe in the case directory. Its
/// whole path has to match, up to the numbers that keep the name unique.
fn pipes(expected: &[u8], actual: &[u8], scratch: &Path) -> Result<Vec<u8>, String> {
    const OPEN: &[u8] = b"{pipe:";
    let mut out = Vec::new();
    let mut rest = expected;
    while let Some(n) = rest.windows(OPEN.len()).position(|w| w == OPEN) {
        out.extend_from_slice(&rest[..n]);
        let tail = &rest[n + OPEN.len()..];
        let (number, after) = number(tail)
            .and_then(|(number, after)| Some((number, after.strip_prefix(b"}")?)))
            .ok_or("invalid {pipe:N} in golden")?;
        let text = actual.get(out.len()..).unwrap_or_default();
        let left = text
            .strip_prefix(b"/dev/fd/")
            .and_then(|s| s.strip_prefix(number))
            .or_else(|| private_pipe(text, scratch))
            .ok_or("expected the name of a pipe")?;
        out.extend_from_slice(&text[..text.len() - left.len()]);
        rest = after;
    }
    out.extend_from_slice(rest);
    Ok(out)
}

/// The digits that text starts with, and what follows them.
fn number(text: &[u8]) -> Option<(&[u8], &[u8])> {
    let digits = text.iter().take_while(|b| b.is_ascii_digit()).count();
    (digits > 0).then(|| text.split_at(digits))
}

/// What follows the path of a named pipe that `inherit_pipe` made in `scratch`.
fn private_pipe<'a>(text: &'a [u8], scratch: &Path) -> Option<&'a [u8]> {
    let process = text
        .strip_prefix(scratch.as_os_str().as_encoded_bytes())?
        .strip_prefix(b"/bu-pipe-")?;
    let count = number(process)?.1.strip_prefix(b"-")?;
    number(count)?.1.strip_prefix(b"/pipe")
}

/// `{random:N}` in stdout accepts the N letters or digits that mktemp(1)
/// chose. `{random}` in the tree then requires the file of that name.
/// `{hex:N}` accepts N lowercase hexadecimal digits, so a UUID's golden is its
/// five `{hex:N}` fields between literal hyphens and fixed digits.
/// A golden may hold several, as the fields of a UUID do; each takes the
/// bytes at its own place, and the tree names the first `{random:N}`.
fn random(goldens: &mut Goldens, actual: &[u8]) -> Result<(), String> {
    const RANDOM: &[u8] = b"{random:";
    const HEX: &[u8] = b"{hex:";
    let opens = |w: &[u8]| w.starts_with(RANDOM) || w.starts_with(HEX);
    let mut first = None;
    let mut from = 0;
    while let Some(n) = (from..goldens.out.len()).position(|i| opens(&goldens.out[i..])) {
        let at = from + n;
        let hex = goldens.out[at..].starts_with(HEX);
        let open = if hex { HEX.len() } else { RANDOM.len() };
        let tail = &goldens.out[at + open..];
        let digits = tail.iter().take_while(|b| b.is_ascii_digit()).count();
        let count: usize = std::str::from_utf8(&tail[..digits])
            .ok()
            .and_then(|s| s.parse().ok())
            .filter(|&n| n > 0 && tail.get(digits) == Some(&b'}'))
            .ok_or(if hex {
                "invalid {hex:N} in golden"
            } else {
                "invalid {random:N} in golden"
            })?;
        let field = actual.get(at..).and_then(|s| s.get(..count));
        let name = if hex {
            field
                .filter(|s| s.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
                .ok_or("expected lowercase hexadecimal digits")?
        } else {
            field
                .filter(|s| s.iter().all(u8::is_ascii_alphanumeric) && s.iter().any(|&b| b != b'X'))
                .ok_or("expected a random name")?
        }
        .to_vec();
        goldens
            .out
            .splice(at..at + open + digits + 1, name.iter().copied());
        from = at + count;
        if !hex {
            first.get_or_insert(name);
        }
    }
    if let (Some(name), Some(tree)) = (first, &mut goldens.tree) {
        let hex: String = name.iter().map(|b| format!("{b:02x}")).collect();
        replace(tree, b"{random}", hex.as_bytes());
    }
    Ok(())
}

/// Expand only explicitly requested numeric fields. Delimiters and
/// surrounding bytes must still compare exactly. A field with a point after it in the
/// golden, as in `{time}.{time}`, takes no fraction itself.
///
/// `{rate}` accepts the speed of a transfer, a number with the spaces that align
/// it and its unit, and `{spent}` a number of seconds with the spaces after it.
///
/// `{pid}` accepts a process ID in strace's five columns. strace then fills the line up to the
/// column of the result, so each digit past the fifth takes the place of one of those spaces.
fn times(expected: &[u8], actual: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut rest = expected.to_vec();
    let keys = [&b"{time}"[..], b"{rate}", b"{spent}", b"{pid}"];
    let find = |rest: &[u8]| {
        let mut found = (0..rest.len()).filter(|&at| rest[at] == b'{');
        found.find_map(|at| {
            let key = keys.into_iter().find(|key| rest[at..].starts_with(key));
            Some((at, key?))
        })
    };
    while let Some((n, key)) = find(&rest) {
        out.extend_from_slice(&rest[..n]);
        let value = actual.get(out.len()..).unwrap_or_default();
        let digits = |s: &[u8]| s.iter().take_while(|v| v.is_ascii_digit()).count();
        let blanks = |s: &[u8]| s.iter().take_while(|v| **v == b' ').count();
        let aligned = key == b"{rate}" || key == b"{pid}";
        let lead = if aligned { blanks(value) } else { 0 };
        let mut len = lead + digits(&value[lead..]);
        if len == lead {
            return Err("expected unsigned time".into());
        }
        let whole = rest[n + key.len()..].starts_with(b".");
        let fraction = value[len..]
            .strip_prefix(b".")
            .is_some_and(|v| digits(v) > 0);
        if fraction && !whole {
            len += 1 + digits(&value[len + 1..]);
        }
        if key == b"{rate}" {
            len += usize::from(value.get(len) == Some(&b' '));
            len += usize::from(matches!(
                value.get(len),
                Some(b'k' | b'K' | b'M' | b'G' | b'T')
            ));
            let units = [&b"B/s"[..], b"b/s", b"bytes/s"];
            let unit = units.iter().find(|unit| value[len..].starts_with(unit));
            len += unit.map_or(0, |unit| unit.len());
        } else if key == b"{spent}" {
            if value.get(len) != Some(&b's') {
                return Err("expected seconds".into());
            }
            len += 1 + blanks(&value[len + 1..]);
        }
        out.extend_from_slice(&value[..len]);
        rest.drain(..n + key.len());
        if key == b"{pid}" {
            if len != (len - lead).max(COLUMNS) {
                return Err("expected a process ID in five columns".into());
            }
            give_way(&mut rest, len - COLUMNS);
        }
    }
    out.extend_from_slice(&rest);
    Ok(out)
}

const COLUMNS: usize = 5;

/// Take `count` of the spaces that fill the first line of `text` up to its result, all but one.
fn give_way(text: &mut Vec<u8>, count: usize) {
    let end = text.iter().position(|b| *b == b'\n').unwrap_or(text.len());
    if let Some(at) = text[..end].windows(4).rposition(|w| w == b"  = ") {
        let spaces = text[..at].iter().rev().take_while(|b| **b == b' ').count() + 1;
        text.drain(at + 1 - count.min(spaces)..at + 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn goldens(out: &[u8]) -> Goldens {
        Goldens {
            tree: None,
            out: out.to_vec(),
            err: Vec::new(),
            status: "0".into(),
        }
    }

    #[test]
    fn every_random_field_takes_its_own_bytes() {
        let pattern = b"{random:8}-{random:4}-4{random:3}-{random:4}-{random:12}\n";
        let uuid = b"ecf3b67b-9c82-48b7-9cb5-107f9e5bdcdf\n";
        let mut g = goldens(pattern);
        random(&mut g, uuid).unwrap();
        assert_eq!(g.out, uuid);
        // The fixed version digit still has to match.
        let mut g = goldens(pattern);
        random(&mut g, b"ecf3b67b-9c82-18b7-9cb5-107f9e5bdcdf\n").unwrap();
        assert_ne!(g.out, b"ecf3b67b-9c82-18b7-9cb5-107f9e5bdcdf\n");
        // A separator in place of a field's byte is not a random name.
        let mut g = goldens(pattern);
        assert!(random(&mut g, b"ecf3b67b-9c8--48b7-9cb5-107f9e5bdcdf\n").is_err());
    }

    #[test]
    fn a_transfer_can_take_any_time_at_any_speed() {
        let golden = b"100%{rate}={time}s\n({rate}) in {spent}\n";
        for actual in [
            &b"100% 1.23M=0.001s\n(12.3 MB/s) in 0s      \n"[..],
            b"100% 6.00 =1.8s\n(980 B/s) in 0.02s\n",
            b"100% 6.00 kbytes/s=1.8s\n(980 bytes/s) in 0.02s\n",
        ] {
            assert_eq!(times(golden, actual).unwrap(), actual);
        }
        let slow = b"100% --.-K=0s\n";
        assert!(times(golden, slow).is_err());
    }

    #[test]
    fn a_fraction_can_have_its_own_field() {
        let golden = b"{time}:{time}.{time}+00:00\n";
        assert_eq!(
            times(golden, b"04:05.633+00:00\n").unwrap(),
            b"04:05.633+00:00\n"
        );
        assert_ne!(
            times(golden, b"04:05+00:00\n").unwrap_or_default(),
            b"04:05+00:00\n"
        );
    }

    #[test]
    fn a_long_process_id_takes_the_place_of_padding() {
        let golden = b"[pid {pid}] close(99)     = 0\n[pid {pid}] read(3) = 1\nclose(4)  = 0\n";
        for actual in [
            &b"[pid    17] close(99)     = 0\n[pid 12345] read(3) = 1\nclose(4)  = 0\n"[..],
            b"[pid 113186] close(99)    = 0\n[pid 113186] read(3) = 1\nclose(4)  = 0\n",
            b"[pid 4194304000] close(99) = 0\n[pid 1131867] read(3) = 1\nclose(4)  = 0\n",
        ] {
            assert_eq!(times(golden, actual).unwrap(), actual);
        }
        // The result still has its column, and no other line gives way.
        for wrong in [
            &b"[pid 113186] close(99)     = 0\n[pid 113186] read(3) = 1\nclose(4)  = 0\n"[..],
            b"[pid 12345] close(99)    = 0\n[pid 12345] read(3) = 1\nclose(4)  = 0\n",
            b"[pid 113186] close(99)    = 0\n[pid 113186] read(3) = 1\nclose(4) = 0\n",
        ] {
            assert_ne!(times(golden, wrong), Ok(wrong.to_vec()));
        }
        assert!(times(golden, b"[pid 17] close(99)     = 0\n").is_err());
    }

    #[test]
    fn pipe_names_match_whole_paths() {
        let scratch = Path::new("/work/case-two");
        let expected = b"cmp: EOF on {pipe:5} after byte 7\n";
        // FreeBSD gives the first name with fdescfs(4), and the second without.
        for actual in [
            &b"cmp: EOF on /dev/fd/5 after byte 7\n"[..],
            b"cmp: EOF on /work/case-two/bu-pipe-41-0/pipe after byte 7\n",
        ] {
            assert_eq!(pipes(expected, actual, scratch).unwrap(), actual);
        }
        for wrong in [
            &b"cmp: EOF on /dev/fd/6 after byte 7\n"[..],
            b"cmp: EOF on /work/case-one/bu-pipe-41-0/pipe after byte 7\n",
            b"cmp: EOF on /work/case-two/bu-pipe-41-/pipe after byte 7\n",
            b"cmp: EOF on ",
        ] {
            assert!(pipes(expected, wrong, scratch).is_err(), "{wrong:?}");
        }
        // The rest of the line still has to match.
        for other in [
            &b"cmp: EOF on /dev/fd/51 after byte 7\n"[..],
            b"cmp: EOF on /work/case-two/bu-pipe-41-0/pipe after byte 8\n",
        ] {
            assert_ne!(pipes(expected, other, scratch).unwrap(), other);
        }
        assert!(pipes(b"{pipe:}", b"/dev/fd/5", scratch).is_err());
    }

    #[test]
    fn uuid_fields_take_only_hex_digits() {
        let pattern = b"{hex:8}-{hex:4}-4{hex:3}-{hex:4}-{hex:12}\n";
        let uuid = b"ecf3b67b-9c82-48b7-9cb5-107f9e5bdcdf\n";
        let mut g = goldens(pattern);
        random(&mut g, uuid).unwrap();
        assert_eq!(g.out, uuid);
        // A letter past f, or an uppercase digit, is not part of a UUID.
        for wrong in [
            &b"ecf3b67g-9c82-48b7-9cb5-107f9e5bdcdf\n"[..],
            b"ecf3b67b-9c82-48b7-9cb5-107f9e5bdcdZ\n",
            b"ECF3B67B-9c82-48b7-9cb5-107f9e5bdcdf\n",
            b"ecf3b67b-9c8--48b7-9cb5-107f9e5bdcdf\n",
        ] {
            let mut g = goldens(pattern);
            assert!(random(&mut g, wrong).is_err(), "{wrong:?}");
        }
        // The hyphens and fixed digits between the fields still have to match.
        let mut g = goldens(pattern);
        random(&mut g, b"ecf3b67b09c82048b709cb50107f9e5bdcdf\n").unwrap();
        assert_ne!(g.out, b"ecf3b67b09c82048b709cb50107f9e5bdcdf\n");
    }
}
