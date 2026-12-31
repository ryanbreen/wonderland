//! The message that carries a job's output: its header, and RFC 2045's
//! quoted-printable for its body.
use super::Env;
use std::io::{self, BufRead, Write};

/// Whether MAILTO can go on the mailer's command line, as the reference has it. A name
/// that starts with a hyphen would be read as an option, and one with a blank or a
/// shell character is no address, so no mail is sent for it.
pub fn safe(recipient: &[u8]) -> bool {
    recipient.first().is_some_and(u8::is_ascii_alphanumeric)
        && recipient
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || b"@!:%+-._,/=".contains(c))
}

/// Whether the mailer takes this for a recipient and not for an option. The reference asks
/// no more of the name of an account, which can start with an underscore.
pub fn named(recipient: &[u8]) -> bool {
    recipient.first().is_some_and(|c| *c != b'-')
}

/// The text with `$NAME` and `${NAME}` replaced by the variables of the table, as cronie's
/// crontab(5) has it for MAILTO and MAILFROM.
pub fn expand(text: &[u8], env: &Env) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.iter().position(|c| *c == b'$') {
        out.extend_from_slice(&rest[..at]);
        rest = &rest[at + 1..];
        let braced = rest.first() == Some(&b'{');
        let from = usize::from(braced);
        let word = |c: &u8| c.is_ascii_alphanumeric() || *c == b'_';
        let end = from + rest[from..].iter().take_while(|c| word(c)).count();
        if end == from || braced && rest.get(end) != Some(&b'}') {
            out.push(b'$');
            continue;
        }
        out.extend_from_slice(env.get(&rest[from..end]).map_or(&b""[..], |v| v));
        rest = &rest[end + from..];
    }
    out.extend_from_slice(rest);
    out
}

pub struct Message<'a> {
    /// The sender in cronie's form, whose text is not encoded.
    pub from: Option<&'a [u8]>,
    pub env: &'a Env,
    pub to: &'a [u8],
    pub user: &'a [u8],
    pub host: &'a [u8],
    pub command: &'a [u8],
    pub failed: bool,
    pub charset: &'a str,
}
impl Message<'_> {
    /// Write the header, a blank line, and the output, encoded unless
    /// CONTENT_TRANSFER_ENCODING names another encoding.
    pub fn write(&self, body: impl BufRead, out: &mut impl Write) -> io::Result<()> {
        let get = |name: &[u8]| self.env.get(name).filter(|v| !v.is_empty());
        let mut field = |parts: &[&[u8]]| -> io::Result<()> {
            for part in parts {
                out.write_all(part)?;
            }
            out.write_all(b"\n")
        };
        match (self.from, get(b"MAILFROM")) {
            (Some(from), _) => field(&[b"From: \"(Cron Daemon)\" <", from, b">"])?,
            (_, Some(from)) => field(&[b"From: ", from])?,
            _ => field(&[b"From: root (Cron Daemon)"])?,
        }
        field(&[b"To: ", self.to])?;
        let failed: &[u8] = if self.failed { b" (failed)" } else { b"" };
        let subject: [&[u8]; 7] = [
            b"Subject: Cron <",
            self.user,
            b"@",
            self.host,
            b"> ",
            self.command,
            failed,
        ];
        field(&subject)?;
        field(&[b"MIME-Version: 1.0"])?;
        match get(b"CONTENT_TYPE") {
            Some(kind) => field(&[b"Content-Type: ", kind])?,
            None => field(&[
                b"Content-Type: text/plain; charset=",
                self.charset.as_bytes(),
            ])?,
        }
        let encoding = get(b"CONTENT_TRANSFER_ENCODING");
        let usual: &[u8] = if self.from.is_some() { b"8bit" } else { b"quoted-printable" };
        let name = encoding.map_or(usual, |v| v);
        field(&[b"Content-Transfer-Encoding: ", name])?;
        if self.from.is_some() {
            // RFC 3834: no program answers such a message.
            field(&[b"Auto-Submitted: auto-generated"])?;
            field(&[b"Precedence: bulk"])?;
        }
        for (key, value) in self.env.iter() {
            field(&[b"X-Cron-Env: <", key, b"=", value, b">"])?;
        }
        field(&[])?;
        if name.eq_ignore_ascii_case(b"quoted-printable") {
            quoted(body, out)
        } else {
            let mut body = body;
            io::copy(&mut body, out).map(|_| ())
        }
    }
}

/// RFC 2045, 6.7: a line holds at most 76 characters with its soft break, and the
/// reference stops at 74. A blank before a line's end is followed by a soft break.
fn quoted(mut body: impl BufRead, out: &mut impl Write) -> io::Result<()> {
    let mut column = 0;
    let mut blank = false;
    loop {
        let chunk = body.fill_buf()?;
        if chunk.is_empty() {
            return Ok(());
        }
        let length = chunk.len();
        for &c in chunk {
            if c == b'\n' {
                out.write_all(if blank { b"=\n\n" } else { b"\n" })?;
                column = 0;
                blank = false;
                continue;
            }
            let plain = matches!(c, b' '..=b'~' | b'\t') && c != b'=';
            let width = if plain { 1 } else { 3 };
            if column + width > 73 {
                out.write_all(b"=\n")?;
                column = 0;
            }
            if plain {
                out.write_all(&[c])?;
            } else {
                write!(out, "={c:02X}")?;
            }
            column += width;
            blank = matches!(c, b' ' | b'\t');
        }
        body.consume(length);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn long_lines_blanks_and_bytes() {
        // Debian's cron 3.0pl1-197 wrote these bodies for the same output.
        let mut out = Vec::new();
        let long = format!("{:0100}", 5);
        let text = format!("trail  \nlong {long}\n\u{e9} tab\t\n.\n\r\u{1}\u{7f}\nnonl");
        quoted(text.as_bytes(), &mut out).unwrap();
        let first = format!("long {}", "0".repeat(68));
        let rest = format!("{:032}", 5);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("trail  =\n\n{first}=\n{rest}\n=C3=A9 tab\t=\n\n.\n=0D=01=7F\nnonl")
        );
    }
    #[test]
    fn variables() {
        let mut env = Env::new();
        env.insert(b"USER".to_vec(), b"joe".to_vec());
        for (text, wanted) in [
            ("cron-$USER@example.test", "cron-joe@example.test"),
            ("${USER}s,$NONE,a$", "joes,,a$"),
            ("${USER $ ${}$$USER", "${USER $ ${}$joe"),
        ] {
            assert_eq!(expand(text.as_bytes(), &env), wanted.as_bytes(), "{text}");
        }
    }
    #[test]
    fn recipients() {
        for ok in [&b"root"[..], b"a,b", b"x@example.test"] {
            assert!(safe(ok));
        }
        for bad in [&b"-x"[..], b"a b", b"a;b", b"_x", b""] {
            assert!(!safe(bad));
        }
        assert!(named(b"_x") && !named(b"-x") && !named(b""));
    }
}
