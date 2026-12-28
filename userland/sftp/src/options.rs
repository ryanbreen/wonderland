//! The options of the command line.
use bu_sftp::{address::Address, copy::How, reach::Reach, say, tuning::Tuning};
use bu_ssh::{config::port_number, letters, log};

/// What the command line says.
pub struct Plan {
    pub reach: Reach,
    pub to: Address,
    /// Where a file goes to that the address names.
    pub local: Option<Vec<u8>>,
    pub how: How,
    /// The file of commands.
    pub batch: Option<Vec<u8>>,
    pub quiet: bool,
    pub tuning: Tuning,
}
const USAGE: &str = "\
usage: sftp [-46AaCfNpqrv] [-B buffer_size] [-b batchfile] [-c cipher]
          [-D sftp_server_command] [-F ssh_config] [-i identity_file]
          [-J destination] [-l limit] [-o ssh_option] [-P port]
          [-R num_requests] [-S program] [-s subsystem | sftp_server]
          [-X sftp_option] destination";
fn usage() -> u8 {
    log::plain(USAGE);
    1
}
/// Take the words of the command line. An error is a status, and has been told.
pub fn read(words: &[Vec<u8>]) -> Result<Plan, u8> {
    let (given, rest) =
        letters::read(words, b"1246AaCfhNpqrv", b"BbcDFiJloPRSsX").ok_or_else(usage)?;
    let mut reach = Reach::default();
    let mut how = How {
        cuts: true,
        ..How::default()
    };
    let (mut batch, mut quiet, mut talks) = (None, false, false);
    let mut tuning = Tuning::default();
    for one in &given {
        let value = one.value;
        match one.letter {
            b'2' => {}
            b'1' => {
                say("SSH has one version now, which needs no option");
                return Err(255);
            }
            letter @ (b'4' | b'6' | b'A' | b'C' | b'v') => reach.word(&[b'-', letter]),
            letter @ (b'c' | b'F' | b'i' | b'J' | b'o') => {
                reach.word(&[b'-', letter]);
                reach.word(value);
            }
            b'a' => how.resumes = true,
            b'f' => how.syncs = true,
            b'p' => how.keeps = true,
            b'r' => how.recurses = true,
            b'q' => {
                quiet = true;
                reach.word(b"-q");
            }
            b'N' => talks = true,
            b'b' => {
                if batch.is_some() {
                    say("Batch file already specified.");
                    return Err(255);
                }
                // Nobody is there to answer a question.
                reach.word(b"-oBatchMode=yes");
                (batch, quiet) = (Some(value.to_vec()), true);
            }
            b'B' => tuning.piece(value)?,
            b'R' => tuning.ahead(value)?,
            b'X' => tuning.named(value)?,
            b'l' if tuning.limit(value) => {}
            b'P' => match port_number(value) {
                Some(port) => reach.port = Some(port),
                None => {
                    say(&format!("Bad port \"{}\"", bu_sftp::shown(value)));
                    return Err(255);
                }
            },
            b'S' => reach.program = Some(bu_sys::os_str(value).to_owned()),
            b's' => reach.server = Some(value.to_vec()),
            b'D' => reach.direct = Some(value.to_vec()),
            _ => return Err(usage()),
        }
    }
    let mut rest = words[rest..].iter();
    let to = match (rest.next(), &reach.direct) {
        // The server of -D has no address.
        (None, Some(_)) => Address::default(),
        (None, None) => return Err(usage()),
        (Some(word), _) => match Address::url(word, "sftp") {
            Some(Some(to)) => to,
            None => Address::read(word).unwrap_or_else(|| Address::host(word)),
            Some(None) => {
                say(&format!("Invalid address \"{}\"", bu_sftp::shown(word)));
                return Err(255);
            }
        },
    };
    if to.host.is_empty() && reach.direct.is_none() {
        say("Missing hostname");
        return Err(usage());
    }
    let to = Address {
        path: to.path.filter(|path| !path.is_empty()),
        ..to
    };
    let local = rest.next().cloned();
    if rest.next().is_some() {
        return Err(usage());
    }
    Ok(Plan {
        reach,
        to,
        local,
        how,
        batch,
        quiet: quiet && !talks,
        tuning,
    })
}
