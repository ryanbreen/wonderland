//! The certificates of authorities that the user or the system trusts, which programs for S/MIME
//! ask for: trustlist.txt.
use crate::{
    ask::{Client, Question},
    limits::system,
    options::Settings,
    Agent, Result,
};
use bu_assuan::fault::{self, Fault, AGENT};
use bu_pgp::say::{hex, unhex};
use std::{fs, io::Write, path::PathBuf, sync::PoisonError};

/// A line of the list.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub print: Vec<u8>,
    /// `S` for S/MIME, `P` for OpenPGP, and `*` for both.
    pub letter: char,
    pub flags: Vec<String>,
    pub is_trusted: bool,
}
impl Entry {
    fn read(line: &str) -> Option<Self> {
        let line = line.trim();
        let (is_trusted, line) = match line.strip_prefix('!') {
            Some(own) => (false, own.trim_start()),
            None => (true, line),
        };
        let mut words = line.split_ascii_whitespace();
        let print = words.next()?.replace(':', "");
        let print = unhex(print.as_bytes()).filter(|own| [20, 32].contains(&own.len()))?;
        let letter = match words.next()? {
            "S" | "s" => 'S',
            "P" | "p" => 'P',
            "*" => '*',
            _ => return None,
        };
        Some(Self {
            print,
            letter,
            flags: words.map(str::to_owned).collect(),
            is_trusted,
        })
    }
}
fn own(agent: &Agent) -> PathBuf {
    agent.home.path.join("trustlist.txt")
}
/// The entries of a file, with those of the system's list where its line says so.
fn read(path: PathBuf, usual: Option<&PathBuf>, all: &mut Vec<Entry>) -> bool {
    let Ok(raw) = fs::read(&path) else {
        return false;
    };
    for line in String::from_utf8_lossy(&raw).lines() {
        match line.trim() {
            "include-default" => {
                if let Some(usual) = usual {
                    read(usual.clone(), None, all);
                }
            }
            line => all.extend(Entry::read(line).filter(|_| !line.starts_with('#'))),
        }
    }
    true
}

impl Agent {
    /// All entries. The first one for a certificate counts.
    pub fn trusted(&self, set: &Settings) -> Vec<Entry> {
        let name = set.text("sys-trustlist-name");
        let usual = system(name.unwrap_or("trustlist.txt".as_ref()));
        let mut all = Vec::new();
        if set.has("no-user-trustlist") || !read(own(self), Some(&usual), &mut all) {
            read(usual, None, &mut all);
        }
        all
    }
    /// Ask the user whether a certificate is to be trusted, and write that down.
    pub fn trust(&self, client: &mut Client, print: &[u8], letter: char, name: &str) -> Result<()> {
        let dotted: Vec<_> = print.iter().map(|b| format!("{b:02X}")).collect();
        let dotted = dotted.join(":");
        let about = format!(
            "Do you ultimately trust\n  \"{name}\"\nto correctly certify user certificates?"
        );
        let question = Question {
            about: &about,
            ok: "Yes",
            no: "No",
            ..Question::default()
        };
        self.agrees(client, &question)?;
        let about = format!(
            "Please verify that the certificate identified as:\n  \"{name}\"\nhas the \
             fingerprint:\n  {dotted}"
        );
        let question = Question {
            about: &about,
            ok: "Correct",
            no: "Wrong",
            ..Question::default()
        };
        self.agrees(client, &question)?;
        let _one = self.lists.lock().unwrap_or_else(PoisonError::into_inner);
        let is_new = !own(self).exists();
        let mut text = String::new();
        if is_new {
            text += "# The certificates that this user trusts, one in each line: the fingerprint, S for\n\
                     # S/MIME, and flags. A ! in front is for one that is not trusted.\ninclude-default\n";
        }
        let name: String = name.chars().filter(|own| !own.is_control()).collect();
        text += &format!(
            "\n# {name}\n{dotted} {letter}{}\n",
            if letter == 'S' { " relax" } else { "" }
        );
        let file = fs::File::options()
            .append(true)
            .create(true)
            .open(own(self));
        let done =
            file.and_then(|mut own| own.write_all(text.as_bytes()).and_then(|()| own.sync_all()));
        done.map_err(|e| Fault::system(AGENT, &e))
    }
    /// The entry for a certificate, whose print is 40 or 64 digits.
    pub fn trusts(&self, print: &[u8]) -> Result<Entry> {
        let mut all = self.trusted(&self.settings()).into_iter();
        let own = all.find(|own| own.print == print);
        own.filter(|own| own.is_trusted)
            .ok_or(Fault::new(AGENT, fault::NOT_TRUSTED))
    }
}
impl std::fmt::Display for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", hex(&self.print), self.letter)
    }
}

#[test]
fn a_line_names_a_certificate() {
    let print = "DC:BD:69:25:48:BD:BB:7E:31:6E:BB:80:D3:00:80:35:D4:F8:A6:CD";
    let own = Entry::read(&format!("!{print} S relax cm")).unwrap();
    assert!(!own.is_trusted && own.flags == ["relax", "cm"]);
    assert_eq!(own.to_string(), format!("{} S", print.replace(':', "")));
    for bad in ["", "# x", print, "DC:BD S"] {
        assert_eq!(Entry::read(bad), None);
    }
}
