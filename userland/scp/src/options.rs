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
/// What the command line says.
pub struct Plan {
    pub reach: Reach,
    pub how: How,
    pub tuning: Tuning,
    pub quiet: bool,
    pub sources: Vec<Place>,
    pub target: Place,
}
const USAGE: &str = "\
usage: scp [-346ABCpqrsTv] [-c cipher] [-D sftp_server_command] [-F ssh_config]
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
pub fn read(words: &[Vec<u8>]) -> Result<Plan, u8> {
    let (given, rest) =
        letters::read(words, b"346ABCOpqRrsTvtf", b"cDFiJloPSX").ok_or_else(usage)?;
    let mut reach = Reach::default();
    let mut how = How {
        trims: true,
        follows: true,
        ..How::default()
    };
    let mut tuning = Tuning::default();
    let mut quiet = false;
    for one in &given {
        let value = one.value;
        match one.letter {
            letter @ (b'4' | b'6' | b'A' | b'C' | b'v') => reach.word(&[b'-', letter]),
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
            // What they ask for is always so.
            b'3' | b's' | b'T' => {}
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
            b'D' => reach.direct = Some(value.to_vec()),
            b'R' => {
                say("-R is not supported: a copy between two other computers goes by way of this one");
                return Err(WRONG);
            }
            letter @ (b'O' | b't' | b'f') => {
                let letter = char::from(letter);
                say(&format!(
                    "-{letter} is not supported: it is for the old protocol, and scp speaks SFTP"
                ));
                return Err(WRONG);
            }
            _ => return Err(usage()),
        }
    }
    let (target, sources) = match words[rest..].split_last() {
        Some((target, sources)) if !sources.is_empty() => (target, sources),
        _ => return Err(usage()),
    };
    Ok(Plan {
        reach,
        how,
        tuning,
        quiet,
        sources: sources
            .iter()
            .map(|word| place(word))
            .collect::<Result<_, _>>()?,
        target: place(target)?,
    })
}
