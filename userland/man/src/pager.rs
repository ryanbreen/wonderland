use std::{
    env,
    ffi::{OsStr, OsString},
    io,
    os::unix::ffi::{OsStrExt, OsStringExt},
    process::Command,
};

/// Mark the characters that less(1) gives a meaning in a prompt. A dollar sign
/// ends the prompt in LESS, with or without a backslash, and what follows it
/// would be options, which can run a command. So it becomes a question mark:
/// the title can be the name of a file that someone else made.
fn escaped(title: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for &b in bu_quote::shown(title, true).iter() {
        let b = if b == b'$' { b'?' } else { b };
        if matches!(b, b'?' | b':' | b'.' | b'%' | b'\\') {
            out.push(b'\\');
        }
        out.push(b);
    }
    out
}

const PROMPT: &str = " Manual page $MAN_PN ?ltline %lt?L/%L.:byte %bB?s/%s..?e \
                      (END):?pB %pB\\%.. (press h for help or q to quit)";

/// The options for less(1): -r, else MANLESS or man(1)'s prompt, with
/// `$MAN_PN` replaced by the page's name, and then the user's own LESS.
pub fn less(title: &OsStr, prompt: Option<&OsStr>) -> OsString {
    let own = env::var_os("MANLESS").filter(|v| !v.is_empty());
    let prompt = prompt.or(own.as_deref()).unwrap_or(OsStr::new(PROMPT));
    let yours = env::var_os("LESS").unwrap_or_default();
    let mut text = Vec::new();
    let mut rest = prompt.as_bytes();
    let name = b"$MAN_PN";
    while let Some(at) = rest.windows(name.len()).position(|w| w == name) {
        text.extend_from_slice(&rest[..at]);
        text.extend(escaped(title.as_bytes()));
        rest = &rest[at + name.len()..];
    }
    text.extend_from_slice(rest);
    OsString::from_vec(
        [
            b"-ix8RmPm",
            &text[..],
            b"$PM",
            &text,
            b"$",
            yours.as_bytes(),
        ]
        .concat(),
    )
}

/// Give `data` to the pager: `-P`, else MANPAGER or PAGER, else less.
pub fn display(
    data: &[u8],
    own: Option<&OsStr>,
    title: &OsStr,
    options: &OsStr,
    charset: &str,
) -> io::Result<()> {
    let pager = own.map(OsStr::to_owned).or_else(|| {
        ["MANPAGER", "PAGER"]
            .iter()
            .filter_map(env::var_os)
            .find(|s| !s.is_empty())
    });
    let mut cmd = bu_page::command(pager.as_deref().unwrap_or(OsStr::new("less")))?;
    cmd.env("MAN_PN", OsStr::from_bytes(&escaped(title.as_bytes())))
        .env("MAN_ORIG_LESS", env::var_os("LESS").unwrap_or_default())
        .env("LESS", options);
    if env::var_os("LESSCHARSET").is_none() {
        cmd.env("LESSCHARSET", charset);
    }
    bu_page::feed(cmd, pager.is_none(), |out| out.write_all(data))
}

/// Show the formatter's output in a window.
pub fn window(data: &[u8], title: &OsStr) -> io::Result<()> {
    let mut icon = OsString::from("*iconName:");
    icon.push(title);
    let mut cmd = Command::new("gxditview");
    cmd.arg("-title").arg(title).arg("-xrm").arg(icon).arg("-");
    bu_page::feed(cmd, false, |out| out.write_all(data)).map_err(|e| {
        io::Error::other(format!("cannot run gxditview: {}", bu_diag::file_error(&e)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dollar sign would end the prompt and start options, of which
    /// --lesskey-content can run a command.
    #[test]
    fn a_title_stays_in_the_prompt() {
        let title = b"x$ --lesskey-content=#env;LESSOPEN=|-sh<y #%s$ -Pm\x1b[2J\n.1";
        let safe = br"x\? --lesskey-content=#env;LESSOPEN=|-sh<y #\%s\? -Pm\\033[2J\\n\.1";
        assert_eq!(escaped(title), safe);
    }
}
