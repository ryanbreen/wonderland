use crate::{script::Substitute, Config};
use bu_bytes::{ByteSlice, ByteString, Charset, Unit};
use bu_regex::{Captures, Regex};
use std::io::{self, Write};

/// Whether TEMPLATE asks for groups or changes case.
fn plain(template: &[u8]) -> bool {
    !template.contains(&b'&') && !template.contains(&b'\\')
}

/// Add TEMPLATE to OUT when all it asks for is whole groups. What remains of
/// it otherwise.
fn copy<'a>(
    out: &mut ByteString,
    mut template: &'a [u8],
    text: &[u8],
    groups: &Captures,
    charset: Charset,
) -> &'a [u8] {
    while let Some(i) = template.iter().position(|b| matches!(b, b'&' | b'\\')) {
        let (group, size) = match template[i..] {
            [b'&', ..] => (Some(0), 1),
            [_, d @ b'0'..=b'9', ..] => (Some(usize::from(d - b'0')), 2),
            [_, b'u' | b'l' | b'U' | b'L' | b'E', ..] | [_] => break,
            _ => (None, 1),
        };
        out.extend_from_slice(&template[..i]);
        template = &template[i + size..];
        match group {
            Some(n) => {
                if let Some(Some(span)) = groups.get(n) {
                    out.extend_from_slice(&text[span.clone()]);
                }
            }
            None => {
                // The character after a backslash stands for itself.
                let width = charset.first(template);
                out.extend_from_slice(&template[..width]);
                template = &template[width..];
            }
        }
    }
    if plain(template) {
        out.extend_from_slice(template);
        return b"";
    }
    template
}

fn expand(
    out: &mut ByteString,
    template: &[u8],
    text: &[u8],
    groups: &Captures,
    &Config { posix, charset, .. }: &Config,
) {
    use Unit::Scalar;
    let template = copy(out, template, text, groups, charset);
    let mut mode = None;
    let mut once = None;
    let mut units = charset.units(template);
    while let Some(mut ch) = units.next() {
        let mut group = None;
        if ch == Scalar('&') {
            group = Some(0)
        } else if ch == Scalar('\\') {
            let Some(code) = units.next() else { break };
            match code {
                Scalar(c @ '0'..='9') => group = Some(c as usize - '0' as usize),
                Scalar(c @ ('u' | 'l')) if !posix => {
                    once = Some(c == 'u');
                    continue;
                }
                Scalar(c @ ('U' | 'L' | 'E')) if !posix => {
                    mode = (c != 'E').then_some(c == 'U');
                    once = None;
                    continue;
                }
                _ => ch = code,
            }
        }
        let mut emit = |u| match (u, once.take().or(mode)) {
            // One character stays one, as in tr and awk: a sharp s has no capital.
            (Scalar(c), Some(true)) => {
                let mut letters = c.to_uppercase();
                let letter = letters.next().filter(|_| letters.next().is_none());
                out.push_unit(Scalar(letter.unwrap_or(c)))
            }
            (Scalar(c), Some(false)) => out.push_unit(Scalar(c.to_lowercase().next().unwrap_or(c))),
            _ => out.push_unit(u),
        };
        if let Some(n) = group {
            if let Some(Some(span)) = groups.get(n) {
                charset.units(&text[span.clone()]).for_each(emit);
            }
        } else {
            emit(ch)
        }
    }
}
pub fn apply(
    sub: &Substitute,
    regex: &Regex,
    text: &mut ByteString,
    out: &mut ByteString,
    config: &Config,
    mut trace: Option<&mut dyn Write>,
) -> io::Result<bool> {
    out.clear();
    let whole = trace.is_none() && !sub.replacement.contains(&b'\\');
    let mut from = 0;
    let mut copied = 0;
    let mut count = 0;
    let mut changed = false;
    let mut previous = None;
    loop {
        let found = if whole {
            let span = regex.find_at_bytes(text, from).map_err(io::Error::other)?;
            span.map(|span| vec![Some(span)])
        } else {
            regex
                .captures_at_bytes(text, from)
                .map_err(io::Error::other)?
        };
        let Some(groups) = found else { break };
        let span = groups[0].as_ref().unwrap();
        // A zero-width match immediately following a match at the same
        // boundary does not count, even before the requested occurrence.
        if !span.is_empty() || previous != Some(span.start) {
            // Measured: only the first match is shown, also when a later one is replaced.
            if let Some(dest) = trace.take() {
                writeln!(dest, "MATCHED REGEX REGISTERS")?;
                for (i, r) in groups.iter().enumerate() {
                    if let Some(r) = r {
                        writeln!(
                            dest,
                            "  regex[{i}] = {}-{} '{}'",
                            r.start,
                            r.end,
                            text[r.clone()].diagnostic()
                        )?
                    }
                }
            }
            count += 1;
            if count >= sub.nth {
                out.extend_from_slice(&text[copied..span.start]);
                expand(out, &sub.replacement, text, &groups, config);
                copied = span.end;
                changed = true;
                if !sub.global {
                    break;
                }
            }
        }
        previous = Some(span.end);
        from = span.end;
        if span.is_empty() {
            if from == text.len() {
                break;
            }
            from += config.charset.first(&text[from..]);
        }
    }
    if changed {
        out.extend_from_slice(&text[copied..]);
        std::mem::swap(text, out);
    }
    Ok(changed)
}

/// TEXT without ambiguity, in lines of WIDTH that SEP ends.
pub fn list(text: &[u8], width: usize, sep: u8) -> String {
    let mut out = String::new();
    let mut col = 0;
    for &b in text {
        let token = match b {
            b'\\' => "\\\\".into(),
            b'\n' => "\\n".into(),
            b'\t' => "\\t".into(),
            b'\r' => "\\r".into(),
            7 => "\\a".into(),
            8 => "\\b".into(),
            11 => "\\v".into(),
            12 => "\\f".into(),
            32..=126 => char::from(b).to_string(),
            _ => format!("\\{b:03o}"),
        };
        if width > 0 && col + token.len() >= width {
            out.push('\\');
            out.push(char::from(sep));
            col = 0;
        }
        col += token.len();
        out.push_str(&token);
    }
    out.push('$');
    out
}
