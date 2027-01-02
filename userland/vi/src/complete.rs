//! Completion of words, lines, and file names in insert mode: Vim's reference manual,
//! insert.txt.
use crate::display::{Drawn, PLAIN};
use crate::edit::{Result, Visual};
use crate::motion::{next, prev, Pos};
use crate::paint::dressed;
use bu_bytes::ByteSlice;
use bu_lines::colors::Part;
use bu_lines::{classes::class, in_name, Offer, Reader, Start};
use bu_screen::Key;
use std::{
    collections::{HashSet, VecDeque},
    rc::Rc,
    str::from_utf8,
};

/// What a completion looks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum What {
    /// Words of the texts that the option complete names, or of this one.
    Words,
    Local,
    Lines,
    Files,
    /// What can come next on a command line of ex.
    Commands,
    /// What can take the place of a wrong word.
    Spelling,
    Dictionary,
    Thesaurus,
    Tags,
    /// Words, or the names that lines define, here and in the files that are included.
    Patterns,
    Defined,
    /// What a function finds: Vim's reference manual, complete-functions.
    Function(Asked),
}

/// The function that finds matches: that of an option, or one that called complete().
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Asked {
    Own,
    Omni,
    Thesaurus,
    Given,
}

impl Asked {
    fn option(self) -> &'static str {
        match self {
            Asked::Omni => "omnifunc",
            Asked::Thesaurus => "thesaurusfunc",
            _ => "completefunc",
        }
    }
}

impl What {
    /// Vim's reference manual, complete_info_mode.
    fn name(self) -> &'static str {
        match self {
            What::Words | What::Local => "keyword",
            What::Lines => "whole_line",
            What::Files => "files",
            What::Commands => "cmdline",
            What::Spelling => "spell",
            What::Dictionary => "dictionary",
            What::Thesaurus | What::Function(Asked::Thesaurus) => "thesaurus",
            What::Tags => "tags",
            What::Patterns => "path_patterns",
            What::Defined => "path_defines",
            What::Function(Asked::Own) => "function",
            What::Function(Asked::Omni) => "omni",
            What::Function(Asked::Given) => "eval",
        }
    }
}

/// The keys that the one after Ctrl-X is for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Prefix {
    Any,
    /// The same after a function that found nothing to complete and said so. Measured: nobody
    /// can see it.
    Still,
    /// Ctrl-E and Ctrl-Y scroll until another key comes.
    Scroll,
}

#[derive(Default)]
pub(crate) struct Match {
    text: Vec<u8>,
    /// What a function says of it.
    pub(crate) offer: Option<Offer>,
    /// The name of the file it comes from, if it is not the one that is edited.
    file: Option<Vec<u8>>,
    /// It ends with a word from the next line.
    below: bool,
    /// It does not start with what was typed, and is gone when other text is typed.
    other: bool,
    /// Where it ends in this text.
    end: Option<Pos>,
}

impl From<Offer> for Match {
    fn from(offer: Offer) -> Self {
        Self {
            text: offer.text.clone(),
            offer: Some(offer),
            ..Self::default()
        }
    }
}

impl Match {
    /// A word of another file.
    fn of(text: &[u8], file: &[u8]) -> Self {
        Self {
            text: text.to_vec(),
            file: Some(file.to_vec()),
            ..Self::default()
        }
    }
    fn offered(&self) -> Offer {
        let offer = self.offer.clone();
        offer.unwrap_or_else(|| Offer::named(&self.text))
    }
    /// What the list has for it: its text, its kind, and what else there is to say.
    fn columns(&self) -> [Vec<u8>; 3] {
        // Measured: a tab is two blanks there.
        let plain = |text: &[u8]| {
            text.split(|&b| b == b'\t')
                .collect::<Vec<_>>()
                .join(&b"  "[..])
        };
        match &self.offer {
            Some(offer) => {
                let text = Some(&offer.shown).filter(|shown| !shown.is_empty());
                let text = text.unwrap_or(&offer.text);
                [plain(text), plain(&offer.kind), plain(&offer.menu)]
            }
            None => {
                let file = self.file.clone().unwrap_or_default();
                [self.text.clone(), Vec::new(), file]
            }
        }
    }
}

/// A completion that has not ended.
pub(crate) struct Completion {
    what: What,
    /// It goes on after an earlier one.
    adding: bool,
    /// Where the text starts that is completed.
    start: Pos,
    /// That text as it was typed, which the matches start with.
    typed: Vec<u8>,
    /// What it was when they were looked for.
    asked: Vec<u8>,
    /// What it was before any completion, and how many keys had been typed for the change.
    before: Vec<u8>,
    keys: usize,
    pub(crate) matches: Vec<Match>,
    /// The last match came first.
    backward: bool,
    pub(crate) selected: Option<usize>,
    /// The match that is in the text, or none for what was typed.
    shown: Option<usize>,
    /// The first match of the list that the screen shows.
    pub(crate) first: usize,
    /// How many rows the list has on the screen.
    height: usize,
    /// Whether matches are listed on the screen.
    list: bool,
    /// The place of that list, as Completing has it.
    pub(crate) place: Option<([usize; 4], bool)>,
    /// The function is asked again when what is typed changes.
    again: bool,
    /// The matches for complete_info(), once something can ask for them.
    offers: Option<Rc<Vec<Offer>>>,
    status: String,
}

impl crate::insert::Insertion {
    /// Where the text starts that is completed.
    pub(crate) fn completes_from(&self) -> Option<Pos> {
        self.completion.as_ref().map(|completion| completion.start)
    }
    pub(crate) fn completes_from_mut(completion: &mut Option<Completion>) -> Option<&mut Pos> {
        completion.as_mut().map(|completion| &mut completion.start)
    }
}

/// Moves through the matches.
#[derive(Clone, Copy, PartialEq)]
enum Move {
    Next,
    Previous,
    PageDown,
    PageUp,
}

impl Completion {
    /// The matches that start with what is typed.
    fn visible(&self, same: impl Fn(&[u8], &[u8]) -> bool) -> Vec<usize> {
        let starts = |found: &Match| {
            if found.other {
                return self.typed == self.asked;
            }
            let Some(head) = found.text.get(..self.typed.len()) else {
                return found.offer.as_ref().is_some_and(|offer| offer.equal);
            };
            match &found.offer {
                Some(offer) if offer.equal => true,
                Some(offer) if offer.any_case => head.eq_ignore_ascii_case(&self.typed),
                _ => same(head, &self.typed),
            }
        };
        (0..self.matches.len())
            .filter(|&at| starts(&self.matches[at]))
            .collect()
    }

    fn describe(&mut self) {
        self.status = match self.selected {
            _ if self.matches.is_empty() && self.adding && self.what != What::Lines => {
                "Hit end of paragraph".into()
            }
            _ if self.matches.is_empty() => "Pattern not found".into(),
            None => "Back at original".into(),
            Some(at) if self.matches[at].below => "Word from other line".into(),
            Some(_) if self.matches.len() == 1 => "The only match".into(),
            Some(at) => {
                let count = self.matches.len();
                let number = if self.backward { count - at } else { at + 1 };
                format!("match {number} of {count}")
            }
        };
    }

    /// Whether the text is that of the match that is selected, so that a key goes after it.
    fn is_settled(&self) -> bool {
        self.selected.is_some() && self.selected == self.shown || self.matches.is_empty()
    }
}

impl Visual {
    /// What the last line says while a completion goes on.
    pub(crate) fn completing(&self) -> Option<String> {
        let mode = self.editor.flag("showmode");
        match (self.insertion.prefix, &self.insertion.completion) {
            (Some(_), _) if !mode => None,
            (Some(Prefix::Any | Prefix::Still), _) => {
                Some("-- ^X mode (^]^D^E^F^I^K^L^N^O^Ps^U^V^Y)".into())
            }
            (Some(Prefix::Scroll), _) => Some("-- (insert) Scroll (^E/^Y)".into()),
            (None, Some(c)) if !mode => Some(c.status.clone()),
            (None, Some(c)) => {
                let name = match c.what {
                    What::Words => "Keyword completion (^N^P)",
                    What::Local => "Keyword Local completion (^N^P)",
                    What::Lines => "Whole line completion (^L^N^P)",
                    What::Files => "File name completion (^F^N^P)",
                    What::Spelling => "Spelling suggestion (^S^N^P)",
                    What::Dictionary => "Dictionary completion (^K^N^P)",
                    What::Thesaurus | What::Function(Asked::Thesaurus) => {
                        "Thesaurus completion (^T^N^P)"
                    }
                    What::Tags => "Tag completion (^]^N^P)",
                    What::Patterns => "Path pattern completion (^N^P)",
                    What::Defined => "Definition completion (^D^N^P)",
                    What::Commands => "Command-line completion (^V^N^P)",
                    What::Function(Asked::Own) => "User defined completion (^U^N^P)",
                    What::Function(Asked::Omni) => "Omni completion (^O^N^P)",
                    What::Function(Asked::Given) => "Keyword completion (^N^P)",
                };
                let adding = if c.adding { "Adding " } else { "" };
                let whole = format!("-- {adding}{name} {}", c.status);
                // Measured: on a narrow screen only the last part is there.
                let ended = c.adding && c.matches.is_empty();
                Some(match whole.len() < self.screen.1.max(1) && !ended {
                    true => whole,
                    false => format!("-- {}", c.status),
                })
            }
            (None, None) => None,
        }
    }

    /// Whether a key is for the completion that goes on, whatever it is mapped to.
    pub(crate) fn is_for_completion(&self, key: &Key) -> bool {
        let Key::Byte(b) = *key else {
            return false;
        };
        if self.insertion.prefix == Some(Prefix::Scroll) {
            return matches!(b, 5 | 25);
        }
        if self.insertion.prefix.is_some() {
            let own = [
                4, 5, 6, 9, 11, 12, 14, 15, 16, 17, 19, 20, 21, 22, 24, 25, 26, 29, b's',
            ];
            return own.contains(&b);
        }
        let Some(c) = &self.insertion.completion else {
            return false;
        };
        match (b, c.what) {
            // That of the option complete has no keys of its own.
            (_, What::Words) => false,
            (14 | 16, _)
            | (6, What::Files)
            | (12, What::Lines)
            | (4, What::Defined)
            | (11, What::Dictionary)
            | (20, What::Thesaurus | What::Function(Asked::Thesaurus))
            | (29, What::Tags)
            | (17 | 22, What::Commands)
            | (19, What::Spelling)
            | (21, What::Function(Asked::Own))
            | (15, What::Function(Asked::Omni)) => true,
            _ => false,
        }
    }
    /// Take a key of a completion, or of one that starts. Returns whether it was one.
    pub(crate) fn completion_key(&mut self, key: &Key, character: &[u8]) -> Result<bool> {
        if let Some(prefix) = self.insertion.prefix.take() {
            if self.prefixed_key(prefix, key)? {
                return Ok(true);
            }
        }
        if self.insertion.completion.is_none() && matches!(key, Key::Byte(14 | 16 | 24)) {
            self.abbreviate()?;
        }
        let Some(c) = &self.insertion.completion else {
            let what = match key {
                Key::Byte(14 | 16) => What::Words,
                Key::Byte(24) => {
                    self.keys.pop();
                    self.insertion.prefix = Some(Prefix::Any);
                    return Ok(true);
                }
                _ => return Ok(false),
            };
            self.keys.pop();
            self.complete(what, *key == Key::Byte(16))?;
            return Ok(true);
        };
        let listed = c.list && !self.visible().is_empty();
        let settled = c.is_settled();
        let by = match (key, c.what) {
            (Key::Byte(14), _)
            | (Key::Byte(6), What::Files)
            | (Key::Byte(19), What::Spelling)
            | (Key::Byte(4), What::Defined)
            | (Key::Byte(11), What::Dictionary)
            | (Key::Byte(20), What::Thesaurus | What::Function(Asked::Thesaurus))
            | (Key::Byte(29), What::Tags)
            | (Key::Byte(21), What::Function(Asked::Own))
            | (Key::Byte(15), What::Function(Asked::Omni))
            | (Key::Byte(22 | 17), What::Commands) => Some((Move::Next, true)),
            (Key::Byte(16), _) | (Key::Byte(12), What::Lines) => Some((Move::Previous, true)),
            (Key::Down, _) if listed => Some((Move::Next, false)),
            (Key::Up, _) if listed => Some((Move::Previous, false)),
            (Key::PageDown, _) if listed => Some((Move::PageDown, false)),
            (Key::PageUp, _) if listed => Some((Move::PageUp, false)),
            _ => None,
        };
        if let Some((by, put)) = by {
            self.keys.pop();
            self.go_to(by, put)?;
            return Ok(true);
        }
        let (selected, typed) = (c.selected, c.typed.clone());
        let menu = c.list || self.has_choice(b"menu") || self.has_choice(b"menuone");
        let (start, what) = (c.start, c.what);
        match key {
            Key::Byte(24) => {
                // The next completion can go on from this one.
                self.keys.pop();
                self.insertion.prefix = Some(Prefix::Any);
                return Ok(true);
            }
            // Measured: without a menu it takes the character of the line above.
            Key::Byte(25) if listed => {
                self.keys.pop();
                self.accept(selected)?;
                return Ok(true);
            }
            Key::Byte(5) => {
                self.keys.pop();
                self.complete_with(&typed)?;
                self.editor.completed(None);
                self.end_completion(false);
                return Ok(true);
            }
            // What an expression makes can go on with it: Vim's reference manual,
            // popupmenu-completion.
            Key::Byte(18) => {
                return Ok(false);
            }
            Key::Enter if listed && !settled && selected.is_some() => {
                self.keys.pop();
                self.accept(selected)?;
                return Ok(true);
            }
            // One more character of the match that is selected.
            Key::Byte(12) if menu && !settled => {
                self.keys.pop();
                let text = self.text_since(start);
                let longer = selected.and_then(|at| {
                    let whole = &self.insertion.completion.as_ref()?.matches[at].text;
                    let more = whole
                        .strip_prefix(&text[..])
                        .filter(|more| !more.is_empty())?;
                    Some(whole[..text.len() + next(more, 0)].to_vec())
                });
                if let Some(longer) = longer {
                    self.retype(longer)?;
                }
                return Ok(true);
            }
            Key::Backspace if menu && !(self.is_unmatched()) => {
                let mut text = self.text_since(start);
                text.truncate(prev(&text, text.len()));
                if !text.is_empty() {
                    self.keys.pop();
                    self.shorten(text)?;
                    return Ok(true);
                }
            }
            Key::Byte(_) if menu && !settled && continues(what, character) => {
                self.keys.pop();
                let text = [&self.text_since(start)[..], character].concat();
                self.retype(text)?;
                return Ok(true);
            }
            _ => (),
        }
        self.end_completion(false);
        Ok(false)
    }

    fn is_unmatched(&self) -> bool {
        let completion = self.insertion.completion.as_ref();
        completion.is_some_and(|c| c.matches.is_empty())
    }

    /// End it, and tell so. `taken` is set if a key took the match that is selected.
    fn end_completion(&mut self, taken: bool) {
        if self.editor.awaits("CompleteDonePre") {
            self.fire_unseen("CompleteDonePre");
        }
        let ended = self.insertion.completion.take();
        // What it put there is not the name of an abbreviation.
        self.insertion.completed = Some(self.pos);
        let Some(ended) = ended.filter(|_| self.editor.awaits("CompleteDone")) else {
            return;
        };
        let word = ended.selected.filter(|_| taken);
        let word = word.map(|at| ended.matches[at].text.clone());
        let (mode, word) = (ended.what.name(), word.unwrap_or_default());
        self.tell_unseen(|editor, out| editor.run_completed(mode, word, out));
    }
    /// Text comes that is no key of a completion.
    pub(crate) fn stop_completing(&mut self) {
        if self.insertion.completion.is_some() {
            self.end_completion(false);
        }
    }
    /// Run something for an event in the middle of a key. What it says is shown after that.
    fn tell_unseen(
        &mut self,
        run: impl FnOnce(&mut bu_lines::Editor, &mut dyn std::io::Write) -> Result<()>,
    ) {
        let mut said = Vec::new();
        self.tell_all(run, &mut said);
        self.unseen.append(&mut said);
    }
    /// What functions can ask about the completion.
    pub(crate) fn inform_completion(&mut self) {
        let visible = self.visible();
        let waits = match self.insertion.prefix {
            Some(Prefix::Any) => Some("ctrl_x"),
            Some(Prefix::Scroll) => Some("scroll"),
            _ => None,
        };
        self.editor.completing = waits.map(|mode| bu_lines::Completing {
            mode,
            offers: Rc::default(),
            visible: Vec::new(),
            selected: None,
            place: None,
        });
        self.editor.menu = false;
        if waits.is_some() {
            return;
        }
        let Some(c) = self.insertion.completion.as_mut() else {
            return;
        };
        self.editor.menu = c.list && !visible.is_empty();
        if !self.editor.menu {
            c.place = None;
        }
        let matches = &c.matches;
        let offers = c.offers.get_or_insert_with(|| {
            let offer = |found: &Match| match &found.offer {
                Some(offer) => offer.clone(),
                None => Offer::named(&found.text),
            };
            Rc::new(matches.iter().map(offer).collect())
        });
        self.editor.completing = Some(bu_lines::Completing {
            mode: c.what.name(),
            offers: offers.clone(),
            visible,
            selected: c.selected,
            place: c.place,
        });
    }
    /// The list for the events of a menu: how many matches it has, what they start with, and the
    /// one that is selected.
    pub(crate) fn listed(&self) -> Option<(usize, Vec<u8>, Option<usize>)> {
        let c = self.insertion.completion.as_ref()?;
        let one = (c.matches.len(), c.typed.clone(), c.selected);
        (c.list && !c.matches.is_empty()).then_some(one)
    }

    /// The matches of a function. The text that they take the place of is not there while it
    /// looks for them.
    fn found_by(&mut self, asked: Asked, typed: &[u8]) -> Vec<Match> {
        self.found_for(asked, typed, typed)
    }
    /// The same where the function gets another text.
    fn found_for(&mut self, asked: Asked, typed: &[u8], given: &[u8]) -> Vec<Match> {
        let Some(held) = self.insertion.completion.take() else {
            return Vec::new();
        };
        let start = self.keep_spot(held.start);
        let whole = self.editor.buffer.hold(true);
        let mut offers = (Vec::new(), false);
        let mut said = Vec::new();
        let result = self.replace_before(typed, b"").and_then(|()| {
            self.run_unseen(|editor| {
                offers = editor.completion_offers(asked.option(), given, &mut said)?;
                Ok(())
            })
        });
        self.unseen.append(&mut said);
        self.pos = self.find_spot(start);
        let result = result.and(self.replace_before(b"", typed));
        self.editor.buffer.hold(whole);
        if let Err(error) = result {
            self.complain(error);
        }
        self.insertion.completion = Some(Completion {
            again: offers.1,
            ..held
        });
        offers.0.into_iter().map(Match::from).collect()
    }
    /// Ask a function where the text starts that it completes. None if there is nothing to
    /// complete.
    fn start_asked(&mut self, asked: Asked) -> Result<Option<usize>> {
        let col = self.pos.col;
        let place = self.keep_spot(self.pos);
        let mut start = Start::Leaves;
        let mut said = Vec::new();
        let result = self.run_unseen(|editor| {
            start = editor.completion_start(asked.option(), col, &mut said)?;
            Ok(())
        });
        self.unseen.append(&mut said);
        self.pos = self.find_spot(place);
        result?;
        if start == Start::Stays {
            self.insertion.prefix = Some(Prefix::Still);
        }
        let line = self.line(self.pos.row);
        Ok(match start {
            Start::At(at) => {
                let mut at = at.min(self.pos.col);
                while !line.is_boundary(at) {
                    at -= 1;
                }
                Some(at)
            }
            _ => None,
        })
    }
    /// Take the matches that a function gave with complete().
    pub(crate) fn take_offers(&mut self) {
        let Some((col, offers)) = self.editor.offered.take() else {
            return;
        };
        if !self.inserting || self.asking.is_some() {
            return;
        }
        let line = self.line(self.pos.row);
        let mut start = col.min(self.pos.col);
        while !line.is_boundary(start) {
            start -= 1;
        }
        self.message.clear();
        let typed = self.text_since(Pos::new(self.pos.row, start));
        self.insertion.prefix = None;
        self.insertion.completion = Some(Completion {
            what: What::Function(Asked::Given),
            adding: false,
            start: Pos::new(self.pos.row, start),
            asked: typed.clone(),
            before: typed.clone(),
            keys: self.keys.len(),
            typed,
            matches: Vec::new(),
            backward: false,
            selected: None,
            shown: None,
            first: 0,
            height: 0,
            list: false,
            place: None,
            again: false,
            offers: None,
            status: String::new(),
        });
        self.offer(offers.into_iter().map(Match::from).collect());
        if let Err(error) = self.settle_matches(false, false) {
            self.complain(error);
        }
    }

    /// Take a key after Ctrl-X. Returns whether it was one of those.
    fn prefixed_key(&mut self, prefix: Prefix, key: &Key) -> Result<bool> {
        let Key::Byte(b) = *key else {
            return Ok(false);
        };
        if prefix == Prefix::Scroll && !matches!(b, 5 | 25) {
            return Ok(false);
        }
        let what = match b {
            24 => {
                // The next one does not go on after this one.
                self.insertion.completion = None;
                self.keys.pop();
                self.insertion.prefix = Some(prefix);
                return Ok(true);
            }
            5 | 25 => {
                self.keys.pop();
                self.insertion.completion = None;
                self.insertion.prefix = Some(Prefix::Scroll);
                let before = (self.top, self.skip, self.goal);
                // The text goes only as far as the cursor can stay on its line.
                if self
                    .scroll_screen(b, 1)
                    .is_ok_and(|there| there.row != self.pos.row)
                {
                    (self.top, self.skip, self.goal) = before;
                    self.scrolled = None;
                }
                return Ok(true);
            }
            6 => What::Files,
            12 => What::Lines,
            14 | 16 => What::Local,
            4 => What::Defined,
            9 => What::Patterns,
            // Measured: the spelling can take the place of a dictionary that is not there.
            11 if self.editor.value("dictionary").is_empty() && !self.editor.flag("spell") => {
                return self.lacks("'dictionary' option is empty");
            }
            11 => What::Dictionary,
            20 if !self.editor.value("thesaurusfunc").is_empty() => {
                What::Function(Asked::Thesaurus)
            }
            20 if self.editor.value("thesaurus").is_empty() => {
                return self.lacks("'thesaurus' option is empty");
            }
            20 => What::Thesaurus,
            15 => What::Function(Asked::Omni),
            21 => What::Function(Asked::Own),
            19 | b's' => What::Spelling,
            17 | 22 => What::Commands,
            // It ends a completion.
            26 => {
                self.keys.pop();
                return Ok(true);
            }
            29 => What::Tags,
            _ => return Ok(false),
        };
        self.keys.pop();
        self.complete(what, matches!(b, 12 | 16))?;
        Ok(true)
    }

    fn lacks(&mut self, why: &str) -> Result<bool> {
        self.keys.pop();
        self.insertion.completion = None;
        self.refuse(why)?;
        Ok(true)
    }

    pub(crate) fn has_choice(&self, name: &[u8]) -> bool {
        let mut parts = self.editor.value("completeopt").split(|&b| b == b',');
        parts.any(|part| part == name)
    }

    /// The text whose case the matches take: Vim's reference manual, infercase.
    fn inferred<'a>(&self, typed: &'a [u8]) -> Option<&'a str> {
        let infers = self.editor.flag("infercase") && self.editor.flag("ignorecase");
        from_utf8(typed).ok().filter(|_| infers)
    }

    /// How a match is compared with what is typed.
    fn same_case(&self, typed: &[u8]) -> impl Fn(&[u8], &[u8]) -> bool + use<> {
        let upper = from_utf8(typed).is_ok_and(|text| text.chars().any(char::is_uppercase));
        // Measured: with infercase it is as if smartcase were off.
        let smart = self.editor.flag("smartcase") && !self.editor.flag("infercase");
        self.any_case(self.editor.flag("ignorecase") && !(smart && upper))
    }
    fn any_case(&self, any: bool) -> impl Fn(&[u8], &[u8]) -> bool + use<> {
        move |a: &[u8], b: &[u8]| {
            a == b
                || any
                    && match (from_utf8(a), from_utf8(b)) {
                        (Ok(a), Ok(b)) => a.to_lowercase() == b.to_lowercase(),
                        _ => a.eq_ignore_ascii_case(b),
                    }
        }
    }

    pub(crate) fn visible(&self) -> Vec<usize> {
        let Some(c) = &self.insertion.completion else {
            return Vec::new();
        };
        match c.what {
            // What a function found is there until other text is typed.
            What::Function(_) | What::Spelling if c.typed == c.asked => {
                (0..c.matches.len()).collect()
            }
            What::Words
            | What::Local
            | What::Dictionary
            | What::Thesaurus
            | What::Tags
            | What::Patterns
            | What::Defined => c.visible(self.same_case(&c.typed)),
            What::Lines => c.visible(self.any_case(self.editor.flag("ignorecase"))),
            _ => c.visible(|a, b| a == b),
        }
    }

    /// The text from a place in the cursor's line up to the cursor.
    fn text_since(&self, start: Pos) -> Vec<u8> {
        let line = self.line(self.pos.row);
        line.get(start.col..self.pos.col)
            .unwrap_or_default()
            .to_vec()
    }

    /// Start a completion of what is before the cursor.
    fn complete(&mut self, what: What, backward: bool) -> Result<()> {
        self.message.clear();
        let earlier = self.insertion.completion.take().filter(|c| {
            let words = |what| matches!(what, What::Words | What::Local);
            let alike = c.what == what || words(c.what) && words(what);
            let single = matches!(
                what,
                What::Files
                    | What::Commands
                    | What::Spelling
                    | What::Dictionary
                    | What::Thesaurus
                    | What::Tags
                    | What::Patterns
                    | What::Function(_)
            );
            alike && !single
        });
        let mut asked = None;
        if let What::Function(function) = what {
            asked = match self.start_asked(function) {
                Ok(asked) => asked,
                Err(error) => {
                    self.complain(error);
                    None
                }
            };
            if asked.is_none() {
                return Ok(());
            }
        }
        let mut from = self.pos.col;
        if what == What::Spelling && self.editor.flag("spell") {
            let word = self.editor.word_before((self.pos.row, self.pos.col));
            (from, self.pos.col) = word.unwrap_or((from, from));
        }
        let line = self.line(self.pos.row);
        let before = &line[..self.pos.col];
        let mut start = match what {
            What::Spelling => from,
            What::Words
            | What::Local
            | What::Dictionary
            | What::Thesaurus
            | What::Tags
            | What::Patterns
            | What::Defined => word_start(before),
            What::Lines => before
                .iter()
                .take_while(|&&b| b == b' ' || b == b'\t')
                .count(),
            What::Files => before.len() - before.iter().rev().take_while(|b| in_name(b)).count(),
            What::Commands => self
                .editor
                .endings(before)
                .map_or(before.len(), |found| found.0),
            What::Function(_) => asked.unwrap_or(before.len()),
        };
        let mut keys = self.keys.len();
        let mut unedited = before[start..].to_vec();
        let mut found = None;
        let mut name = what;
        if let Some(earlier) = &earlier {
            let end = earlier.shown.and_then(|at| earlier.matches[at].end);
            if what == What::Lines {
                let below = self.lines_after(&line[start..], backward);
                if !below.is_empty() {
                    self.new_line()?;
                    self.keys.push(Key::Enter);
                    keys = self.keys.len();
                    start = self.pos.col;
                    unedited.clear();
                }
                found = Some(below);
            } else {
                name = earlier.what;
                (start, keys) = (earlier.start.col, earlier.keys);
                unedited.clone_from(&earlier.before);
                let base = self.line(self.pos.row)[start..self.pos.col].to_vec();
                found = Some(match what {
                    What::Defined => self.definitions_after(&base, end),
                    _ => self.words_after(&base, end, start),
                });
            }
        }
        let typed = self.text_since(Pos::new(self.pos.row, start));
        let adding = earlier.is_some();
        self.insertion.completion = Some(Completion {
            what: name,
            adding,
            start: Pos::new(self.pos.row, start),
            asked: typed.clone(),
            before: unedited,
            keys,
            typed,
            matches: Vec::new(),
            backward,
            selected: None,
            shown: None,
            first: 0,
            height: 0,
            list: false,
            place: None,
            again: false,
            offers: None,
            status: String::new(),
        });
        match found {
            Some(found) => self.offer(found),
            None => self.look_up(backward),
        }
        self.settle_matches(backward, self.has_choice(b"longest"))
    }
    /// Put the first match in the text, or what the option completeopt wants in its place.
    fn settle_matches(&mut self, backward: bool, longest: bool) -> Result<()> {
        let visible = self.visible();
        let Some(c) = &mut self.insertion.completion else {
            return Ok(());
        };
        if visible.is_empty() {
            c.describe();
            // Measured: then it is what was typed.
            self.editor.completed(Some(&Offer::named(&c.typed)));
            self.alert = self.editor.flag("errorbells");
            return Ok(());
        }
        if longest {
            let common = common(
                self.insertion
                    .completion
                    .as_ref()
                    .map_or(&[], |c| &c.matches),
            );
            if let Some(c) = &mut self.insertion.completion {
                if common.len() > c.typed.len() {
                    c.typed.clone_from(&common);
                    c.asked.clone_from(&common);
                    self.complete_with(&common)?;
                }
            }
        } else if !self.has_choice(b"noselect") {
            let put = !self.has_choice(b"noinsert");
            return self.go_to(if backward { Move::Previous } else { Move::Next }, put);
        }
        if let Some(c) = &mut self.insertion.completion {
            c.describe();
        }
        Ok(())
    }

    /// Look for the matches of what is typed now.
    fn look_up(&mut self, backward: bool) {
        let Some(c) = &self.insertion.completion else {
            return;
        };
        let (what, start, typed) = (c.what, c.start, c.typed.clone());
        let found = match what {
            What::Words | What::Local => self.known_words(&typed, start, what, backward),
            What::Dictionary => {
                let words = self.words_of_files("dictionary", b"", &typed);
                self.these(words, &typed)
            }
            What::Thesaurus => {
                let words = self.words_of_files("thesaurus", b"", &typed);
                self.these(words, &typed)
            }
            What::Tags => {
                let words = self.names_of_tags(&typed);
                self.these(words, &typed)
            }
            What::Patterns | What::Defined => {
                let words = self.included_words(&typed, start, what == What::Defined);
                self.these(words, &typed)
            }
            What::Lines => self.lines_like(&typed, backward),
            What::Files => files(&self.editor, &typed),
            What::Spelling => self.words_for(start),
            What::Commands => {
                let before = &self.line(start.row)[..self.pos.col];
                let endings = self.editor.endings(before).map(|found| found.1);
                let whole = |ending: bu_lines::Ending| Match {
                    text: ending.text,
                    ..Match::default()
                };
                endings.unwrap_or_default().into_iter().map(whole).collect()
            }
            What::Function(asked) => self.found_by(asked, &typed),
        };
        if let Some(c) = &mut self.insertion.completion {
            c.backward = backward;
            c.asked = typed;
        }
        self.offer(found);
    }

    fn words_for(&mut self, start: Pos) -> Vec<Match> {
        if !self.editor.flag("spell") {
            return Vec::new();
        }
        let text = self.line(start.row)[start.col..].to_vec();
        let end = self.pos.col - start.col;
        let capital = self.editor.wants_capital(start.row, start.col);
        let mut said = Vec::new();
        let hints = self
            .editor
            .spell_hints(&text, end, capital, None, &mut said);
        let hints = hints
            .unwrap_or_default()
            .into_iter()
            .filter(|hint| hint.len == end);
        let word = |hint: bu_lines::spell::Hint| Match {
            text: hint.text.into_bytes(),
            ..Match::default()
        };
        hints.map(word).collect()
    }
    fn offer(&mut self, matches: Vec<Match>) {
        let menu = self.has_choice(b"menuone") || self.has_choice(b"menu") && matches.len() > 1;
        if let Some(c) = &mut self.insertion.completion {
            (c.selected, c.shown, c.first) = (None, None, 0);
            c.matches = matches;
            c.list = menu;
            (c.place, c.offers) = (None, None);
            c.describe();
        }
    }

    /// The texts of the other files that complete names, each with the number of its part, and
    /// the number of the part for the text that is edited.
    fn readers(&self, what: What) -> (Option<usize>, Vec<(usize, Vec<u8>, Reader<'_>)>) {
        if what == What::Local {
            return (Some(0), Vec::new());
        }
        let mut parts = bu_lines::parts_of_complete(self.editor.value("complete")).into_iter();
        let own = parts.position(|part| part == b".");
        (own, self.editor.readers(&self.files_shown()))
    }

    /// Some matches, each once.
    fn these(&self, words: Vec<(Match, bool)>, typed: &[u8]) -> Vec<Match> {
        let mut all = Found::new(false);
        all.infer = self.inferred(typed).map(str::to_owned);
        for (found, _) in words {
            all.far(found);
        }
        all.list.into()
    }

    /// What the other parts of complete give, with their numbers. The last part says whether
    /// a word is the first one of its file.
    fn words_of_parts(&mut self, typed: &[u8], start: Pos) -> Vec<(usize, Vec<(Match, bool)>)> {
        let parts = bu_lines::parts_of_complete(self.editor.value("complete"));
        let found = parts.iter().enumerate().filter_map(|(at, part)| {
            let words = match &part[..] {
                b"kspell" => spelled(self.editor.right_words(typed, false)),
                [b'k', file @ ..] => self.words_of_files("dictionary", file, typed),
                [b's'] if !self.editor.value("thesaurusfunc").is_empty() => {
                    // Measured: the function gets a pattern.
                    let asked = [&b"\\<"[..], typed].concat();
                    let mut words = self.found_for(Asked::Thesaurus, typed, &asked);
                    let same = self.same_case(typed);
                    for word in &mut words {
                        let head = word.text.get(..typed.len());
                        word.other = !head.is_some_and(|head| same(head, typed));
                    }
                    first_marked(words)
                }
                [b's', file @ ..] => self.words_of_files("thesaurus", file, typed),
                b"t" | b"]" => self.names_of_tags(typed),
                b"i" => self.included_words(typed, start, false),
                _ => return None,
            };
            Some((at, words))
        });
        found.collect()
    }

    /// The words of the files of an option, or of those that a part of complete names, that
    /// start with some text. In a thesaurus, all others in the line of one come after it.
    fn words_of_files(&self, option: &str, part: &[u8], typed: &[u8]) -> Vec<(Match, bool)> {
        let of_spelling = self.editor.value(option);
        let (empty, spell) = (of_spelling.is_empty(), of_spelling == b"spell");
        if option == "dictionary" && part.is_empty() && (empty || spell) {
            return spelled(self.editor.right_words(typed, spell));
        }
        let same = self.same_case(typed);
        let exact = !same(b"a", b"A");
        let mut found = Vec::new();
        let mut words = Vec::new();
        for (name, text) in self.editor.word_files(option, part) {
            let mut fresh = true;
            let mut take = |text: &[u8], other| {
                let one = Match {
                    text: text.to_vec(),
                    file: Some(name.clone()),
                    other,
                    ..Match::default()
                };
                found.push((one, std::mem::take(&mut fresh)));
            };
            for line in text.split(|&b| b == b'\n') {
                words.clear();
                find_words(line, typed, exact, &same, &mut words);
                for &(from, to) in &words {
                    take(&line[from..to], false);
                    let mut at = if option == "thesaurus" { 0 } else { line.len() };
                    while let Some((start, end)) = first_word(line, at) {
                        let word = &line[start..end];
                        let like = word
                            .get(..typed.len())
                            .is_some_and(|head| same(head, typed));
                        take(word, !like);
                        at = end;
                    }
                }
            }
        }
        found
    }

    fn names_of_tags(&self, typed: &[u8]) -> Vec<(Match, bool)> {
        let names = self.editor.tags_like(typed).into_iter();
        let one = |(text, like): (Vec<u8>, bool)| Match {
            text,
            other: !like,
            ..Match::default()
        };
        first_marked(names.map(one).collect())
    }

    /// The lines of the text and of the files that it includes.
    fn lines_included(&mut self, defined: bool) -> Vec<bu_lines::Line> {
        self.editor.lines_included(defined).unwrap_or_else(|error| {
            self.complain(error);
            Vec::new()
        })
    }

    /// The words that start with some text in those lines, or the names that they define.
    fn included_words(&mut self, typed: &[u8], start: Pos, defined: bool) -> Vec<(Match, bool)> {
        let lines = self.lines_included(defined);
        let same = self.same_case(typed);
        let exact = !same(b"a", b"A");
        let like = |word: &[u8]| {
            word.get(..typed.len())
                .is_some_and(|head| same(head, typed))
        };
        let mut found = Vec::new();
        let mut words = Vec::new();
        for line in &lines {
            let name = line
                .name
                .clone()
                .filter(|name| like(&line.text[name.clone()]));
            if defined && name.is_none() {
                continue;
            }
            let here = line.file.is_none() && line.row == start.row;
            words.clear();
            if here || !defined {
                find_words(&line.text, typed, exact, &same, &mut words);
            }
            if here {
                // Measured: the search ends at the line with the cursor if another word in it
                // is like the one that is typed.
                if words.iter().any(|word| word.0 != start.col) {
                    break;
                }
                continue;
            }
            words.extend(name.map(|name| (name.start, name.end)));
            for &(from, to) in &words {
                let one = Match {
                    text: line.text[from..to].to_vec(),
                    file: line.file.as_ref().map(|name| name.to_vec()),
                    ..Match::default()
                };
                found.push(one);
            }
        }
        first_marked(found)
    }

    /// What comes after the name of a definition, and after what was taken there before.
    fn definitions_after(&mut self, base: &[u8], end: Option<Pos>) -> Vec<Match> {
        let lines = self.lines_included(true);
        let here = self.pos.row;
        let mut places = Vec::new();
        for (at, line) in lines.iter().enumerate() {
            let Some(name) = line.name.clone() else {
                continue;
            };
            let past = name.start + base.len();
            let own = line.file.is_none() && line.row == here;
            if !own
                && line.text[name.start..].starts_with(base)
                && !continues_word(&line.text, past)
            {
                places.push(Pos::new(at, past));
            }
        }
        if places.is_empty() {
            places.extend(end.filter(|end| lines.get(end.row).is_some()));
        }
        let text = |at: usize| lines.get(at).map_or(&b""[..], |line| &line.text[..]);
        // The last line of a file has none below.
        let same = |at: usize| match (lines.get(at), lines.get(at + 1)) {
            (Some(line), Some(below)) => line.file == below.file,
            _ => false,
        };
        follow(base, places, text, same)
    }

    /// The words that start with some text.
    fn known_words(&mut self, typed: &[u8], start: Pos, what: What, backward: bool) -> Vec<Match> {
        let parts = match what {
            What::Words => self.words_of_parts(typed, start),
            _ => Vec::new(),
        };
        let mut parts = parts.into_iter().peekable();
        let same = self.same_case(typed);
        let exact = !same(b"a", b"A");
        let mut all = Found::new(backward);
        all.infer = self.inferred(typed).map(str::to_owned);
        let (own, others) = self.readers(what);
        let mut words = Vec::new();
        let far = |all: &mut Found, name: &[u8], reader: &Reader<'_>| {
            all.fresh = true;
            reader.each(&mut |line| {
                let mut words = Vec::new();
                find_words(line, typed, exact, &same, &mut words);
                for &(from, to) in &words {
                    all.far(Match::of(&line[from..to], name));
                }
            });
        };
        let mut others = others.iter().peekable();
        let before = own.unwrap_or(0);
        while let Some((at, name, reader)) = others.next_if(|other| other.0 < before) {
            while let Some((_, words)) = parts.next_if(|part| part.0 < *at) {
                all.take(words);
            }
            far(&mut all, name, reader);
        }
        while let Some((_, words)) = parts.next_if(|part| part.0 < before) {
            all.take(words);
        }
        if own.is_some() {
            let last = self.editor.buffer.len();
            let around = self.without(typed, start);
            let mut look = |row: usize, side: Option<bool>| {
                words.clear();
                let line = if side.is_some() {
                    &around[..]
                } else {
                    self.line(row)
                };
                find_words(line, typed, exact, &same, &mut words);
                let wanted = |word: &&(usize, usize)| {
                    side.is_none_or(|after| after == (word.0 >= start.col))
                };
                let mut take = |&(from, to): &(usize, usize)| {
                    let moved = if side == Some(true) { typed.len() } else { 0 };
                    all.near(&line[from..to], None, Some(Pos::new(row, to + moved)));
                };
                match backward {
                    true => words.iter().rev().filter(wanted).for_each(&mut take),
                    false => words.iter().filter(wanted).for_each(&mut take),
                }
            };
            let row = start.row;
            look(row, Some(!backward));
            if backward {
                (1..row).rev().for_each(|row| look(row, None));
                (row + 1..=last).rev().for_each(|row| look(row, None));
            } else {
                (row + 1..=last).for_each(|row| look(row, None));
                (1..row).for_each(|row| look(row, None));
            }
            look(row, Some(backward));
        }
        for (at, name, reader) in others {
            while let Some((_, words)) = parts.next_if(|part| part.0 < *at) {
                all.take(words);
            }
            far(&mut all, name, reader);
        }
        parts.for_each(|(_, words)| all.take(words));
        all.list.into()
    }

    /// The cursor's line as it is without the text that is completed.
    fn without(&self, typed: &[u8], start: Pos) -> Vec<u8> {
        let line = self.line(start.row);
        let after = line.get(start.col + typed.len()..).unwrap_or_default();
        let count = typed.units().count();
        [&line[..start.col], &self.insertion.covered(count), after].concat()
    }

    /// What comes after some words elsewhere, with those words before it.
    fn words_after(&self, base: &[u8], end: Option<Pos>, own: usize) -> Vec<Match> {
        let last = self.editor.buffer.len();
        let row = self.pos.row;
        let line = |row| self.editor.buffer.line(row).unwrap_or_default();
        let mut places = Vec::new();
        for at in (row..=last).chain(1..row) {
            let text = line(at);
            let mut from = 0;
            while let Some(col) = find(text, base, from) {
                let past = col + base.len();
                let whole = starts_word(text, col) && !continues_word(text, past);
                if whole && (at, col) != (row, own) {
                    places.push(Pos::new(at, past));
                }
                from = col + 1;
            }
        }
        // Words from two lines are nowhere, but the last of them have a place.
        if places.is_empty() {
            places.extend(end.filter(|end| end.col <= line(end.row).len()));
        }
        follow(base, places, line, |_| true)
    }

    /// The lines that start with some text after their indent.
    fn lines_like(&self, typed: &[u8], backward: bool) -> Vec<Match> {
        let mut all = Found::new(backward);
        all.infer = self.inferred(typed).map(str::to_owned);
        let same = self.any_case(self.editor.flag("ignorecase"));
        let like = |line: &[u8]| {
            let head = line.get(..typed.len());
            !line.is_empty() && head.is_some_and(|head| same(head, typed))
        };
        let (own, others) = self.readers(What::Lines);
        let far = |all: &mut Found, name: &[u8], reader: &Reader<'_>| {
            all.fresh = true;
            reader.each(&mut |line| {
                let line = line.trim_blanks();
                if like(line) {
                    all.far(Match::of(line, name));
                }
            });
        };
        let mut others = others.iter().peekable();
        while let Some((_, name, reader)) = others.next_if(|other| Some(other.0) < own) {
            far(&mut all, name, reader);
        }
        if own.is_some() {
            let mut take = |line: &[u8]| {
                let line = line.trim_blanks();
                if like(line) {
                    all.near(line, None, None);
                }
            };
            let start = Pos::new(self.pos.row, self.pos.col - typed.len());
            let around = self.without(typed, start);
            if !backward {
                take(&around);
            }
            let rows = self.other_rows(backward);
            rows.into_iter().for_each(|row| take(self.line(row)));
            if backward {
                take(&around);
            }
        }
        for (_, name, reader) in others {
            far(&mut all, name, reader);
        }
        all.list.into()
    }

    /// The lines that come after a line like this one.
    fn lines_after(&self, line: &[u8], backward: bool) -> Vec<Match> {
        let mut all = Found::new(backward);
        for row in self.other_rows(backward) {
            if self.line(row).trim_blanks() == line && row < self.end() {
                let below = self.line(row + 1).trim_blanks();
                if !below.is_empty() {
                    all.near(below, None, None);
                }
            }
        }
        all.list.into()
    }

    /// The lines other than the cursor's, from there on.
    fn other_rows(&self, backward: bool) -> Vec<usize> {
        let (row, last) = (self.pos.row, self.end());
        match backward {
            true => (1..row).rev().chain((row + 1..=last).rev()).collect(),
            false => (row + 1..=last).chain(1..row).collect(),
        }
    }

    /// Go to another match, and put it in the text if wanted.
    fn go_to(&mut self, by: Move, put: bool) -> Result<()> {
        if self.is_unmatched() {
            let Some(c) = self.insertion.completion.take() else {
                return Ok(());
            };
            return self.complete(c.what, by == Move::Previous);
        }
        let visible = self.visible();
        let Some(c) = &mut self.insertion.completion else {
            return Ok(());
        };
        if visible.is_empty() {
            return Ok(());
        }
        // What was typed comes before the first match and after the last one.
        let count = visible.len();
        let here = c
            .selected
            .and_then(|at| visible.iter().position(|&v| v == at));
        let here = here.map_or(0, |at| at + 1);
        // Measured: a page is two matches less than the list has rows.
        let page = if c.height > 3 {
            c.height - 2
        } else {
            c.height.max(1)
        };
        let there = match by {
            Move::Next => (here + 1) % (count + 1),
            Move::Previous => (here + count) % (count + 1),
            Move::PageDown if here == count => 0,
            Move::PageDown => (here + page).min(count),
            Move::PageUp if here == 0 => count,
            Move::PageUp if here == 1 => 0,
            Move::PageUp => here.checked_sub(page).unwrap_or(1),
        };
        c.selected = there.checked_sub(1).map(|at| visible[at]);
        c.describe();
        let offer = c.selected.map(|at| c.matches[at].offered());
        let text = match c.selected {
            Some(at) => c.matches[at].text.clone(),
            None => c.typed.clone(),
        };
        if put {
            c.shown = c.selected;
            self.complete_with(&text)?;
            self.editor.completed(offer.as_ref());
        }
        Ok(())
    }

    /// End with a match in the text.
    fn accept(&mut self, selected: Option<usize>) -> Result<()> {
        let offer = selected
            .zip(self.insertion.completion.as_ref())
            .map(|(at, c)| c.matches[at].offered());
        if let Some(offer) = offer {
            self.complete_with(&offer.text)?;
            self.editor.completed(Some(&offer));
        }
        self.end_completion(true);
        Ok(())
    }

    /// Take a character away from the text, which can match more then.
    fn shorten(&mut self, text: Vec<u8>) -> Result<()> {
        let count = |text: &[u8]| text.units().count();
        let Some(c) = &mut self.insertion.completion else {
            return Ok(());
        };
        if count(&text) >= count(&c.asked) || matches!(c.what, What::Function(_)) {
            return self.retype(text);
        }
        if c.what == What::Local {
            c.what = What::Words;
        }
        let backward = c.backward;
        c.adding = false;
        c.typed.clone_from(&text);
        self.complete_with(&text)?;
        self.look_up(backward);
        if let Some(c) = &mut self.insertion.completion {
            c.status = "Back at original".into();
        }
        Ok(())
    }

    /// Change what is typed, and list the matches of that.
    fn retype(&mut self, text: Vec<u8>) -> Result<()> {
        if let Some(c) = &mut self.insertion.completion {
            c.typed.clone_from(&text);
            c.shown = None;
        }
        self.complete_with(&text)?;
        self.editor.completed(None);
        if self.insertion.completion.as_ref().is_some_and(|c| c.again) {
            // Measured: with refresh the matches are not for other text, and nothing asks for
            // new ones until a key does.
            self.end_completion(false);
            return Ok(());
        }
        let visible = self.visible();
        if let Some(c) = &mut self.insertion.completion {
            if let Some(at) = c.selected.filter(|at| !visible.contains(at)) {
                let after = visible.iter().find(|&&v| v > at).or(visible.last());
                c.selected = after.copied().or(c.selected);
            }
        }
        Ok(())
    }

    /// Put other text where the one is that is completed.
    fn complete_with(&mut self, text: &[u8]) -> Result<()> {
        let Some(c) = &self.insertion.completion else {
            return Ok(());
        };
        let (start, keys, before) = (c.start, c.keys, c.before.clone());
        let old = self.text_since(start);
        let same = shared(&old, text);
        self.replace_before(&old[same..], &text[same..])?;
        // A repeat of the change types the text, and completes nothing.
        let same = shared(&before, text);
        self.keys.truncate(keys);
        let erased = before[same..].units().count();
        self.keys.extend(vec![Key::Backspace; erased]);
        if same < text.len() {
            let more = text[same..].to_vec();
            match self.insertion.replacing() {
                true => self.keys.extend(more.into_iter().map(Key::Byte)),
                false => self.keys.push(Key::Paste(more)),
            }
        }
        Ok(())
    }

    /// Draw the list of the matches over the text.
    pub(crate) fn draw_matches(&mut self, drawn: &mut Drawn) {
        let visible = self.visible();
        let here = self.pos;
        let Some(c) = &self.insertion.completion else {
            return;
        };
        if self.insertion.prefix.is_some() || !c.list || visible.is_empty() || !self.inserting {
            return;
        }
        let rows = self.rows();
        let (down, _) = self.cell(&rows, here);
        let col = drawn.corner.1 + self.cell(&rows, c.start).1;
        let skip = if here.row == self.top { self.skip } else { 0 };
        let row = drawn.cursor.0 - 1;
        let above = row - down;
        // Measured: at most three rows of the line stay in sight from the cursor's on.
        let below = (above + self.tall(here.row).saturating_sub(skip)).min(row + 3);
        let (bottom, cols) = (drawn.lines.len(), self.screen.1.max(1));
        let most = match self.editor.num("pumheight") {
            0 => usize::MAX,
            most => most,
        };
        let height = visible.len().min(most);
        // Measured: it goes above the line where it does not fit below, with two more rows,
        // and the line is in the lower half of the screen.
        let up = row + height + 2 >= bottom && 2 * row > bottom && above > 0;
        let height = height.min(if up {
            above
        } else {
            bottom.saturating_sub(below)
        });
        if height == 0 {
            return;
        }
        // The columns of the list: the texts, their kinds, and what else there is to say.
        let columns = visible.iter().map(|&at| c.matches[at].columns());
        let mut widths = [0; 3];
        for texts in columns {
            for (width, text) in widths.iter_mut().zip(texts) {
                *width = (*width).max(PLAIN.width(&text));
            }
        }
        let more = |width: usize| width + usize::from(width > 0);
        let whole = widths[0] + more(widths[1]) + more(widths[2]);
        // Measured: the bar beside a list that is longer has a blank before it.
        let bar = usize::from(visible.len() > height);
        let least = self.editor.num("pumwidth");
        let room = cols.saturating_sub(col + bar);
        let (col, width) = match room {
            _ if room >= least => (col, room.min(least.max(whole + 1 + bar))),
            // Only the texts have to be there, and what else there is to say is cut.
            _ if cols > col + widths[0] => (col, cols - col - 1),
            _ => {
                let width = widths[0].min(least).min(cols - bar);
                (cols - bar - width, width)
            }
        };
        let selected = c
            .selected
            .and_then(|at| visible.iter().position(|&v| v == at));
        let looks = [
            Part::Pmenu,
            Part::PmenuSel,
            Part::PmenuSbar,
            Part::PmenuThumb,
        ];
        let [plain, picked, side, held] = looks.map(|part| self.look_of(part));
        let first = scrolled(c.first, selected, height, visible.len());
        let top = if up { above - height } else { below };
        let chosen = |at: usize| Some(at) == selected;
        // Measured: the bar's thumb has at least one row, and it is at an end only for that end.
        let (size, hidden) = (
            (height * height / visible.len()).max(1),
            visible.len() - height,
        );
        let thumb = match hidden {
            0 => 0,
            _ => (first * (height - size) + hidden / 2) / hidden,
        };
        let thumb = thumb..thumb + size;
        for (at, line) in drawn.lines[top..top + height].iter_mut().enumerate() {
            let columns = c.matches[visible[first + at]].columns();
            let (mut text, mut cells, mut start) = (Vec::new(), 0, 0);
            for (column, wide) in columns.iter().zip(widths) {
                if !column.is_empty() && start < width {
                    text.resize(text.len() + start - cells, b' ');
                    text.extend(crate::display::one_row(column, 0, width - start));
                    cells = start + PLAIN.width(column).min(width - start);
                }
                start += more(wide);
            }
            text.resize(text.len() + width - cells, b' ');
            let pad = usize::from(col > 0);
            text.splice(0..0, vec![b' '; pad]);
            let mut piece = dressed(if chosen(first + at) { picked } else { plain }, &text);
            if bar > 0 {
                piece.extend(dressed(if thumb.contains(&at) { held } else { side }, b" "));
            }
            *line = covered(line, col - pad, pad + width + bar, &piece);
        }
        if let Some(c) = &mut self.insertion.completion {
            (c.first, c.height) = (first, height);
            c.place = Some(([height, width, top, col], bar > 0));
        }
    }
}

/// The first match of a list that shows the one that is selected.
fn scrolled(first: usize, selected: Option<usize>, height: usize, count: usize) -> usize {
    let last = count - height;
    let Some(at) = selected else {
        return first.min(last);
    };
    // Measured: up to three others stay in sight on its both sides.
    let near = ((height - 1) / 2).min(3);
    let first = if at >= first + height {
        match at == first + height && near > 0 {
            true => at + 1 + near - height,
            false => at - near,
        }
    } else {
        first.max((at + 1 + near).saturating_sub(height))
    };
    first.min(at.saturating_sub(near)).min(last)
}

/// A row of the screen with something else in some of its cells.
pub(crate) fn covered(row: &[u8], col: usize, width: usize, piece: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(row.len() + piece.len());
    let (mut rest, mut used) = (row, 0);
    // How the row's text looks where the piece ends.
    let mut look: &[u8] = b"";
    let mut done = false;
    while let Some(unit) = rest.units().next() {
        if rest.starts_with(b"\x1b[") {
            let end = rest
                .iter()
                .position(|&b| b == b'm')
                .map_or(rest.len(), |at| at + 1);
            look = &rest[..end];
            if used <= col || done {
                out.extend_from_slice(look);
            }
            rest = &rest[end..];
            continue;
        }
        let cells = PLAIN.cells(unit, used);
        let past = used + cells;
        if !done && past > col {
            out.resize(out.len() + col.saturating_sub(used), b' ');
        }
        if !done && past > col + width {
            out.extend(b"\x1b[m");
            out.extend(piece);
            out.extend_from_slice(look);
            done = true;
            if used < col + width {
                out.resize(out.len() + past - col - width, b' ');
                (rest, used) = (&rest[unit.width()..], past);
                continue;
            }
        }
        if past <= col || done {
            out.extend_from_slice(&rest[..unit.width()]);
        }
        (rest, used) = (&rest[unit.width()..], past);
    }
    if !done {
        out.resize(out.len() + col.saturating_sub(used), b' ');
        out.extend(b"\x1b[m");
        out.extend(piece);
    }
    out
}

/// The matches so far, each once.
struct Found {
    list: VecDeque<Match>,
    known: HashSet<Vec<u8>>,
    backward: bool,
    /// Where the last one is, and whether the next one is the first of its file.
    last: usize,
    fresh: bool,
    /// What is typed, if the matches take its case.
    infer: Option<String>,
}

/// A text with the case of what is typed: Vim's reference manual, infercase.
fn with_case(text: &[u8], typed: &str) -> Option<Vec<u8>> {
    let letters: Vec<char> = from_utf8(text).ok()?.chars().collect();
    let like: Vec<char> = typed.chars().collect();
    let pairs = || like.iter().zip(&letters);
    // Measured: one that is shorter does not need a letter before the one that differs.
    let short = letters.len() < like.len();
    let small = pairs().any(|(a, b)| a.is_lowercase() && b.is_uppercase());
    let mut before = false;
    let large = !like.iter().any(|c| c.is_lowercase())
        && pairs().any(|(a, b)| {
            (std::mem::replace(&mut before, a.is_alphabetic()) || short)
                && a.is_uppercase()
                && b.is_lowercase()
        });
    // Another word of a thesaurus does not start with what is typed.
    let same = letters.len() >= like.len()
        && pairs().all(|(a, b)| a == b || a.to_lowercase().eq(b.to_lowercase()));
    let from = if same { like.len() } else { 0 };
    let rest: String = letters[from..].iter().collect();
    let rest = match (small, large) {
        (true, _) => rest.to_lowercase(),
        (_, true) => rest.to_uppercase(),
        _ => rest,
    };
    let head = if same { typed } else { "" };
    Some([head, &rest].concat().into_bytes())
}

/// Some matches, of which the first is the first one of its file.
fn first_marked(words: Vec<Match>) -> Vec<(Match, bool)> {
    let words = words.into_iter().enumerate();
    words.map(|(at, word)| (word, at == 0)).collect()
}

fn spelled(words: Vec<Vec<u8>>) -> Vec<(Match, bool)> {
    let word = |text| Match {
        text,
        ..Match::default()
    };
    first_marked(words.into_iter().map(word).collect())
}

/// What comes after some places, with a text before it that is there already.
/// A line says whether the one below it is of the same text.
fn follow<'a>(
    base: &[u8],
    places: Vec<Pos>,
    line: impl Fn(usize) -> &'a [u8],
    joins: impl Fn(usize) -> bool,
) -> Vec<Match> {
    let mut all = Found::new(false);
    for at in places {
        let mut onward = goes_on(line(at.row), at.col, false);
        let below = onward.is_none();
        if below && joins(at.row) {
            onward = goes_on(line(at.row + 1), 0, true);
        }
        if let Some((more, to)) = onward {
            let place = Pos::new(at.row + usize::from(below), to);
            let spaced = base.last().is_some_and(|&b| b == b' ' || b == b'\t');
            let gap: &[u8] = if below && !spaced { b" " } else { b"" };
            all.near(&[base, gap, more].concat(), None, Some(place));
            if let Some(found) = all.list.back_mut().filter(|m| m.end == Some(place)) {
                found.below = below;
            }
        }
    }
    all.list.into()
}

impl Found {
    fn new(backward: bool) -> Self {
        Self {
            list: VecDeque::new(),
            known: HashSet::new(),
            backward,
            last: 0,
            fresh: false,
            infer: None,
        }
    }
    /// The text of a match, if it is a new one.
    fn taken(&mut self, text: &[u8]) -> Option<Vec<u8>> {
        // Without a copy for one that is known, as most are.
        if self.infer.is_none() && self.known.contains(text) {
            return None;
        }
        let typed = self.infer.as_ref();
        let text = typed
            .and_then(|typed| with_case(text, typed))
            .unwrap_or(text.to_vec());
        self.known.insert(text.clone()).then_some(text)
    }

    /// Add one of the text that is edited, in the order that it is read.
    fn near(&mut self, text: &[u8], file: Option<Vec<u8>>, end: Option<Pos>) {
        let Some(text) = self.taken(text) else {
            return;
        };
        let found = Match {
            text,
            file,
            end,
            ..Match::default()
        };
        if self.backward {
            self.list.push_front(found);
            self.last = 0;
        } else {
            self.list.push_back(found);
            self.last = self.list.len() - 1;
        }
    }

    /// Add those of other places.
    fn take(&mut self, words: Vec<(Match, bool)>) {
        for (found, fresh) in words {
            self.fresh |= fresh;
            self.far(found);
        }
    }

    /// Add one of another file, which is always read from its start.
    fn far(&mut self, found: Match) {
        let Some(text) = self.taken(&found.text) else {
            return;
        };
        // Measured: backward, the first one of a file goes before the last one that was
        // found, and the others after it.
        let before = std::mem::take(&mut self.fresh) && self.backward || self.list.is_empty();
        let at = self.last + usize::from(!before);
        self.list.insert(at, Match { text, ..found });
        self.last = at;
    }
}

trait Blanks {
    /// A line without its indent.
    fn trim_blanks(&self) -> &Self;
}

impl Blanks for [u8] {
    fn trim_blanks(&self) -> &Self {
        &self[self
            .iter()
            .take_while(|&&b| b == b' ' || b == b'\t')
            .count()..]
    }
}

/// The class of the character at a place: 2 and more are those of words.
fn class_at(line: &[u8], at: usize) -> (u16, usize) {
    match line.get(at) {
        None => (0, 0),
        Some(&b) if b.is_ascii() => (class(b.into()), 1),
        Some(_) => match line[at..].units().next() {
            Some(unit) => (unit.scalar().map_or(1, class), unit.width()),
            None => (0, 0),
        },
    }
}

fn class_before(line: &[u8], at: usize) -> u16 {
    match at {
        0 => 0,
        _ => class_at(line, prev(line, at)).0,
    }
}

fn starts_word(line: &[u8], at: usize) -> bool {
    let own = class_at(line, at).0;
    own > 1 && class_before(line, at) != own
}

fn continues_word(line: &[u8], at: usize) -> bool {
    let own = class_at(line, at).0;
    own > 1 && class_before(line, at) == own
}

/// Where the word starts that ends at the end of some text.
fn word_start(text: &[u8]) -> usize {
    let mut at = text.len();
    while at > 0 && class_before(text, at) > 1 {
        at = prev(text, at);
        if class_before(text, at) != class_at(text, at).0 {
            break;
        }
    }
    at
}

/// What comes at a place up to the end of the next word, or of the line, and where that ends.
/// It is on the line below.
fn goes_on(line: &[u8], at: usize, below: bool) -> Option<(&[u8], usize)> {
    let indent = line.len() - line.trim_blanks().len();
    let at = if below { indent } else { at };
    let to = first_word(line, at).map_or(line.len(), |(_, to)| to);
    (at < to).then(|| (&line[at..to], to))
}

fn word_end(line: &[u8], at: usize) -> usize {
    let (own, mut width) = class_at(line, at);
    let mut end = at;
    loop {
        end += width;
        let (class, more) = class_at(line, end);
        if class != own || more == 0 {
            return end;
        }
        width = more;
    }
}

/// The first word at a place or after it.
fn first_word(line: &[u8], mut at: usize) -> Option<(usize, usize)> {
    loop {
        let (class, width) = class_at(line, at);
        if width == 0 {
            return None;
        }
        if class > 1 {
            return Some((at, word_end(line, at)));
        }
        at += width;
    }
}

/// Where a text that is not empty comes next in a line.
fn find(line: &[u8], text: &[u8], from: usize) -> Option<usize> {
    let first = text.first()?;
    let mut at = from;
    loop {
        at += line.get(at..)?.iter().position(|b| b == first)?;
        if line[at..].starts_with(text) {
            return Some(at);
        }
        at += 1;
    }
}

/// The words of a line that start with some text and have two characters at least.
fn find_words(
    line: &[u8],
    typed: &[u8],
    exact: bool,
    same: &impl Fn(&[u8], &[u8]) -> bool,
    out: &mut Vec<(usize, usize)>,
) {
    let mut at = 0;
    if exact && !typed.is_empty() {
        while let Some(found) = find(line, typed, at) {
            at = found;
            if !starts_word(line, at) {
                at += next(typed, 0);
                continue;
            }
            let end = word_end(line, at);
            if end >= at + typed.len() && next(line, at) < end {
                out.push((at, end));
            }
            at = end;
        }
        return;
    }
    while let Some((from, to)) = first_word(line, at) {
        let head = line.get(from..from + typed.len());
        if next(line, from) < to && to - from >= typed.len() && head.is_some_and(|h| same(h, typed))
        {
            out.push((from, to));
        }
        at = to;
    }
}

/// Whether a character can go on with what is completed.
fn continues(what: What, character: &[u8]) -> bool {
    let class = class_at(character, 0).0;
    match what {
        What::Words
        | What::Local
        | What::Dictionary
        | What::Thesaurus
        | What::Tags
        | What::Patterns
        | What::Defined => class > 1,
        What::Lines => character.first().is_some_and(|b| !b.is_ascii_control()),
        What::Files | What::Commands => character.first().is_some_and(in_name),
        What::Spelling => false,
        What::Function(_) => class > 0 && character.first().is_some_and(|b| !b.is_ascii_control()),
    }
}

/// How much two texts have in common at their start, in whole characters.
fn shared(a: &[u8], b: &[u8]) -> usize {
    let mut same = 0;
    for (x, y) in a.units().zip(b.units()) {
        if x != y {
            break;
        }
        same += x.width();
    }
    same
}

fn common(matches: &[Match]) -> Vec<u8> {
    let Some((first, rest)) = matches.split_first() else {
        return Vec::new();
    };
    let len = rest.iter().fold(first.text.len(), |len, found| {
        shared(&first.text[..len], &found.text)
    });
    first.text[..len].to_vec()
}

/// The names of the files that start with some text.
fn files(editor: &bu_lines::Editor, typed: &[u8]) -> Vec<Match> {
    let at = typed
        .iter()
        .rposition(|&b| b == b'/')
        .map_or(0, |at| at + 1);
    let (folder, start) = typed.split_at(at);
    let names = editor.files_in(folder, start);
    let whole = |name: Vec<u8>| Match {
        text: [folder, &name].concat(),
        ..Match::default()
    };
    names.into_iter().map(whole).collect()
}
