//! The commands: how many words each of them takes, and what it needs.

/// `-Q` prints what it says.
pub const ASKED: u8 = 1;
/// It needs a display, or a window.
pub const DISPLAY: u8 = 2;
pub const WINDOW: u8 = 4;

/// The digits are the numbers of words that a command can have, and `+` is for any more than the last one.
#[rustfmt::skip]
pub const COMMANDS: &[(&str, &str, u8)] = &[
    ("acladd", "1234", 0), ("aclchg", "23", 0), ("acldel", "1", 0), ("aclgrp", "12", 0), ("aclumask", "1+", 0), ("activity", "1", 0),
    ("addacl", "1234", 0), ("allpartial", "1", 0), ("altscreen", "01", 0), ("at", "2+", 0), ("attrcolor", "12", 0), ("autodetach", "1", 0),
    ("autonuke", "01", DISPLAY), ("backtick", "1+", 0), ("bce", "01", WINDOW), ("bell_msg", "01", 0), ("bind", "1+", 0), ("bindkey", "0+", 0),
    ("blanker", "0", DISPLAY), ("blankerprg", "0+", 0), ("break", "01", WINDOW), ("breaktype", "01", 0), ("bufferfile", "01", 0),
    ("bumpleft", "0", WINDOW), ("bumpright", "0", WINDOW), ("c1", "01", WINDOW), ("caption", "12", 0), ("chacl", "23", 0), ("charset", "1", WINDOW),
    ("chdir", "01", 0), ("cjkwidth", "01", 0), ("clear", "0", WINDOW), ("collapse", "0", 0), ("colon", "01", DISPLAY), ("command", "02", DISPLAY),
    ("compacthist", "01", 0), ("console", "01", WINDOW), ("copy", "0", DISPLAY | WINDOW), ("crlf", "01", 0), ("debug", "01", 0),
    ("defautonuke", "1", 0), ("defbce", "1", 0), ("defbreaktype", "01", 0), ("defc1", "1", 0), ("defcharset", "01", 0), ("defdynamictitle", "1", 0),
    ("defencoding", "1", 0), ("defescape", "1", 0), ("defflow", "12", 0), ("defgr", "1", 0), ("defhstatus", "01", 0), ("defkanji", "1", 0),
    ("deflog", "1", 0), ("defmode", "1", 0), ("defmonitor", "1", 0), ("defmousetrack", "1", 0), ("defnonblock", "1", 0), ("defobuflimit", "1", 0),
    ("defscrollback", "1", 0), ("defshell", "1", 0), ("defsilence", "1", 0), ("defslowpaste", "1", 0), ("defutf8", "1", 0), ("defwrap", "1", 0),
    ("defwritelock", "1", 0), ("detach", "01", DISPLAY), ("digraph", "012", DISPLAY), ("dinfo", "0", DISPLAY), ("displays", "0", DISPLAY),
    ("dumptermcap", "0", WINDOW), ("dynamictitle", "1", WINDOW), ("echo", "12", ASKED), ("encoding", "12", WINDOW), ("escape", "1", 0), ("eval", "1+", 0),
    ("exec", "0+", WINDOW), ("fit", "0", DISPLAY | WINDOW), ("flow", "01", WINDOW), ("focus", "01", DISPLAY), ("focusminsize", "02", 0), ("gr", "01", WINDOW),
    ("group", "01", WINDOW), ("hardcopy", "012", WINDOW), ("hardcopy_append", "1", 0), ("hardcopydir", "01", 0), ("hardstatus", "012", 0),
    ("height", "0123", WINDOW), ("help", "02", DISPLAY), ("history", "0", DISPLAY | WINDOW), ("hstatus", "1", WINDOW), ("idle", "0+", 0), ("ignorecase", "01", 0),
    ("info", "0", WINDOW | ASKED), ("kanji", "12", WINDOW), ("kill", "0", WINDOW), ("lastmsg", "0", DISPLAY | ASKED), ("layout", "1+", 0), ("license", "0", DISPLAY),
    ("lockscreen", "0", DISPLAY), ("log", "01", WINDOW), ("logfile", "012", 0), ("logtstamp", "012", 0), ("mapdefault", "0", DISPLAY), ("mapnotnext", "0", DISPLAY),
    ("maptimeout", "01", 0), ("markkeys", "1", 0), ("maxwin", "01", 0), ("meta", "0", WINDOW), ("monitor", "01", WINDOW), ("mousetrack", "01", DISPLAY),
    ("msgminwait", "1", 0), ("msgwait", "1", 0), ("multiuser", "1", 0), ("nethack", "1", 0), ("next", "0", 0), ("nonblock", "01", DISPLAY), ("number", "01", WINDOW | ASKED),
    ("obuflimit", "01", DISPLAY), ("only", "0", DISPLAY), ("other", "0", 0), ("partial", "01", WINDOW), ("password", "01", 0), ("paste", "012", 0),
    ("pastefont", "01", 0), ("pow_break", "01", WINDOW), ("pow_detach", "0", DISPLAY), ("pow_detach_msg", "01", 0), ("prev", "0", 0), ("printcmd", "01", 0),
    ("process", "01", DISPLAY), ("quit", "0", 0), ("readbuf", "0123", 0), ("readreg", "0+", 0), ("redisplay", "0", DISPLAY), ("register", "24", 0),
    ("remove", "0", DISPLAY), ("removebuf", "0", 0), ("rendition", "23", 0), ("reset", "0", WINDOW), ("resize", "0+", DISPLAY), ("screen", "0+", 0),
    ("scrollback", "1", WINDOW), ("select", "01", ASKED), ("sessionname", "01", 0), ("setenv", "012", 0), ("setsid", "1", 0), ("shell", "1", 0), ("shelltitle", "1", 0),
    ("silence", "01", WINDOW), ("silencewait", "1", 0), ("sleep", "1", 0), ("slowpaste", "01", WINDOW), ("sorendition", "012", 0), ("sort", "0", 0),
    ("source", "1", 0), ("split", "01", DISPLAY), ("startup_message", "1", 0), ("stuff", "012", WINDOW), ("su", "0123", DISPLAY), ("suspend", "0", DISPLAY),
    ("term", "1", 0), ("termcap", "23", 0), ("termcapinfo", "23", 0), ("terminfo", "23", 0), ("time", "01", ASKED), ("title", "01", WINDOW | ASKED), ("umask", "1+", 0),
    ("unbindall", "0", 0), ("unsetenv", "1", 0), ("utf8", "012", WINDOW), ("vbell", "01", 0), ("vbell_msg", "01", 0), ("vbellwait", "1", 0), ("verbose", "01", 0),
    ("version", "0", 0), ("wall", "1", 0), ("width", "0123", WINDOW), ("windowlist", "012", DISPLAY), ("windows", "01", ASKED), ("wrap", "01", WINDOW), ("writebuf", "0123", 0),
    ("writelock", "01", WINDOW), ("xoff", "0", WINDOW), ("xon", "0", WINDOW), ("zmodem", "012", 0), ("zombie", "012", 0), ("zombie_timeout", "01", 0),
];

pub fn find(name: &str) -> Option<&'static (&'static str, &'static str, u8)> {
    COMMANDS
        .binary_search_by(|(known, ..)| (*known).cmp(name))
        .ok()
        .map(|at| &COMMANDS[at])
}

/// What is wrong with so many words, if anything is.
pub fn wrong_count(counts: &str, count: usize) -> Option<String> {
    let any = counts.strip_suffix('+');
    let fits = match any {
        Some(least) => count >= least.parse().unwrap_or(0),
        None => counts
            .bytes()
            .any(|digit| usize::from(digit - b'0') == count),
    };
    if fits {
        return None;
    }
    const NAMES: [&str; 5] = ["no", "one", "two", "three", "four"];
    let name = |digit: u8| NAMES[usize::from(digit - b'0').min(4)];
    let digits = any.unwrap_or(counts).as_bytes();
    Some(match (any, digits) {
        (Some(_), [least, ..]) => format!(
            "at least {} argument{} required",
            name(*least),
            if *least == b'1' { "" } else { "s" }
        ),
        (None, b"1" | b"01") => format!(
            "{} argument required",
            if digits.len() == 1 {
                "one"
            } else {
                "no or one"
            }
        ),
        (None, [first, last]) => format!("{} or {} arguments required", name(*first), name(*last)),
        (None, [rest @ .., last]) if !rest.is_empty() => {
            let rest: Vec<&str> = rest.iter().map(|&digit| name(digit)).collect();
            format!(
                "{} or {} argument{} required",
                rest.join(", "),
                name(*last),
                if rest.len() > 2 { "" } else { "s" }
            )
        }
        _ => format!(
            "{} arguments required",
            digits.first().map_or("no", |&digit| name(digit))
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_in_order() {
        assert!(COMMANDS.is_sorted_by(|a, b| a.0 < b.0));
    }

    #[test]
    fn counts() {
        for (counts, count, text) in [
            ("1", 2, "one argument required"),
            ("01", 2, "no or one argument required"),
            ("12", 0, "one or two arguments required"),
            ("1+", 0, "at least one argument required"),
            ("2+", 1, "at least two arguments required"),
            ("1234", 0, "one, two, three or four argument required"),
            ("0", 1, "no arguments required"),
            ("24", 3, "two or four arguments required"),
        ] {
            assert_eq!(wrong_count(counts, count).unwrap(), text);
        }
        assert_eq!((wrong_count("0+", 9), wrong_count("24", 4)), (None, None));
    }
}
