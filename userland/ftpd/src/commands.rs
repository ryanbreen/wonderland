//! The commands of RFC 959, RFC 1639, RFC 2228, RFC 2389, RFC 2428, and
//! RFC 3659 that the server knows, and what HELP says of each.

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Takes {
    Nothing,
    Text,
    /// Text that can be left out.
    Maybe,
}
use Takes::{Maybe, Nothing, Text};

pub(crate) struct Entry {
    pub name: &'static str,
    pub takes: Takes,
    /// Whether the server does it. HELP marks the others.
    pub done: bool,
    pub help: &'static str,
    /// Whether it works before a login.
    pub early: bool,
}

const fn done(name: &'static str, takes: Takes, help: &'static str) -> Entry {
    Entry {
        name,
        takes,
        done: true,
        help,
        early: false,
    }
}
const fn early(name: &'static str, takes: Takes, help: &'static str) -> Entry {
    Entry {
        early: true,
        ..done(name, takes, help)
    }
}
const fn missing(name: &'static str, help: &'static str) -> Entry {
    Entry {
        done: false,
        ..early(name, Maybe, help)
    }
}

/// In the order in which HELP shows them, from the top of each column down.
pub(crate) const COMMANDS: &[Entry] = &[
    early("USER", Text, "<sp> username"),
    early("PASS", Text, "<sp> password"),
    missing("ACCT", "(specify account)"),
    done("CWD", Maybe, "[ <sp> directory-name ]"),
    done("CDUP", Nothing, "(change to parent directory)"),
    missing("SMNT", "(structure mount)"),
    missing("REIN", "(reinitialize server state)"),
    early("QUIT", Nothing, "(terminate service)"),
    done("PORT", Text, "<sp> h1,h2,h3,h4,p1,p2"),
    done("PASV", Nothing, "(set server in passive mode)"),
    early("TYPE", Text, "<sp> [ A | I | L <sp> 8 ]"),
    early("STRU", Text, "<sp> F (specify file structure)"),
    early("MODE", Text, "<sp> S (specify transfer mode)"),
    done("RETR", Text, "<sp> file-name"),
    done("STOR", Text, "<sp> file-name"),
    done("STOU", Text, "<sp> file-name"),
    done("APPE", Text, "<sp> file-name"),
    early("ALLO", Text, "<sp> size (allocate storage; does nothing)"),
    early("REST", Text, "<sp> offset (restart command)"),
    done("RNFR", Text, "<sp> file-name"),
    done("RNTO", Text, "<sp> file-name"),
    early("ABOR", Nothing, "(abort operation)"),
    done("DELE", Text, "<sp> file-name"),
    done("RMD", Text, "<sp> path-name"),
    done("MKD", Text, "<sp> path-name"),
    done("PWD", Nothing, "(return current directory)"),
    done("LIST", Maybe, "[ <sp> path-name ]"),
    done("NLST", Maybe, "[ <sp> path-name ]"),
    done("SITE", Text, "<sp> site-command [ <sp> arguments ]"),
    early("SYST", Nothing, "(get type of operating system)"),
    early("STAT", Maybe, "[ <sp> path-name ]"),
    early("HELP", Maybe, "[ <sp> <string> ]"),
    early("NOOP", Nothing, "(do nothing)"),
    done("XMKD", Text, "<sp> path-name"),
    done("XRMD", Text, "<sp> path-name"),
    done("XPWD", Nothing, "(return current directory)"),
    done("XCUP", Nothing, "(change to parent directory)"),
    done("XCWD", Maybe, "[ <sp> directory-name ]"),
    early("FEAT", Nothing, "(display command extensions)"),
    done("OPTS", Text, "<sp> cmd-name [ <sp> options ]"),
    done("SIZE", Text, "<sp> path-name"),
    done("MDTM", Text, "<sp> path-name"),
    missing("MLFL", "(mail file)"),
    missing("MAIL", "(mail to user)"),
    missing("MSND", "(mail send to terminal)"),
    missing("MSOM", "(mail send to terminal or mailbox)"),
    missing("MSAM", "(mail send to terminal and mailbox)"),
    missing("MRSQ", "(mail recipient scheme question)"),
    missing("MRCP", "(mail recipient)"),
    done("EPRT", Text, "<sp> <d> proto <d> addr <d> port <d>"),
    done("EPSV", Maybe, "[ <sp> af | ALL ]"),
    done("LPRT", Text, "<sp> af,hal,h1..hn,2,p1,p2"),
    done("LPSV", Nothing, "(set server in long passive mode)"),
    missing("ADAT", "<sp> security-data"),
    missing("AUTH", "<sp> mechanism"),
    missing("CCC", "(clear command channel)"),
    missing("CONF", "<sp> confidential-msg"),
    missing("ENC", "<sp> private-message"),
    missing("MIC", "<sp> safe-message"),
    missing("PBSZ", "<sp> buf-size"),
    missing("PROT", "<sp> char"),
    done("MLST", Maybe, "[ <sp> path-name ]"),
    done("MLSD", Maybe, "[ <sp> path-name ]"),
];

pub(crate) const SITE: &[Entry] = &[
    done("CHMOD", Text, "<sp> mode <sp> file-name"),
    early("HELP", Maybe, "[ <sp> <string> ]"),
    done("IDLE", Maybe, "[ <sp> maximum-idle-time ]"),
    done("UMASK", Maybe, "[ <sp> umask ]"),
];

pub(crate) fn find(table: &'static [Entry], name: &[u8]) -> Option<&'static Entry> {
    table
        .iter()
        .find(|entry| name.eq_ignore_ascii_case(entry.name.as_bytes()))
}

/// The reply to HELP or SITE HELP.
pub(crate) fn help(table: &'static [Entry], of: &str, name: Option<&[u8]>) -> Vec<u8> {
    let Some(name) = name.filter(|name| !name.is_empty()) else {
        const ROWS: usize = 7;
        let rows = if table.len() > ROWS { ROWS } else { 1 };
        let mut text =
            format!("214- The following {of}commands are recognized (* =>'s unimplemented).\r\n");
        for row in 0..rows {
            let cells = table.iter().skip(row).step_by(rows).map(|entry| {
                let mark = if entry.done { "" } else { "*" };
                format!("{:<8}", format!("{}{mark}", entry.name))
            });
            text.push_str(&format!("   {}\r\n", cells.collect::<String>().trim_end()));
        }
        return [text.as_bytes(), b"214 End of help.\r\n"].concat();
    };
    match find(table, name) {
        None => [
            b"502 Unknown command ".as_slice(),
            &name.to_ascii_uppercase(),
            b".\r\n",
        ]
        .concat(),
        Some(entry) if entry.done => {
            format!("214 Syntax: {of}{} {}\r\n", entry.name, entry.help).into_bytes()
        }
        Some(entry) => {
            format!("214 {:<8}\t{}; unimplemented.\r\n", entry.name, entry.help).into_bytes()
        }
    }
}
