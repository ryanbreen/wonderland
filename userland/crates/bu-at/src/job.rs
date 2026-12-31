//! The text of a job: a head that tells whose it is, the caller's surroundings as commands of
//! the shell, and the caller's own commands.
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
    path::Path,
};

/// Whether a job that said nothing gets a message (`Always`), and whether one that did does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mail {
    Output,
    Always,
    Never,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    pub uid: u32,
    pub gid: u32,
    /// The account that the output goes to.
    pub to: Vec<u8>,
    pub mail: Mail,
    /// The name of the owner's account. A number alone can belong to somebody else later. It is
    /// empty in a job of another at(1), whose head has only the number.
    pub account: Vec<u8>,
}
/// The variables that belong to the caller's terminal or shell, and are not kept (at(1)).
const LEFT_OUT: [&[u8]; 8] = [b"BASH_VERSINFO", b"DISPLAY", b"EUID", b"GROUPS", b"SHELLOPTS", b"TERM", b"UID", b"_"];
fn is_kept(name: &[u8]) -> bool {
    let is_name = name.first().is_some_and(|c| !c.is_ascii_digit())
        && name.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_');
    // A program that starts with a right of its own does not pass on what the loader reads.
    is_name && !LEFT_OUT.contains(&name) && !name.starts_with(b"LD_")
}
/// A word of the shell that stands for these bytes.
fn quote(text: &[u8], out: &mut Vec<u8>) {
    for &c in text {
        match c {
            b'\n' => out.extend_from_slice(b"\"\n\""),
            c if c.is_ascii_alphanumeric() || !c.is_ascii() || b"/:.,-_+=@%".contains(&c) => out.push(c),
            c => out.extend_from_slice(&[b'\\', c]),
        }
    }
}
impl Head {
    pub fn text(
        &self,
        umask: u32,
        variables: impl Iterator<Item = (OsString, OsString)>,
        folder: &Path,
        commands: &[u8],
    ) -> Vec<u8> {
        let mail = match self.mail {
            Mail::Output => 0,
            Mail::Always => 1,
            Mail::Never => -1,
        };
        let mut out = format!("#!/bin/sh\n# atrun uid={} gid={}\n# mail ", self.uid, self.gid).into_bytes();
        out.extend_from_slice(&self.to);
        out.extend_from_slice(format!(" {mail}\n# account ").as_bytes());
        out.extend_from_slice(&self.account);
        out.extend_from_slice(format!("\numask {umask:o}\n").as_bytes());
        for (name, value) in variables {
            let name = name.as_bytes();
            if is_kept(name) {
                out.extend_from_slice(name);
                out.push(b'=');
                quote(value.as_bytes(), &mut out);
                out.extend_from_slice(b"; export ");
                out.extend_from_slice(name);
                out.push(b'\n');
            }
        }
        out.extend_from_slice(b"cd ");
        quote(folder.as_os_str().as_bytes(), &mut out);
        out.extend_from_slice(b" || {\n\t echo 'Execution directory inaccessible' >&2\n\t exit 1\n}\n");
        out.extend_from_slice(commands);
        out.push(b'\n');
        out
    }
    pub fn parse(text: &[u8]) -> Option<Self> {
        let mut lines = text.split(|c| *c == b'\n');
        let mut line = || lines.next().and_then(|line| std::str::from_utf8(line).ok());
        if line()? != "#!/bin/sh" {
            return None;
        }
        let (uid, gid) = line()?.strip_prefix("# atrun uid=")?.split_once(" gid=")?;
        let (to, mail) = line()?.strip_prefix("# mail ")?.rsplit_once(' ')?;
        let mail = match mail {
            "0" => Mail::Output,
            "1" => Mail::Always,
            "-1" => Mail::Never,
            _ => return None,
        };
        let account = line().and_then(|line| line.strip_prefix("# account ")).unwrap_or_default();
        Some(Self { uid: uid.parse().ok()?, gid: gid.parse().ok()?, to: to.into(), mail, account: account.into() })
    }
}
/// Whether an account's name can go on sendmail's command line and into a line of the message.
pub fn is_address(name: &OsStr) -> bool {
    let name = name.as_bytes();
    name.first().is_some_and(|c| *c != b'-') && name.iter().all(|c| c.is_ascii_graphic() || !c.is_ascii())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_job_as_debian_writes_it() {
        let head = Head { uid: 1000, gid: 1000, to: b"ann".into(), mail: Mail::Output, account: b"ann".into() };
        let variables = [
            ("HOME", "/home/ann"),
            ("PATH", "/usr/bin:/bin"),
            ("LC_ALL", "C.UTF-8"),
            ("ODD", "a b\"c$d`e'f"),
            ("TERM", "x"),
            ("NL", "one\ntwo"),
            ("BASH_FUNC_x%%", "() { :; }"),
            ("1BAD", "x"),
            ("LD_PRELOAD", "x.so"),
            ("H", "~"),
        ];
        let variables = variables.map(|(name, value)| (name.into(), value.into()));
        let text = head.text(0o22, variables.into_iter(), Path::new("/home/ann"), b"echo body\n");
        // at -c at 3.2.5 printed this, but for the account and the last variable.
        let expected = "#!/bin/sh\n# atrun uid=1000 gid=1000\n# mail ann 0\n# account ann\numask 22\n\
            HOME=/home/ann; export HOME\nPATH=/usr/bin:/bin; export PATH\nLC_ALL=C.UTF-8; export LC_ALL\n\
            ODD=a\\ b\\\"c\\$d\\`e\\'f; export ODD\nNL=one\"\n\"two; export NL\nH=\\~; export H\n\
            cd /home/ann || {\n\t echo 'Execution directory inaccessible' >&2\n\t exit 1\n}\necho body\n\n";
        assert_eq!(String::from_utf8(text.clone()).unwrap(), expected);
        assert_eq!(Head::parse(&text), Some(head.clone()));
        let theirs = expected.replace("# account ann\n", "");
        assert_eq!(Head::parse(theirs.as_bytes()), Some(Head { account: Vec::new(), ..head }));
        assert_eq!(Head::parse(b"#!/bin/sh\n# atrun uid=1 gid=x\n# mail ann 0\n"), None);
        assert_eq!(Head::parse(b"echo\n"), None);
    }
    #[test]
    fn addresses() {
        assert!(is_address("ann".as_ref()) && is_address("_x".as_ref()));
        assert!(!["", "-bs", "a b", "a\nBcc: b"].iter().any(|name| is_address(name.as_ref())));
    }
}
