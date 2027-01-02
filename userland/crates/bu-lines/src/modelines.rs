//! Options that a file sets for itself in one of its first or last lines. Vim's reference
//! manual, modeline. They can only change how this one file is shown and typed.
use super::{settings, settings::Scope, startup::Source, Editor, Result};
use std::io::Write;

pub(crate) const NOT_HERE: &str = "Not allowed in a modeline";
pub(crate) const NOT_RUN: &str = "E992: Not allowed in a modeline when 'modelineexpr' is off";

/// The options in a line, each with what it is set to.
fn asked(line: &[u8]) -> Option<Vec<Vec<u8>>> {
    let blank = |b: &u8| matches!(b, b' ' | b'\t');
    let (mut rest, any) = (0..line.len()).find_map(|at| {
        if at > 0 && !blank(&line[at - 1]) {
            return None;
        }
        let rest = &line[at..];
        for name in [&b"vi:"[..], b"ex:"] {
            if let Some(rest) = rest.strip_prefix(name) {
                // Measured: at the start of a line ex: is no name.
                return (at > 0 || name[0] == b'v').then_some((rest, true));
            }
        }
        let any = rest.starts_with(b"vim");
        let rest = rest
            .strip_prefix(b"vim")
            .or_else(|| rest.strip_prefix(b"Vim"))?;
        let sign = rest.first().filter(|b| b"<=>".contains(b));
        let rest = &rest[usize::from(sign.is_some())..];
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        let (number, rest) = rest.split_at(digits);
        let number: Option<i64> = std::str::from_utf8(number).ok()?.parse().ok();
        let fits = match (number, sign) {
            (None, None) => true,
            (None, _) => false,
            (Some(n), None) => super::script::VERSION >= n,
            (Some(n), Some(b'<')) => super::script::VERSION < n,
            (Some(n), Some(b'=')) => super::script::VERSION == n,
            (Some(n), _) => super::script::VERSION > n,
        };
        Some((rest.strip_prefix(b":").filter(|_| fits)?, any))
    })?;
    rest = rest.trim_ascii_start();
    let set = rest
        .strip_prefix(b"set ")
        .or_else(|| rest.strip_prefix(b"se "));
    let mut all = vec![Vec::new()];
    let mut text = set.unwrap_or(rest).iter().copied().peekable();
    let mut ended = false;
    while let Some(b) = text.next() {
        match b {
            b'\\' if text.peek() == Some(&b':') => all.last_mut()?.extend(text.next()),
            // A blank after a backslash is one of a value.
            b'\\' => {
                all.last_mut()?.push(b);
                all.last_mut()?.extend(text.next());
            }
            b':' if set.is_some() => {
                ended = true;
                break;
            }
            b':' | b' ' | b'\t' => all.push(Vec::new()),
            _ => all.last_mut()?.push(b),
        }
    }
    // One with "set" has to have an end, and only that can have other text after it.
    (if set.is_some() { ended } else { any }).then_some(())?;
    all.retain(|part| !part.is_empty());
    Some(all)
}

impl Editor {
    /// Set what the first and the last lines of the file ask for, or only what is of the window.
    pub(crate) fn follow_modelines(&mut self, window: bool, out: &mut dyn Write) -> Result<()> {
        let count = self.num("modelines").min(100);
        let help = self.value("buftype") == b"help";
        if !self.flag("modeline") || !self.options.ex || count == 0 || help {
            return Ok(());
        }
        let end = self.buffer.len();
        let last = end.saturating_sub(count).max(count) + 1;
        let file = self.number;
        for row in (1..=count.min(end)).chain(last..=end) {
            // A line that is longer is no comment that a person wrote.
            let line = self.buffer.line(row).filter(|line| line.len() < 10_000);
            let Some(parts) = line.and_then(asked) else {
                continue;
            };
            self.sources.push(Source {
                row,
                ..Source::other(b"modelines")
            });
            for part in parts {
                if self.number != file {
                    // The commands for an event went to another file, which asked for nothing.
                    self.sources.pop();
                    return Ok(());
                }
                // Vim's reference manual, wrap.
                let compared = self.flag("diff") && settings::is_option(&part, "wrap");
                if compared
                    || window && !settings::is_of_window(&part)
                    || settings::passes_by(&part)
                {
                    continue;
                }
                let most = self.num("synmaxcol");
                let result = match settings::refused_here(&part) {
                    None => self.set_options(Scope::Local, &part, out),
                    Some(error) => Err(self.blame(&part, error)),
                };
                // How much work the colors of a long line may be, the user says. 0 is no limit.
                if self.num("synmaxcol").wrapping_sub(1) > most.wrapping_sub(1) {
                    let back = format!("synmaxcol={most}");
                    self.set_options(Scope::Local, back.as_bytes(), out)?;
                }
                if let Err(error) = result {
                    let result = match self.muted {
                        Some(_) => self.pass_over(error, out),
                        None => self.report(error, out),
                    };
                    self.sources.pop();
                    return result;
                }
            }
            self.sources.pop();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::asked;

    #[test]
    fn a_line_asks_for_options_as_in_vim() {
        for (line, parts) in [
            ("# vim: ts=3 sw=5 et", Some("ts=3 sw=5 et")),
            ("# vim:ts=3:sw=5", Some("ts=3 sw=5")),
            ("/* vim: set ts=3 sw=5: tw=9 */", Some("ts=3 sw=5")),
            ("/* vim: set ts=3 sw=5 */", None),
            ("xvim: ts=3", None),
            ("ex:ts=3", None),
            ("x ex:ts=3", Some("ts=3")),
            ("x Vim: ts=3", None),
            ("x Vim: set ts=3:", Some("ts=3")),
            ("x vim>800: ts=3", Some("ts=3")),
            ("x vim<800: ts=3", None),
            ("x vim990: ts=3", None),
            ("x vim: com=b\\:x", Some("com=b:x")),
        ] {
            let found = asked(line.as_bytes()).map(|parts| parts.join(&b' '));
            assert_eq!(found.as_deref(), parts.map(str::as_bytes), "{line}");
        }
    }
}
