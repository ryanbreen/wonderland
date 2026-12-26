//! Servers of DICT (RFC 2229), Gopher (RFC 1436), and Telnet (RFC 854) for
//! curl's cases. Each tells the client what it got.
use super::{
    mail::Link,
    mailbox::{has, redirected},
};
use std::io;

pub(super) fn dict(link: &mut Link, id: &str) -> io::Result<()> {
    if redirected(link, id, "dict://127.0.0.1:29478/d:word")? {
        return Ok(());
    }
    // The name of the client has its version.
    let Some(client) = link.unnoted()? else {
        return Ok(());
    };
    super::check(client.starts_with(b"CLIENT "))?;
    let command = link.line()?.unwrap_or_default();
    let quit = link.line()?.unwrap_or_default();
    super::check(quit == b"QUIT")?;
    let command = command.escape_ascii();
    link.say(&format!(
        "220 ready\r\n250 ok\r\n501 {command}\r\n221 bye\r\n"
    ))
}

pub(super) fn gopher(link: &mut Link, id: &str) -> io::Result<()> {
    if redirected(link, id, "gopher://127.0.0.1:29479/0/text")? {
        return Ok(());
    }
    let selector = link.line()?.unwrap_or_default();
    let selector = selector.escape_ascii();
    link.say(&format!(
        "i{selector}\t\terror.host\t1\r\n0Text\t/text\t127.0.0.1\t70\r\n.\r\n"
    ))
}

const SE: u8 = 240;
const NOP: u8 = 241;
const SB: u8 = 250;
const WILL: u8 = 251;
const WONT: u8 = 252;
const DO: u8 = 253;
const DONT: u8 = 254;
const IAC: u8 = 255;

/// Send commands and hear the answers to them. The client refuses the mark that
/// follows (RFC 860), and does so in order. All go out at once, as a client can
/// have options of its own to settle after it read some.
fn settle(link: &mut Link, commands: &[&[u8]]) -> io::Result<()> {
    const MARK: u8 = 6;
    let mut all = Vec::new();
    for command in commands.iter().chain([&&[DO, MARK][..]]) {
        all.push(IAC);
        all.extend(*command);
    }
    link.give(&all)?;
    let mut heard = Vec::new();
    while !heard.ends_with(&[IAC, WONT, MARK]) {
        heard.extend(link.take(1)?);
    }
    for command in heard.split(|b| *b == IAC).filter(|own| !own.is_empty()) {
        link.note(command.escape_ascii().to_string());
    }
    Ok(())
}
/// Ask for a parameter.
fn send(option: u8) -> Vec<u8> {
    vec![SB, option, 1, IAC, SE]
}

pub(super) fn telnet(link: &mut Link, id: &str) -> io::Result<()> {
    if redirected(link, id, "telnet://127.0.0.1:29481/")? {
        return Ok(());
    }
    let ask = [[DO, 24], [DO, 31], [DO, 35], [DO, 39]];
    let ask: Vec<&[u8]> = ask.iter().map(|own| &own[..]).collect();
    let rest = id.split_once('-').map_or("", |(_, rest)| rest);
    match rest {
        "proxy" => {
            while link.line()?.is_some_and(|line| !line.is_empty()) {}
            link.say("HTTP/1.1 200 Go on\r\n\r\n")?;
        }
        // In one piece, which the trace shows.
        "text" | "trace" => return link.give(b"a\r\0b\r\nc\0\xff\xf1d\xff\xffe\r\n"),
        // The line has one byte that goes out twice.
        "input" | "upload" | "upload-input" => drop(link.line()?),
        "options" => {
            settle(link, &ask)?;
            settle(link, &[24, 35, 39].map(send).each_ref().map(|own| &own[..]))?;
        }
        "defaults" => settle(link, &ask)?,
        "changes" => {
            let first: [&[u8]; 6] = [
                &[WILL, 1],
                &[WILL, 1],
                &[WILL, 3],
                &[DO, 1],
                &[WILL, 200],
                &[WONT, 5],
            ];
            settle(link, &first)?;
            let more: [&[u8]; 5] = [&[WONT, 1], &[WONT, 1], &[DONT, 0], &[DO, 0], &[WONT, 0]];
            settle(link, &more)?;
        }
        "binary" => settle(link, &[&[DO, 0], &[WILL, 0]])?,
        "cut-parameter" => {
            settle(link, &[&[DO, 24], &[SB, 24, 1, IAC, NOP], &[SB, IAC, SE]])?;
        }
        "wait" => {
            link.say("wait\n")?;
            return link.line().map(drop);
        }
        _ if has(id, "wrong") => return link.line().map(drop),
        _ => {}
    }
    let told = link.told().join("\n");
    link.say(&(told + "\nbye\n"))?;
    match rest {
        "upload" | "defaults" | "binary" | "cut-parameter" => link.reset(),
        _ => Ok(()),
    }
}
