//! Servers with a mailbox for curl's cases, over IMAP and POP3. The words of a
//! case's name say what a server can do. XLOG answers with every line that the
//! server got, on any connection.
use super::mail::{Link, PASSWORD, USER};
use bu_mac::{digest, hex};
use std::io;

const MECHANISMS: [&str; 7] = [
    "PLAIN",
    "LOGIN",
    "CRAM-MD5",
    "DIGEST-MD5",
    "XOAUTH2",
    "OAUTHBEARER",
    "EXTERNAL",
];
/// The messages of the mailbox. The second has lines that look like replies.
const MESSAGES: [&str; 2] = [
    "Subject: one\r\nFrom: bob@b.test\r\n\r\nFirst.\r\n",
    "Subject: two\r\n\r\nA004 OK done\r\n* 1 FETCH ()\r\n.\r\n..\r\nLast.\r\n",
];

pub(super) fn has(id: &str, word: &str) -> bool {
    id.split('-').any(|own| own == word)
}

/// The next word of a command, which can be in quotes.
fn word(text: &mut &str) -> String {
    let mut out = String::new();
    let mut quoted = false;
    let mut chars = text.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' if out.is_empty() && !quoted => quoted = true,
            '"' if quoted => quoted = false,
            '\\' if quoted => out.extend(chars.next().map(|(_, c)| c)),
            ' ' if !quoted => {
                *text = &text[at + 1..];
                return out;
            }
            c => out.push(c),
        }
    }
    *text = "";
    out
}

/// In the cases about redirects, the first connection gets one over HTTP.
pub(super) fn redirected(link: &mut Link, id: &str, to: &str) -> io::Result<bool> {
    let first = has(id, "redirect") && link.told().is_empty();
    if first {
        while link.line()?.is_some_and(|line| !line.is_empty()) {}
        link.say(&format!(
            "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ))?;
    }
    Ok(first)
}

pub(super) fn imap(link: &mut Link, id: &str) -> io::Result<()> {
    if redirected(link, id, "imap://127.0.0.1:29472/")? {
        return Ok(());
    }
    let known = has(id, "known");
    link.say(match () {
        () if has(id, "busy") => "* BYE Not today\r\n",
        () if known => "* PREAUTH Welcome\r\n",
        () => "* OK ready\r\n",
    })?;
    let mut secure = link.is_secure();
    while let Some(line) = link.line()? {
        let line = String::from_utf8_lossy(&line).into_owned();
        let (tag, mut rest) = line.split_once(' ').unwrap_or((&line, ""));
        let command = word(&mut rest);
        let mut verb = command.to_ascii_uppercase();
        if verb == "UID" {
            verb += " ";
            verb += &word(&mut rest).to_ascii_uppercase();
        }
        let mut done = "OK done";
        match &verb[..] {
            "CAPABILITY" => {
                let mut out = String::from("* CAPABILITY IMAP4rev1");
                if has(id, "tls") && !secure {
                    out += " STARTTLS";
                }
                if has(id, "early") {
                    out += " SASL-IR";
                }
                if has(id, "disabled") {
                    out += " LOGINDISABLED";
                }
                if has(id, "sasl") {
                    out.extend(MECHANISMS.map(|name| format!(" AUTH={name}")));
                }
                if has(id, "kerberos") {
                    out += " AUTH=GSSAPI";
                }
                link.say(&(out + "\r\n"))?;
            }
            "STARTTLS" if secure || !has(id, "tls") || has(id, "refused") => done = "NO not now",
            "STARTTLS" => {
                // What comes before TLS must not count after it.
                let more = match has(id, "ahead") {
                    true => "* CAPABILITY AUTH=PLAIN\r\n",
                    false => "",
                };
                link.say(&format!("{tag} OK go on\r\n{more}"))?;
                link.secure()?;
                secure = true;
                continue;
            }
            "LOGIN" => {
                let (user, password) = (word(&mut rest), word(&mut rest));
                let own = user == USER && password == PASSWORD;
                let odd = user == "a \"b\\" && password == "p{w";
                if !own && !odd {
                    done = "NO who?";
                }
            }
            "AUTHENTICATE" => {
                let mut name = word(&mut rest);
                if name == "GSSAPI" && has(id, "false") {
                    name += "-FALSE";
                }
                let first = Some(rest.as_bytes()).filter(|text| !text.is_empty());
                if !link.login(&name, first, "+ ")? {
                    done = "NO who?";
                }
            }
            "LIST" => {
                let (_, name) = (word(&mut rest), word(&mut rest));
                if name == "none" {
                    done = "NO no such place";
                } else {
                    link.say(
                        "* LIST (\\HasNoChildren) \"/\" INBOX\r\n* 2 EXISTS\r\n\
                         * LIST () \"/\" \"a b\"\r\n",
                    )?;
                }
            }
            "SELECT" => match &word(&mut rest)[..] {
                "none" => done = "NO no such mailbox",
                _ => link.say("* 2 EXISTS\r\n* OK [UIDVALIDITY 7] UIDs valid\r\n")?,
            },
            "FETCH" | "UID FETCH" => {
                let number = word(&mut rest);
                let Some(text) = number.parse().ok().and_then(message) else {
                    done = match number == "9" {
                        true => "OK nothing there",
                        false => "NO no such message",
                    };
                    link.say(&format!("{tag} {done}\r\n"))?;
                    continue;
                };
                let start = text.find("\r\n\r\n").map_or(0, |at| at + 4);
                let part = match rest.contains("[TEXT]") {
                    true => &text[start..],
                    false => text,
                };
                let size = part.len();
                let head = format!("* {number} FETCH ({rest} {{{size}}}\r\n");
                if has(id, "cut") {
                    return link.say(&(head + &part[..10]));
                }
                link.say(&format!("{head}{part})\r\n"))?;
            }
            "SEARCH" => link.say("* 2 EXISTS\r\n* SEARCH 1 2\r\n")?,
            "STORE" => link.say("* 1 FETCH (FLAGS (\\Deleted))\r\n* 2 EXISTS\r\n")?,
            "NOOP" => link.say("* 2 EXISTS\r\n")?,
            "APPEND" => {
                let folder = word(&mut rest);
                let size = rest.rsplit(['{', '}']).nth(1).and_then(|n| n.parse().ok());
                let Some(size) = size.filter(|_| folder != "none") else {
                    link.say(&format!("{tag} NO no such mailbox\r\n"))?;
                    continue;
                };
                link.say("+ Go on\r\n")?;
                link.body(size)?;
                link.line()?;
                if folder == "full" {
                    done = "NO no room";
                }
            }
            "XLOG" => {
                let lines = link.told();
                let lines = lines.iter().map(|line| format!("* XLOG <{line}>\r\n"));
                link.say(&lines.collect::<String>())?;
            }
            "LOGOUT" => return link.say(&format!("* BYE\r\n{tag} OK done\r\n")),
            _ => done = "BAD what?",
        }
        link.say(&format!("{tag} {done}\r\n"))?;
    }
    Ok(())
}
fn message(number: usize) -> Option<&'static str> {
    MESSAGES.get(number.checked_sub(1)?).copied()
}

pub(super) fn pop3(link: &mut Link, id: &str) -> io::Result<()> {
    const STAMP: &str = "<1.2@mail.test>";
    if redirected(link, id, "pop3://ann:pw@127.0.0.1:29474/1")? {
        return Ok(());
    }
    if has(id, "busy") {
        link.say("-ERR Not today\r\n")?;
        return link.line().map(drop);
    }
    match has(id, "apop") {
        true => link.say(&format!("+OK ready {STAMP}\r\n"))?,
        false => link.say("+OK ready\r\n")?,
    }
    let mut secure = link.is_secure();
    while let Some(line) = link.line()? {
        let line = String::from_utf8_lossy(&line).into_owned();
        let (verb, rest) = line.split_once(' ').unwrap_or((&line, ""));
        let text = rest.split(' ').next().and_then(|n| n.parse().ok());
        let text = text.and_then(message);
        let dots = |text: &str| {
            let lines = text.split_inclusive("\r\n");
            let lines = lines.map(|line| match line.starts_with('.') {
                true => format!(".{line}"),
                false => line.into(),
            });
            format!("+OK here\r\n{}.\r\n", lines.collect::<String>())
        };
        match (&verb.to_ascii_uppercase()[..], text) {
            ("CAPA", _) if !has(id, "old") => {
                let mut out = String::from("TOP\r\nUIDL\r\n");
                if !has(id, "disabled") {
                    out += "USER\r\n";
                }
                if has(id, "tls") && !secure {
                    out += "STLS\r\n";
                }
                if has(id, "sasl") {
                    out += &format!("SASL {}\r\n", MECHANISMS.join(" "));
                }
                link.say(&dots(&out))?;
            }
            ("STLS", _) if secure || !has(id, "tls") || has(id, "refused") => {
                link.say("-ERR not now\r\n")?
            }
            ("STLS", _) => {
                // What comes before TLS must not count after it.
                link.say(match has(id, "ahead") {
                    true => "+OK go on\r\n+OK\r\nSASL PLAIN\r\n.\r\n",
                    false => "+OK go on\r\n",
                })?;
                link.secure()?;
                secure = true;
            }
            ("USER", _) => link.say("+OK\r\n")?,
            ("PASS", _) if rest == PASSWORD => link.say("+OK Welcome\r\n")?,
            ("APOP", _) => {
                let proof = hex(&digest("md5", &[STAMP.as_bytes(), PASSWORD.as_bytes()]));
                link.say(match rest == format!("{USER} {proof}") {
                    true => "+OK Welcome\r\n",
                    false => "-ERR who?\r\n",
                })?;
            }
            ("AUTH", _) => {
                let (name, first) = match rest.split_once(' ') {
                    Some((name, first)) => (name, Some(first.as_bytes())),
                    None => (rest, None),
                };
                let known = link.login(name, first, "+ ")?;
                link.say(match known {
                    true => "+OK Welcome\r\n",
                    false => "-ERR who?\r\n",
                })?;
            }
            ("LIST" | "UIDL", _) if rest.is_empty() => link.say(&dots("1 40\r\n2 60\r\n"))?,
            ("LIST" | "UIDL", Some(text)) => link.say(&format!("+OK {rest} {}\r\n", text.len()))?,
            ("RETR", Some(text)) if has(id, "cut") => {
                return link.say(&format!("+OK here\r\n{}", &text[..text.len() - 4]))
            }
            ("RETR", Some(text)) => link.say(&dots(text))?,
            ("TOP", Some(text)) => {
                let start = text.find("\r\n\r\n").map_or(0, |at| at + 4);
                link.say(&dots(&text[..start]))?
            }
            ("STAT", _) => link.say("+OK 2 100\r\n")?,
            ("NOOP", _) | ("DELE", Some(_)) => link.say("+OK\r\n")?,
            ("XLOG", _) => {
                let lines = link.told();
                link.say(&dots(&(lines.join("\r\n") + "\r\n")))?;
            }
            ("QUIT", _) => return link.say("+OK Bye\r\n"),
            _ => link.say("-ERR what?\r\n")?,
        }
    }
    Ok(())
}
