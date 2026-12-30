use super::{
    compile, dfa, find_byte, needles::Needles, prefix::find_last_byte, Assert, Error, Inst, Regex,
};
use std::ops::Range;

/// One search program and a bounded transition cache for whole records.
pub struct Union {
    pub(super) regex: Regex,
    /// A search of many lines at a time can start with these.
    pub(super) needles: Option<Needles>,
}

/// The line of BLOCK that PLACE is in or at the end of, where FROM is where that
/// line or one before it starts.
fn around(block: &[u8], from: usize, place: usize) -> Range<usize> {
    let start = find_last_byte(&block[from..place], b'\n');
    let end = find_byte(&block[place..], b'\n');
    let start = start.map_or(from, |i| from + i + 1);
    start..end.map_or(block.len(), |i| place + i)
}

impl Union {
    /// The first line of BLOCK that may have a match, without its LF. FROM is
    /// where a line starts, and every line is a record of its own. Asking for
    /// the match in the line costs no more than being sure of it here.
    pub fn candidate(&self, block: &[u8], from: usize) -> Result<Option<Range<usize>>, Error> {
        match self.needles.as_ref().filter(|_| block.ends_with(b"\n")) {
            Some(needles) if from < block.len() => {
                let place = needles.find(&self.regex.0, block, from);
                Ok(place.map(|(place, _)| around(block, from, place)))
            }
            _ => self.line(block, from),
        }
    }

    /// The first line of BLOCK with a match, without its LF. FROM is where a
    /// line starts, and every line is a record of its own.
    pub fn line(&self, block: &[u8], from: usize) -> Result<Option<Range<usize>>, Error> {
        let mut start = from;
        if let Some(needles) = self.needles.as_ref().filter(|_| block.ends_with(b"\n")) {
            // Lines with a needle but no match cost more than a search that
            // looks at every byte, if there are many.
            let mut wrong = 0;
            // The needle can be what every match begins with, which is not looked for again.
            let begins = self.regex.leading().filter(|prefix| needles.is(prefix));
            while wrong < 16 || start - from > 256 * wrong {
                let Some((place, sure)) = needles.find(&self.regex.0, block, start) else {
                    return Ok(None);
                };
                let line = around(block, start, place);
                let text = &block[line.clone()];
                let matches = sure
                    || match begins {
                        Some(prefix) => self.regex.follows(prefix, text, place - line.start),
                        None => self.is_match_bytes(text)?,
                    };
                if matches {
                    return Ok(Some(line));
                }
                wrong += 1;
                start = line.end + 1;
            }
        }
        if start >= block.len() {
            return Ok(None);
        }
        if let Some(place) = self.regex.ask(|scanner, p| scanner.line(p, block, start)) {
            return Ok(place.map(|place| around(block, start, place)));
        }
        while start < block.len() {
            let line = around(block, start, start);
            if self.find_at_bytes(&block[line.clone()], 0)?.is_some() {
                return Ok(Some(line));
            }
            start = line.end + 1;
        }
        Ok(None)
    }

    /// How many lines of BLOCK have a match. It ends at an LF.
    pub fn count(&self, block: &[u8]) -> Result<usize, Error> {
        let (mut from, mut count) = (0, 0);
        // Where the last few that were found start.
        let mut mark = 0;
        let mut needles = self.needles.as_ref();
        while from < block.len() {
            // Where most lines match, the search for the next one costs more than a look
            // at every byte.
            let many = count % 16 == 0 && count > 0 && from - mark < 256 * 16;
            if let Some(list) = needles.filter(|list| many && list.counts()) {
                let (more, next) = list.count(&block[from..]);
                count += more;
                from += next;
                needles = None;
            }
            needles = needles.filter(|list| !many || !list.slow());
            let rest = &block[from..];
            if needles.is_none() {
                if let Some(rest) = self.regex.ask(|scanner, p| scanner.count(p, rest)) {
                    return Ok(count + rest);
                }
            }
            if count % 16 == 0 {
                mark = from;
            }
            let Some(line) = self.line(block, from)? else {
                break;
            };
            count += 1;
            from = line.end + 1;
        }
        Ok(count)
    }

    /// A search with back-references can fail, when it takes too many steps.
    pub fn has_backrefs(&self) -> bool {
        self.regex.0.backrefs
    }

    /// Search the original record so assertions can inspect malformed neighbors.
    pub fn find_at_bytes(&self, text: &[u8], from: usize) -> Result<Option<Range<usize>>, Error> {
        let p = &self.regex.0;
        if from > text.len() {
            return Err(Error::Offset);
        }
        if p.fragments {
            if p.backrefs {
                return Ok(super::capture::search(p, text, from, (true, true))?
                    .and_then(|mut slots| slots[0].take()));
            }
            return Ok(dfa::fragments(p, text, from));
        }
        self.regex.find_at_bytes(text, from)
    }

    /// Whether TEXT has a match, which can take far less than finding it.
    pub fn is_match_bytes(&self, text: &[u8]) -> Result<bool, Error> {
        let p = &self.regex.0;
        if p.fragments && !p.backrefs {
            return Ok(dfa::fragments(p, text, 0).is_some());
        }
        self.regex.is_match_bytes(text)
    }

    /// Whether a match starts at AT, and how many bytes were read to tell.
    pub fn starts_at(&self, text: &[u8], at: usize) -> Result<(bool, usize), Error> {
        if let Some(answer) = self.regex.ask(|scanner, p| scanner.starts(p, text, at)) {
            return Ok(answer);
        }
        let found = self.find_at_bytes(text, at)?;
        Ok((
            found.is_some_and(|found| found.start == at),
            text.len() - at,
        ))
    }

    pub fn find_in_chunk(
        &self,
        text: &str,
        from: usize,
        edges: (bool, bool),
    ) -> Result<Option<Range<usize>>, Error> {
        if edges != (true, true) {
            return self.regex.find_in_chunk(text, from, edges);
        }
        self.find_at_bytes(text.as_bytes(), from)
    }
}

impl Regex {
    pub fn has_backrefs(&self) -> bool {
        self.0.backrefs
    }

    /// Whether every match starts where a line does.
    pub fn is_anchored(&self) -> bool {
        let mut insts = self.0.insts.iter();
        let first = insts.find(|inst| !matches!(inst, Inst::Save(_)));
        matches!(first, Some(Inst::Assert(Assert::LineStart)))
    }

    /// Mandatory initial run of literals, and whether it is the entire language.
    /// Stop at the first branch, even if both arms might share more text.
    pub fn literal_prefix(&self) -> (String, bool) {
        let mut prefix = String::new();
        let mut literal = true;
        for inst in &self.0.insts {
            match inst {
                Inst::Save(_) | Inst::Reset(_) => {}
                Inst::Assert(_) => literal = false,
                Inst::Rune(bu_bytes::Unit::Scalar(c)) => prefix.push(*c),
                Inst::Match => return (prefix, literal),
                _ => break,
            }
        }
        (prefix, false)
    }

    /// Combine separately parsed alternatives for a leftmost-longest search.
    /// Capture slots are local to an arm (including backreference numbers).
    /// Save/restore on Split isolates them, so storage is the maximum, not sum.
    pub fn union(parts: Vec<Self>, word: bool, exact: bool) -> Result<Union, Error> {
        let first = parts.first().ok_or(Error::Pattern)?;
        let mut p = compile::parse(
            b"",
            super::Options {
                charset: first.0.charset,
                icase: first.0.icase,
                word_edges: first.0.word_edges,
                latin1_icase: first.0.latin1_icase,
                newline: first.0.newline,
                newline_in_sets: !first.0.sets_stop,
                ..Default::default()
            },
            false,
        )?;
        p.insts.clear();
        let bounds = if exact {
            Some((Assert::TextStart, Assert::TextEnd))
        } else if word {
            Some((Assert::AfterNonWord, Assert::BeforeNonWord))
        } else {
            None
        };
        if let Some((start, _)) = bounds {
            p.insts.push(Inst::Assert(start));
        }
        let mut exits = Vec::new();
        let count = parts.len();
        p.nsub = parts.iter().map(|part| part.0.nsub).max().unwrap_or(0);
        for (i, Regex(mut arm, _)) in parts.into_iter().enumerate() {
            if arm.charset != p.charset
                || arm.word_edges != p.word_edges
                || arm.latin1_icase != p.latin1_icase
                || arm.icase != p.icase
                || arm.newline != p.newline
                || arm.sets_stop != p.sets_stop
            {
                return Err(Error::Pattern);
            }
            if p.insts.len() + arm.insts.len() + 3 > u32::MAX as usize {
                return Err(Error::Limit);
            }
            let pc = p.insts.len() as u32;
            if i + 1 < count {
                p.insts
                    .push(Inst::Split(pc + 1, pc + 1 + arm.insts.len() as u32));
            }
            let offset = p.insts.len() as u32;
            for inst in &mut arm.insts {
                if p.word_edges == super::WordEdges::Grep
                    && matches!(inst, Inst::Rune(bu_bytes::Unit::Invalid(_)))
                {
                    p.fragments = true;
                }
                compile::targets(inst, |j| j + offset);
                match inst {
                    Inst::Bracket(index) => *index += p.brackets.len() as u32,
                    // The slots of the loops follow those of all groups.
                    Inst::Save(k) if *k as usize > 2 * arm.nsub + 1 => {
                        *k += 2 * (p.nsub - arm.nsub) as u32;
                    }
                    _ => {}
                }
            }
            p.brackets.append(&mut arm.brackets);
            p.backrefs |= arm.backrefs;
            p.rounds = p.rounds.max(arm.rounds);
            p.resets |= arm.resets;
            p.insts.append(&mut arm.insts);
            exits.push(p.insts.len() - 1);
        }
        // Both the DFA and the reverse candidate search need a single Match.
        for exit in exits {
            p.insts[exit] = Inst::Jmp(p.insts.len() as u32);
        }
        if let Some((_, end)) = bounds {
            p.insts.push(Inst::Assert(end));
        }
        p.insts.push(Inst::Match);
        Ok(Union {
            needles: Needles::new(&p),
            regex: Self::from_prog(p),
        })
    }
}

#[test]
fn lines_are_counted_as_they_are_found() {
    let mut x = 1u64;
    let mut most = 0;
    for pattern in [
        "e",
        "ab|x",
        "e$",
        "^a",
        "",
        "b*",
        "[0-9]{2}-",
        "Ab[0-9]",
        r"\<ab\>",
        "abcabcabcabcabc",
        "a.*x",
        "é",
    ] {
        for icase in [false, true] {
            let options = super::Options {
                icase,
                word_edges: super::WordEdges::Grep,
                ..Default::default()
            };
            let re = Regex::new(pattern, options).unwrap();
            let re = Regex::union(vec![re], false, false).unwrap();
            for round in 0..200 {
                let mut text = Vec::new();
                while text.len() < 40 * round {
                    x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
                    let kinds = [4, 9, 16][round % 3];
                    let piece = ["e", "\n", "Ab", "x\n", " ", "a", "É", "12-", "\u{b}"];
                    let place = (x >> 33) as usize % kinds;
                    text.extend_from_slice(piece.get(place).unwrap_or(&"zz zz ").as_bytes());
                }
                text.push(b'\n');
                let lines = text.split_inclusive(|&b| b == b'\n');
                let hit = |line: &&[u8]| re.is_match_bytes(line.strip_suffix(b"\n").unwrap());
                let expected = lines.filter(|line| hit(line).unwrap()).count();
                assert_eq!(re.count(&text), Ok(expected), "{pattern} {icase} {round}");
                most = most.max(expected);
            }
        }
    }
    assert!(most > 1000);
}
