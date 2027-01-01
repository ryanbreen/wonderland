//! The options of the command line.
use bu_sftp::{
    address::Address,
    copy::How,
    reach::Reach,
    say, shown,
    tuning::{Tuning, WRONG},
};
use bu_ssh::{config::port_number, letters, log};

/// A source or the target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Here(Vec<u8>),
    There(Address),
}
/// What this program is for.
pub enum Work {
    Copy(Box<Plan>),
    /// To be the other end of a scp that started this one.
    Far(Far),
}
pub struct Far {
    /// Whether it receives files, and does not send them.
    pub takes: bool,
    pub how: How,
    /// The target has to be a folder.
    pub folder: bool,
    pub paths: Vec<Vec<u8>>,
}
/// What the command line of a user says.
pub struct Plan {
    /// Speak the older protocol.
    pub old: bool,
    /// Whether to check the names that a server gives in it.
    pub checks: bool,
    /// The target has to be a folder.
    pub folder: bool,
    /// Have one server copy to the other.
    pub across: bool,
    /// Have the other scp say more, too.
    pub talks: bool,
    pub reach: Reach,
    pub how: How,
    pub tuning: Tuning,
    pub quiet: bool,
    pub sources: Vec<Place>,
    pub target: Place,
}
const USAGE: &str = "\
usage: scp [-346ABCOpqRrsTv] [-c cipher] [-D sftp_server_path] [-F ssh_config]
           [-i identity_file] [-J destination] [-l limit] [-o ssh_option]
           [-P port] [-S program] [-X sftp_option] source ... target";
fn usage() -> u8 {
    log::plain(USAGE);
    1
}
fn place(word: &[u8]) -> Result<Place, u8> {
    match Address::url(word, "scp") {
        Some(Some(there)) => Ok(Place::There(there)),
        Some(None) => {
            say(&format!("Invalid address \"{}\"", shown(word)));
            Err(WRONG)
        }
        None => Ok(match Address::read(word) {
            Some(there) => Place::There(there),
            None => Place::Here(word.to_vec()),
        }),
    }
}
/// Take the words of the command line. An error is a status, and has been told.
pub fn read(words: &[Vec<u8>]) -> Result<Work, u8> {
    let (given, rest) =
        letters::read_as("scp: ", words, b"346ABCOpqRrsTvtfd", b"cDFiJloPSX").ok_or_else(usage)?;
    let mut reach = Reach::default();
    let mut how = How {
        follows: true,
        ..How::default()
    };
    let mut tuning = Tuning::default();
    let mut quiet = false;
    let (mut takes, mut old, mut checks) = (None, false, true);
    let (mut folder, mut across, mut talks) = (false, false, false);
    for one in &given {
        let value = one.value;
        match one.letter {
            letter @ (b'4' | b'6' | b'A' | b'C' | b'v') => {
                talks |= letter == b'v';
                reach.word(&[b'-', letter]);
            }
            letter @ (b'c' | b'F' | b'i' | b'J' | b'o') => {
                reach.word(&[b'-', letter]);
                reach.word(value);
            }
            b'B' => reach.word(b"-oBatchMode=yes"),
            b'p' => how.keeps = true,
            b'r' => how.recurses = true,
            b'q' => {
                quiet = true;
                reach.word(b"-q");
            }
            b'O' => old = true,
            b's' => old = false,
            b'T' => checks = false,
            b'd' => folder = true,
            b'R' => across = true,
            b'3' => across = false,
            b'f' => takes = Some(false),
            b't' => takes = Some(true),
            b'X' => tuning.named(value)?,
            b'l' if tuning.limit(value) => {}
            b'P' => match port_number(value) {
                Some(port) => reach.port = Some(port),
                None => {
                    say(&format!("bad port \"{}\"", shown(value)));
                    return Err(WRONG);
                }
            },
            b'S' => reach.program = Some(bu_sys::os_str(value).to_owned()),
            // The path of a program, without arguments.
            b'D' => reach.direct = Some(vec![value.to_vec()]),
            _ => return Err(usage()),
        }
    }
    let paths = &words[rest..];
    if let Some(takes) = takes {
        let paths = paths.to_vec();
        return Ok(Work::Far(Far {
            takes,
            how,
            folder,
            paths,
        }));
    }
    let (target, sources) = match paths.split_last() {
        Some((target, sources)) if !sources.is_empty() => (target, sources),
        _ => return Err(usage()),
    };
    Ok(Work::Copy(Box::new(Plan {
        old,
        checks,
        folder,
        across,
        talks,
        reach,
        how,
        tuning,
        quiet,
        sources: sources
            .iter()
            .map(|word| place(word))
            .collect::<Result<_, _>>()?,
        target: place(target)?,
    })))
}
