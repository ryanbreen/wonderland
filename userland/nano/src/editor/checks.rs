//! What other programs say about the text: the messages of a linter, and the words that a
//! spelling program does not know. When each is asked for, shown, and left is from the pinned
//! nano 8.4, run as a black box.
use super::*;
use std::{collections::VecDeque, os::unix::fs::MetadataExt};

/// How long a word about the next step stays before that step, and one about a word that is
/// not there.
const PAUSE: Duration = Duration::from_millis(600);
const LONG_PAUSE: Duration = Duration::from_millis(1800);

/// What a linter said about a place in a file.
struct Remark {
    name: Vec<u8>,
    /// The device and the inode of the file, unless it is not there.
    file: Option<(u64, u64)>,
    line: usize,
    col: usize,
    text: Vec<u8>,
}
pub(super) struct Linting {
    remarks: Vec<Remark>,
    at: usize,
}
/// A check of the spelling, word by word.
pub(super) struct Spelling {
    words: VecDeque<Vec<u8>>,
    word: Vec<u8>,
    /// The checked text, which grows and shrinks with the words.
    range: Range<usize>,
    /// The place of the cursor and the mark, which come back at the end.
    from: usize,
    mark: Option<usize>,
    /// Whether the program failed after it named some words.
    failed: bool,
}
fn identity(path: &Path) -> Option<(u64, u64)> {
    fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
}
/// A line such as "FILE:LINE:COLUMN: TEXT", where a comma can stand before the column, and the
/// column can be missing. The text is what follows the first blank.
fn remark(line: &[u8]) -> Option<Remark> {
    let space = line.iter().position(|&c| c == b' ')?;
    let text = &line[space + 1..];
    let named = line.iter().position(|&c| c != b':')?;
    let mut parts = line[named..].splitn(2, |&c| c == b':');
    let name = parts.next()?.to_vec();
    let mut numbers = parts
        .next()?
        .split(|c| matches!(c, b':' | b','))
        .filter(|part| !part.is_empty())
        .map(|part| {
            let part = part.trim_ascii_start();
            let digits = part.iter().take_while(|c| c.is_ascii_digit()).count();
            std::str::from_utf8(&part[..digits])
                .ok()
                .and_then(|n| n.parse::<usize>().ok())
                .unwrap_or(0)
        });
    let line = numbers.next().filter(|&n| n > 0)?;
    let col = numbers.next().unwrap_or(1).max(1);
    Some(Remark {
        file: identity(Path::new(OsStr::from_bytes(&name))),
        name,
        line,
        col,
        text: text.to_vec(),
    })
}
/// The next place of a word that is no part of a longer one.
fn whole_word(data: &[u8], word: &[u8], range: Range<usize>) -> Option<Range<usize>> {
    if word.is_empty() {
        return None;
    }
    let letter = |c: Option<char>| c.is_some_and(char::is_alphabetic);
    let text = data.get(..range.end)?;
    let mut from = range.start;
    let next = |from: usize| {
        let mut places = text.get(from..)?.windows(word.len());
        places.position(|w| w == word)
    };
    while let Some(at) = next(from) {
        let found = from + at..from + at + word.len();
        let before = text[..found.start].units().next_back();
        let after = text[found.end..].units().next();
        if !letter(before.and_then(|u| u.scalar())) && !letter(after.and_then(|u| u.scalar())) {
            return Some(found);
        }
        from = step(text, found.start)
    }
    None
}
/// A program from the words of a setting.
fn program(words: &[u8]) -> Option<Command> {
    let mut words = words
        .split(u8::is_ascii_whitespace)
        .filter(|w| !w.is_empty())
        .map(OsStr::from_bytes);
    let mut command = Command::new(words.next()?);
    command.args(words);
    Some(command)
}

impl Editor {
    /// The words of the linter for this type of file.
    fn linter(&self) -> Option<Vec<u8>> {
        let syntax = self.bufs[self.at].syntax?;
        self.o.syntaxes[syntax].linter.clone()
    }
    /// Whether the messages of a linter are being shown.
    pub fn linting(&self) -> bool {
        self.linting.is_some()
    }
    pub(super) fn lint(&mut self) {
        self.bufs[self.at].mark = None;
        if self.linter().is_none() {
            self.alarm("No linter is defined for this type of file")
        } else if self.bufs[self.at].dirty() {
            self.start_prompt(Ask::SaveToLint, vec![])
        } else {
            self.lint_file()
        }
    }
    /// Give the file as it is on the disk to its linter, and show what that says.
    pub(super) fn lint_file(&mut self) {
        self.leave_prompt();
        let Some(words) = self.linter() else { return };
        let said = program(&words)
            .and_then(|mut command| {
                command.arg(&self.bufs[self.at].path);
                collect(command, None, true).ok()
            })
            .map_or(vec![], |(said, _)| said);
        let remarks: Vec<_> = said.split(|&c| c == 10).filter_map(remark).collect();
        if remarks.is_empty() {
            let start = b"Got 0 parsable lines from command: ";
            self.say([&start[..], &words].concat());
            return;
        }
        self.linting = Some(Linting { remarks, at: 0 });
        self.show_remark()
    }
    /// Show the remark that is chosen now, in its file; ask when that is not open.
    pub(super) fn show_remark(&mut self) {
        let Some(linting) = &self.linting else { return };
        let remark = &linting.remarks[linting.at];
        let (line, col, mut text) = (remark.line, remark.col, remark.text.clone());
        let there = remark.file.is_some();
        if !there {
            // It says nothing about the text that is shown: the cursor stays, and the remark
            // names its file.
            let place = format!(":{line}:{col}: ");
            text.splice(0..0, [&remark.name[..], place.as_bytes()].concat());
        } else if let Some(file) = remark.file {
            let is = |b: &Buffer| identity(&b.path) == Some(file);
            if !is(&self.bufs[self.at]) {
                match self.bufs.iter().position(is) {
                    Some(i) => self.at = i,
                    None => {
                        let name = remark.name.clone();
                        self.start_prompt(Ask::OpenToLint(name), vec![]);
                        return;
                    }
                }
            }
        }
        if there {
            let b = &mut self.bufs[self.at];
            b.go(line as isize, col as isize);
            b.aim = Aim::Center;
            self.goal = None
        }
        self.note(text, true, false);
        if let Some(s) = &mut self.status {
            s.stays = true
        }
    }
    /// The answer about the file of a remark that is not open.
    pub(super) fn answer_open(&mut self, name: &[u8], answer: u8) {
        self.leave_prompt();
        match answer {
            b'y' => {
                match Buffer::open(PathBuf::from(OsStr::from_bytes(name)), &self.o) {
                    Ok(b) => self.adopt(b),
                    Err(e) => {
                        self.linting = None;
                        self.ring(files::read_failure(&e));
                        return;
                    }
                }
                // The question about a lock comes first.
                if self.ask.is_none() {
                    self.show_remark()
                }
            }
            b'n' => {
                let Some(linting) = &mut self.linting else {
                    return;
                };
                let file = linting.remarks[linting.at].file;
                let kept = |r: &Remark| r.file != file;
                let before = linting.remarks[..linting.at]
                    .iter()
                    .filter(|r| kept(r))
                    .count();
                linting.remarks.retain(kept);
                linting.at = before.min(linting.remarks.len().saturating_sub(1));
                if linting.remarks.is_empty() {
                    self.linting = None
                } else {
                    self.show_remark()
                }
            }
            _ => {
                self.linting = None;
                self.quiet("Cancelled")
            }
        }
    }
    /// A key while the remarks of a linter are shown.
    pub(super) fn lint_key(&mut self, key: Key) {
        let back = match key {
            Key::PageUp | Key::Function(7) | Key::Byte(25) => true,
            Key::PageDown | Key::Function(8) | Key::Byte(22) => false,
            Key::Byte(3 | 24) | Key::Enter | Key::Function(2) => {
                self.linting = None;
                self.status = None;
                return;
            }
            Key::Byte(7) | Key::Function(1) => {
                self.open_help(menus::Menu::Linter, None);
                return;
            }
            Key::Byte(12) => {
                self.redraw = true;
                return;
            }
            _ => return,
        };
        let Some(linting) = &mut self.linting else {
            return;
        };
        let last = linting.at + 1 == linting.remarks.len();
        if back && linting.at == 0 || !back && last {
            let end = if back { "first" } else { "last" };
            self.wait(format!("At {end} message"));
            return;
        }
        if back {
            linting.at -= 1
        } else {
            linting.at += 1
        }
        self.show_remark()
    }

    /// Say something for a moment, and then go on.
    fn wait(&mut self, text: impl Into<Vec<u8>>) {
        self.say(text);
        self.pause = Some(PAUSE)
    }
    /// What comes after the pause.
    pub fn go_on(&mut self) {
        if self.linting.is_some() {
            self.show_remark()
        } else {
            self.next_word()
        }
    }

    /// Ask the spelling program that is there about the marked text, or all of it.
    pub(super) fn check_spelling(&mut self) {
        let text = self.program_text();
        let mut said = Err(io::ErrorKind::NotFound.into());
        for (name, list) in [("hunspell", true), ("spell", false)] {
            let mut command = Command::new(name);
            if list {
                command.arg("-l");
            }
            said = collect(command, Some(text.clone()), false);
            if said.is_ok() {
                break;
            }
        }
        let (said, failed) = match said {
            Ok((said, good)) if good || !said.is_empty() => (said, !good),
            _ => {
                self.alarm("Error invoking \"spell\"");
                return;
            }
        };
        let mut words: Vec<_> = said
            .split(|&c| c == 10)
            .filter(|w| !w.is_empty())
            .map(<[u8]>::to_vec)
            .collect();
        words.sort_by_cached_key(|w| (w.to_ascii_lowercase(), w.clone()));
        words.dedup();
        let b = &mut self.bufs[self.at];
        self.spelling = Some(Spelling {
            words: words.into(),
            word: vec![],
            range: b.region().unwrap_or(0..b.data.len()),
            from: b.pos,
            mark: b.mark.take(),
            failed,
        });
        self.next_word()
    }
    pub(super) fn next_word(&mut self) {
        let Some(spelling) = &mut self.spelling else {
            return;
        };
        let Some(word) = spelling.words.pop_front() else {
            self.end_spelling();
            return;
        };
        spelling.word.clone_from(&word);
        let b = &mut self.bufs[self.at];
        match whole_word(&b.data, &word, spelling.range.clone()) {
            Some(range) => {
                b.pos = range.start;
                b.aim = Aim::Reveal;
                self.start_prompt(Ask::Respell, word);
                self.show_word()
            }
            None => {
                self.alarm([b"Unfindable word: ", &word[..]].concat());
                self.pause = Some(LONG_PAUSE)
            }
        }
    }
    /// Color the word at the cursor.
    pub(super) fn show_word(&mut self) {
        if let Some(spelling) = &self.spelling {
            let pos = self.bufs[self.at].pos;
            self.spot = Some(pos..pos + spelling.word.len())
        }
    }
    pub(super) fn end_spelling(&mut self) {
        self.leave_prompt();
        self.spot = None;
        let mut failed = false;
        if let Some(spelling) = self.spelling.take() {
            let b = &mut self.bufs[self.at];
            b.pos = spelling.from.min(b.data.len());
            b.mark = spelling.mark;
            b.aim = Aim::Reveal;
            failed = spelling.failed
        }
        if failed {
            self.alarm("The spelling program failed: some words may be unchecked")
        } else {
            self.say("Finished checking spelling")
        }
    }
    /// Take what was typed for a word.
    pub(super) fn respell(&mut self, text: Vec<u8>) {
        let Some(spelling) = &self.spelling else {
            return;
        };
        if text == spelling.word {
            self.next_word();
            return;
        }
        let start = spelling.range.start;
        self.prompt = text;
        self.next_misspelled(start)
    }
    /// Ask about the next instance of the word.
    fn next_misspelled(&mut self, from: usize) {
        let Some(spelling) = &self.spelling else {
            return;
        };
        let b = &mut self.bufs[self.at];
        match whole_word(&b.data, &spelling.word, from..spelling.range.end) {
            Some(range) => {
                b.pos = range.start;
                b.aim = Aim::Reveal;
                self.spot = Some(range.clone());
                self.ask = Some(Ask::Each(range, Sweep::default()))
            }
            None => {
                self.leave_prompt();
                self.spot = None;
                self.wait("Next word...")
            }
        }
    }
    /// The answer about one instance of the word.
    pub(super) fn answer_misspelled(&mut self, answer: u8) {
        while let Some(Ask::Each(range, _)) = self.ask.clone() {
            let Some(spelling) = &mut self.spelling else {
                return;
            };
            let mut from = range.end;
            if answer == 3 {
                from = spelling.range.end
            } else if answer != b'n' {
                let b = &mut self.bufs[self.at];
                b.change(range.clone(), &self.prompt, Kind::Replacement, false);
                let moved = |at: usize| {
                    if at >= range.end {
                        at + self.prompt.len() - range.len()
                    } else {
                        at
                    }
                };
                from = range.start + self.prompt.len();
                spelling.range.end = moved(spelling.range.end);
                // The new word can have a longer character where the old one had two.
                spelling.from = b.whole(moved(spelling.from));
                spelling.mark = spelling.mark.map(|at| b.whole(moved(at)))
            }
            self.next_misspelled(from);
            if answer != b'a' {
                break;
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_remark_names_a_place_and_says_something() {
        let read = |line: &str| remark(line.as_bytes()).map(|r| (r.name, r.line, r.col, r.text));
        let some = |name: &str, line, col, text: &str| {
            Some((
                name.as_bytes().to_vec(),
                line,
                col,
                text.as_bytes().to_vec(),
            ))
        };
        assert_eq!(read("a.c:3:5: warning: x"), some("a.c", 3, 5, "warning: x"));
        assert_eq!(read("a.c:7,2: x"), some("a.c", 7, 2, "x"));
        assert_eq!(read("a.c:7: x"), some("a.c", 7, 1, "x"));
        assert_eq!(read("a.c: 7: x"), some("a.c", 7, 1, "7: x"));
        for line in [
            "",
            "a.c",
            "a.c: x",
            "a.c:0:1: x",
            "a.c:-3:1: x",
            "a.c:1:2:x",
            ": x",
        ] {
            assert_eq!(read(line), None, "{line}")
        }
    }
    fn editor(text: &str, pos: usize) -> Editor {
        let mut b = Buffer::empty();
        b.data = text.into();
        b.pos = pos;
        Editor::new(Config::default(), vec![b])
    }
    fn said(e: &Editor) -> String {
        let status = e.status.as_ref().map(|s| s.text.clone());
        String::from_utf8(status.unwrap_or_default()).unwrap()
    }
    #[test]
    fn the_cursor_is_between_two_characters_after_a_correction() {
        for (old, new) in [
            ("naive", "na\u{ef}ve"),
            ("cafee", "caf\u{e9}"),
            ("ab", "\u{1f600}"),
        ] {
            for pos in 0..old.len() + 2 {
                for failed in [false, true] {
                    let mut e = editor(&format!("{old} {old}\n"), pos);
                    let end = e.bufs[0].data.len();
                    e.spelling = Some(Spelling {
                        words: VecDeque::from([old.into()]),
                        word: vec![],
                        range: 0..end,
                        from: pos,
                        mark: Some(pos),
                        failed,
                    });
                    e.next_word();
                    e.respell(new.into());
                    e.answer_misspelled(b'a');
                    e.go_on();
                    let b = &e.bufs[0];
                    assert_eq!(b.data, format!("{new} {new}\n").as_bytes());
                    assert!(b.data.is_boundary(b.pos), "{new} at {pos}: {}", b.pos);
                    assert!(b.data.is_boundary(b.mark.unwrap()), "{new} at {pos}");
                    assert_eq!(said(&e).contains("failed"), failed, "{}", said(&e));
                }
            }
        }
    }
    #[test]
    fn a_remark_about_a_file_that_is_not_there_moves_nothing() {
        let mut e = editor("one\ntwo\nthree\n", 1);
        let remarks = ["no/such/file.c:3:2: gone", "no/such/other.c:2: gone too"];
        e.linting = Some(Linting {
            remarks: remarks
                .iter()
                .filter_map(|r| remark(r.as_bytes()))
                .collect(),
            at: 0,
        });
        e.show_remark();
        assert_eq!((e.bufs[0].pos, said(&e)), (1, remarks[0].into()));
        e.lint_key(Key::PageDown);
        assert_eq!(
            (e.bufs[0].pos, said(&e)),
            (1, "no/such/other.c:2:1: gone too".into())
        );
    }
    #[test]
    fn a_word_is_not_found_in_a_longer_one() {
        let data = "ends \u{e9}end end2".as_bytes();
        assert_eq!(whole_word(data, b"end", 0..data.len()), Some(11..14));
        assert_eq!(whole_word(data, b"end", 0..13), None);
        assert_eq!(whole_word(data, b"", 0..data.len()), None);
    }
}
