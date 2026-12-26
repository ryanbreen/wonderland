//! What a session runs, and what is in its environment.
use crate::keywords::INTERNAL_SFTP;

#[derive(Debug, PartialEq)]
pub enum Program {
    Shell,
    Command(Vec<u8>),
    /// The built-in SFTP server, by this command of the configuration.
    Sftp(Vec<u8>),
    /// Only SFTP is allowed, and the client asked for something else.
    SftpOnly,
}
/// What to run when a client asks for ASKED, and the value of
/// SSH_ORIGINAL_COMMAND when ForceCommand puts its command in the place.
pub fn program(forced: Option<&[u8]>, asked: Program) -> (Program, Option<Vec<u8>>) {
    let Some(forced) = forced else {
        return (asked, None);
    };
    let words = bu_ssh::config::words(forced).unwrap_or_default();
    if words.first().is_some_and(|word| word == INTERNAL_SFTP) {
        let program = match asked {
            Program::Sftp(_) => Program::Sftp(forced.to_vec()),
            _ => Program::SftpOnly,
        };
        return (program, None);
    }
    let original = match asked {
        Program::Command(command) | Program::Sftp(command) => Some(command),
        Program::Shell | Program::SftpOnly => None,
    };
    (Program::Command(forced.to_vec()), original)
}

/// Put NAME=VALUE into an environment, in the place of an older value.
pub fn put(environment: &mut Vec<Vec<u8>>, entry: Vec<u8>) {
    let name = entry.split_inclusive(|b| *b == b'=').next();
    let name = name.unwrap_or_default().to_vec();
    match environment.iter_mut().find(|old| old.starts_with(&name)) {
        Some(old) => *old = entry,
        None => environment.push(entry),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_forced_command_takes_the_place_of_what_the_client_asked() {
        let command = |text: &str| Program::Command(text.as_bytes().to_vec());
        let sftp = |text: &str| Program::Sftp(text.as_bytes().to_vec());
        let run = |forced: &str, asked| program(Some(forced.as_bytes()), asked);
        assert_eq!(program(None, command("ls")), (command("ls"), None));
        assert_eq!(run("x y", Program::Shell), (command("x y"), None));
        assert_eq!(
            run("x", command("ls -l")),
            (command("x"), Some(b"ls -l".to_vec()))
        );
        assert_eq!(
            run("x", sftp("internal-sftp")),
            (command("x"), Some(b"internal-sftp".to_vec()))
        );
        let own = "internal-sftp -l INFO";
        assert_eq!(run(own, sftp("internal-sftp")).0, sftp(own));
        assert_eq!(run("internal-sftp", command("ls")).0, Program::SftpOnly);
        assert_eq!(run("internal-sftp", Program::Shell).0, Program::SftpOnly);
    }

    #[test]
    fn a_variable_has_one_value() {
        let mut environment = vec![b"HOME=/a".to_vec(), b"HOMER=1".to_vec()];
        put(&mut environment, b"HOMER=2".to_vec());
        put(&mut environment, b"HOME=/b=c".to_vec());
        put(&mut environment, b"NEW=".to_vec());
        assert_eq!(environment, [&b"HOME=/b=c"[..], b"HOMER=2", b"NEW="]);
    }
}
