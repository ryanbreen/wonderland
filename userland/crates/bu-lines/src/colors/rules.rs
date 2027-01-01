//! `:syntax` with rules of the user's own: Vim's reference manual, syntax.txt, from
//! :syn-define on. What it lists and what it says to what is wrong is measured.
use super::{lower, word, FINE, KINDS, NO_ITEMS, NO_NAME, NO_PART};
use crate::{
    pattern::{self, Outer},
    plugins::Part,
    syntax::own::{Cluster, Groups, Item, Offsets, Piece, Rules, Traits, Wanted, Word, ALL, NAMES},
    value::Value,
    Editor, Result, WRITE,
};
use std::{io::Write, path::PathBuf, rc::Rc};

const BAD: &str = "E475: Invalid argument: %s";
const FEW_PARTS: &str = "E399: Not enough arguments: syntax region %s";
const NO_CLUSTER: &str = "E391: No such syntax cluster: %s";
const NO_CLUSTER_LIST: &str = "E392: No such syntax cluster: %s";
const NOT_CONTAINS: &str = "E395: Contains argument not accepted here";
const NOT_ALLOWED: &str = "E407: %s not allowed here";
const NOT_FIRST: &str = "E408: %s must be first in contains list";
const EMPTY: &str = "E406: Empty argument: %s";
const GARBAGE: &str = "E402: Garbage after pattern: %s";
const ILLEGAL: &str = "E390: Illegal argument: %s";
const ILLEGAL_SYNC: &str = "E404: Illegal arguments: %s";
const NO_FILE: &str = "E484: Can't open file %s";
const BAD_NAME: &[u8] = b"W18: Invalid character in group name";
/// How many files can come with :syntax include.
const MOST_FILES: usize = 999;
/// How long the name of a group can be.
const LONGEST_NAME: usize = 200;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Word,
    Match,
    Region,
}

fn blanks(text: &[u8]) -> &[u8] {
    text.trim_ascii_start()
}
fn at_end(text: &[u8]) -> bool {
    text.first().is_none_or(u8::is_ascii_whitespace)
}
/// The letters at the start, in lower case, and what comes after them.
fn letters(text: &[u8]) -> (String, &[u8]) {
    let end = text.iter().take_while(|b| b.is_ascii_alphabetic()).count();
    (lower(&text[..end]), &text[end..])
}
/// Whether a name in a list stands for all that it matches.
fn is_pattern(name: &[u8]) -> bool {
    name.iter().any(|b| b"\\[*^$~".contains(b))
        || name.windows(2).any(|pair| pair == b".*" || pair == b".\\")
}

/// The kinds of words that a name of a group in Vim's files stands for, such as cComment.
fn kind_named(name: &str) -> Option<u8> {
    let name = name.to_ascii_lowercase();
    let own = KINDS.iter().map(|own| (own.0, own.1));
    let own = own.chain(FINE.iter().map(|own| (own.0, own.1)));
    let own = own.filter(|(_, own)| name.ends_with(&own.to_ascii_lowercase()));
    let kind = own.max_by_key(|(_, own)| own.len()).map(|own| own.0);
    kind.or_else(|| name.ends_with("quote").then_some(b'S'))
}

impl Editor {
    /// The rules of the text, to change them.
    fn rules_mut(&mut self) -> &mut Rules {
        self.buffer.colors_changed();
        // Folds can follow them.
        self.settings.version += 1;
        let rules = Rc::make_mut(self.buffer.rules.get_or_insert_with(Rc::default));
        rules.changed();
        rules
    }
    fn has_rules(&self) -> bool {
        let rules = self.buffer.rules.as_ref();
        rules.is_some_and(|rules| !rules.is_empty() || !rules.clusters.is_empty())
    }
    /// What the text is colored for: a language, or only the rules of the user's own.
    pub fn colored(&self) -> Option<&str> {
        let rules = self.buffer.rules.as_ref();
        let own = rules.is_some_and(|rules| !rules.is_empty());
        self.language().or(own.then_some(""))
    }

    /// The commands of `:syntax` for rules.
    pub(super) fn syntax_rule(
        &mut self,
        part: &[u8],
        args: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        match part {
            b"keyword" => self.keyword(args),
            b"match" => self.match_rule(args),
            b"region" => self.region_rule(args),
            b"cluster" => self.cluster_rule(args),
            b"include" => self.include(args, out),
            b"case" | b"conceal" | b"foldlevel" | b"spell" => self.choice(part, args, out),
            b"iskeyword" => {
                if args.is_empty() {
                    let own = self.buffer.rules.as_ref();
                    let own = own.and_then(|rules| rules.iskeyword.clone());
                    let text = own.map_or(b"not set".to_vec(), |own| own);
                    return self.tell_rules(&[b"syntax iskeyword ", &text[..]].concat(), out);
                }
                let own = (!args.eq_ignore_ascii_case(b"clear")).then(|| args.to_vec());
                self.rules_mut().iskeyword = own;
                Ok(())
            }
            _ => Err(self.blame(part, NO_PART)),
        }
    }
    fn tell_rules(&mut self, text: &[u8], out: &mut dyn Write) -> Result<()> {
        out.write_all(&[text, b"\n"].concat()).map_err(|_| WRITE)
    }
    /// What `:syntax case`, `conceal`, `foldlevel`, and `spell` say for the rules after them.
    fn choice(&mut self, part: &[u8], args: &[u8], out: &mut dyn Write) -> Result<()> {
        let names: &[&str] = match part {
            b"case" => &["match", "ignore"],
            b"conceal" => &["off", "on"],
            b"foldlevel" => &["start", "minimum"],
            _ => &["default", "toplevel", "notoplevel"],
        };
        let (name, rest) = word(args);
        if name.is_empty() {
            let rules = self.buffer.rules.as_ref();
            let at = rules.map_or(0, |rules| match part {
                b"case" => rules.icase.into(),
                b"conceal" => rules.conceal.into(),
                b"foldlevel" => rules.minimum.into(),
                _ => usize::from(rules.spell),
            });
            let text = [b"syntax ", part, b" ", names[at].as_bytes()].concat();
            return self.tell_rules(&text, out);
        }
        let at = names.iter().position(|own| *own == lower(name));
        let at = at.ok_or_else(|| self.blame(name, ILLEGAL))?;
        let rules = self.rules_mut();
        match part {
            b"case" => rules.icase = at > 0,
            b"conceal" => rules.conceal = at > 0,
            b"foldlevel" => rules.minimum = at > 0,
            _ => rules.spell = at as u8,
        }
        match part == b"foldlevel" && !rest.is_empty() {
            true => Err(self.blame(rest, ILLEGAL)),
            false => Ok(()),
        }
    }

    /// The group that a rule is for, which the first word names.
    fn group_of<'a>(&mut self, args: &'a [u8]) -> Result<(&'a [u8], &'a [u8])> {
        let (name, rest) = word(args);
        if name.is_empty() || rest.is_empty() {
            return Err(self.blame(args, BAD));
        }
        Ok((name, rest))
    }
    fn group_for(&mut self, name: &[u8]) -> Result<usize> {
        if name.len() > LONGEST_NAME {
            return Err("E1249: Highlight group name too long");
        }
        if !name.iter().all(|b| b.is_ascii_graphic()) {
            return Err("E669: Unprintable character in group name");
        }
        let fits = |b: &u8| b.is_ascii_alphanumeric() || b"_.-".contains(b);
        if !name.iter().all(fits) {
            self.keep_message(BAD_NAME);
        }
        Ok(self.colors.group(&String::from_utf8_lossy(name)))
    }
    fn cluster_at(&mut self, name: &[u8]) -> usize {
        let name = String::from_utf8_lossy(name).into_owned();
        let rules = self.rules_mut();
        let same = |own: &Rc<Cluster>| own.name.eq_ignore_ascii_case(&name);
        rules.clusters.iter().position(same).unwrap_or_else(|| {
            let list = Vec::new();
            rules.clusters.push(Rc::new(Cluster { name, list }));
            rules.clusters.len() - 1
        })
    }
    fn cluster_named(&self, name: &[u8]) -> Option<usize> {
        let rules = self.buffer.rules.as_ref()?;
        let same = |own: &Rc<Cluster>| own.name.as_bytes().eq_ignore_ascii_case(name);
        rules.clusters.iter().position(same)
    }

    /// The groups after an =, where `rest` starts with the name of the option. Returns them
    /// with the kinds of words in code that they stand for.
    fn list_of(&mut self, rest: &mut &[u8], name: usize, next: bool) -> Result<(Groups, [u64; 4])> {
        let whole = *rest;
        *rest = blanks(&rest[name..]);
        let Some(after) = rest.strip_prefix(b"=") else {
            return Err("");
        };
        *rest = blanks(after);
        if rest.is_empty() {
            return Err(self.blame(whole.trim_ascii_end(), EMPTY));
        }
        let mut names = Vec::new();
        loop {
            let end = rest
                .iter()
                .position(|b| b.is_ascii_whitespace() || *b == b',');
            let (name, after) = rest.split_at(end.unwrap_or(rest.len()));
            if !name.is_empty() {
                names.push(name);
            }
            *rest = blanks(after);
            match rest.strip_prefix(b",") {
                Some(after) if !blanks(after).is_empty() => *rest = blanks(after),
                Some(_) => *rest = b"",
                None => break,
            }
        }
        let mut list = Vec::new();
        let mut shape: Option<fn(Vec<Wanted>) -> Groups> = None;
        let mut kinds = [0_u64; 4];
        let add = |kinds: &mut [u64; 4], kind: u8| {
            kinds[usize::from(kind) / 64] |= 1 << (kind % 64);
        };
        for (n, name) in names.into_iter().enumerate() {
            let special: Option<fn(Vec<Wanted>) -> Groups> = match name {
                b"ALL" | b"ALLBUT" => Some(Groups::AllBut),
                b"TOP" => Some(Groups::Top),
                b"CONTAINED" => Some(Groups::Contained),
                _ => None,
            };
            if special.is_some() {
                if next {
                    return Err(self.blame(name, NOT_ALLOWED));
                }
                if n > 0 {
                    return Err(self.blame(name, NOT_FIRST));
                }
                shape = special;
                continue;
            }
            let cluster = name.strip_prefix(b"@");
            let plain = cluster.unwrap_or(name);
            if !is_pattern(name) {
                match cluster {
                    Some(name) => list.push(Wanted::Cluster(self.cluster_at(name))),
                    None => {
                        list.push(Wanted::Group(self.group_for(name)?));
                        let kind = kind_named(&String::from_utf8_lossy(name));
                        kind.into_iter().for_each(|kind| add(&mut kinds, kind));
                    }
                }
                continue;
            }
            let pattern = [b"^", plain, b"$"].concat();
            let re = match self.script_pattern(&pattern, true) {
                Ok(re) => re,
                Err(_) => return Err(self.blame(name, "E409: Unknown group name: %s")),
            };
            let fits = |name: &str| matches!(re.find_text(name.as_bytes(), 0), Ok(Some(_)));
            let before = list.len();
            match cluster {
                Some(_) => {
                    let rules = self.buffer.rules.as_ref();
                    let all = rules.map_or(&[][..], |rules| &rules.clusters);
                    let all = all.iter().enumerate().rev();
                    let all = all.filter(|(_, own)| fits(&own.name));
                    list.extend(all.map(|(at, _)| Wanted::Cluster(at)));
                }
                None => {
                    let all = self.colors.groups.iter().enumerate().rev();
                    let all = all.filter(|(_, own)| fits(&own.name));
                    list.extend(all.map(|(at, _)| Wanted::Group(at)));
                    // The names that the groups of the language have in Vim.
                    let language = self.language().unwrap_or_default();
                    let own = KINDS.iter().map(|own| (own.0, own.1));
                    for (kind, name) in own.chain(FINE.iter().map(|own| (own.0, own.1))) {
                        if fits(name) || !language.is_empty() && fits(&format!("{language}{name}"))
                        {
                            add(&mut kinds, kind);
                        }
                    }
                }
            }
            if list.len() == before && kinds == [0; 4] {
                return Err(self.blame(name, "E409: Unknown group name: %s"));
            }
        }
        match shape {
            None => Ok((Groups::These(list), kinds)),
            Some(shape) => {
                let groups = shape(list);
                let kinds = match groups {
                    Groups::AllBut(_) => kinds.map(|bits| !bits),
                    _ => [0; 4],
                };
                Ok((groups, kinds))
            }
        }
    }

    /// Take the options at the start of some arguments. `whole` is what a message says.
    fn options(
        &mut self,
        kind: Kind,
        rest: &mut &[u8],
        item: &mut Item,
        whole: &[u8],
    ) -> Result<()> {
        loop {
            *rest = blanks(rest);
            let (name, after) = letters(rest);
            let sign = blanks(after).starts_with(b"=");
            let length = name.len();
            let traits = &mut item.traits;
            let flag = match &name[..] {
                "contained" => &mut traits.contained,
                "transparent" => &mut traits.transparent,
                "conceal" => &mut traits.conceal,
                "skipwhite" => &mut traits.skipwhite,
                "skipnl" => &mut traits.skipnl,
                "skipempty" => &mut traits.skipempty,
                "oneline" => &mut item.oneline,
                "concealends" => &mut item.concealends,
                "fold" if kind != Kind::Word => &mut item.fold,
                "display" if kind != Kind::Word => &mut item.display,
                "extend" if kind != Kind::Word => &mut item.extend,
                "keepend" if kind != Kind::Word => &mut item.keepend,
                "excludenl" if kind != Kind::Word => &mut item.excludenl,
                "cchar" if after.starts_with(b"=") => {
                    let text = &after[1..];
                    let first = std::str::from_utf8(text).ok();
                    let first = first.and_then(|text| text.chars().next());
                    let sign = first.filter(|c| !c.is_control() && !c.is_whitespace());
                    let sign = sign.ok_or("E844: Invalid cchar value")?;
                    *rest = &text[sign.len_utf8()..];
                    if !at_end(rest) {
                        return Err(self.blame(whole, BAD));
                    }
                    traits.sign = Some(sign);
                    continue;
                }
                "contains" | "containedin" | "nextgroup" if sign || at_end(after) => {
                    if name == "contains" && kind == Kind::Word {
                        return Err(NOT_CONTAINS);
                    }
                    let (list, kinds) = match self.list_of(rest, length, name == "nextgroup") {
                        Err("") => return Err(self.blame(whole, BAD)),
                        list => list?,
                    };
                    // Measured: the first one of each counts.
                    match &name[..] {
                        "contains" if item.contains.is_none() => item.contains = Some(list),
                        "containedin" if item.traits.within.is_none() => {
                            (item.traits.within, item.traits.kinds) = (Some(list), kinds);
                        }
                        "nextgroup" if item.traits.next.is_none() => item.traits.next = Some(list),
                        _ => {}
                    }
                    continue;
                }
                "grouphere" | "groupthere" if kind == Kind::Match && at_end(after) => {
                    return Err("E393: group[t]here not accepted here");
                }
                _ => return Ok(()),
            };
            if !at_end(after) {
                return Ok(());
            }
            *flag = true;
            *rest = after;
        }
    }

    /// A pattern with the characters around it, and its offsets.
    fn piece(&mut self, rest: &mut &[u8], outer: Outer, whole: &[u8]) -> Result<Piece> {
        let all = *rest;
        let Some((&delim, body)) = rest.split_first() else {
            return Err(self.blame(whole, BAD));
        };
        let end = pattern::end(body, delim, true);
        if end == 0 || body.get(end) != Some(&delim) {
            return Err(self.blame(whole, BAD));
        }
        let text = &body[..end];
        let icase = self.buffer.rules.as_ref().is_some_and(|rules| rules.icase);
        self.outer_groups = outer;
        let re = self.compile_with(text, Some(icase), true);
        self.outer_groups = Outer::No;
        let re = re?;
        *rest = &body[end + 1..];
        let mut offsets = Offsets::default();
        while let Some((name, after)) = rest.split_at_checked(2) {
            let Some(which) = NAMES.iter().position(|own| own.as_bytes() == name) else {
                break;
            };
            let garbage = |editor: &mut Self| Err(editor.blame(all.trim_ascii_end(), GARBAGE));
            let Some(after) = after.strip_prefix(b"=") else {
                break;
            };
            let number = |text: &[u8]| {
                let digits = text.iter().take_while(|b| b.is_ascii_digit()).count();
                let number = std::str::from_utf8(&text[..digits]).ok();
                let number = number.and_then(|text| text.parse::<i32>().ok());
                (i64::from(number.unwrap_or(0)), digits)
            };
            if NAMES[which] == "lc" {
                let (count, digits) = number(after);
                if digits == 0 {
                    return garbage(self);
                }
                offsets[which] = Some((false, count));
                // Measured: the start of the match is after that, unless something else says.
                let _ = offsets[0].get_or_insert((false, count));
                *rest = &after[digits..];
            } else {
                let from_end = match after.first() {
                    Some(b's' | b'b') => false,
                    Some(b'e') => true,
                    _ => return garbage(self),
                };
                let mut after = &after[1..];
                let mut count = 0;
                if let Some(sign @ (b'+' | b'-')) = after.first() {
                    let (own, digits) = number(&after[1..]);
                    count = if *sign == b'-' { -own } else { own };
                    after = &after[1 + digits..];
                }
                offsets[which] = Some((from_end, count));
                *rest = after;
            }
            match rest.strip_prefix(b",") {
                Some(after) => *rest = after,
                None => break,
            }
        }
        if !at_end(rest) {
            return Err(self.blame(all.trim_ascii_end(), GARBAGE));
        }
        Ok(Piece {
            text: text.to_vec(),
            re,
            offsets,
            group: None,
            eol: text.contains(&b'$') || text.windows(2).any(|pair| pair == b"\\n"),
        })
    }

    fn keyword(&mut self, args: &[u8]) -> Result<()> {
        let (group, mut rest) = self.group_of(args)?;
        let (mut item, mut words) = (Item::default(), Vec::new());
        loop {
            self.options(Kind::Word, &mut rest, &mut item, args)?;
            let (own, after) = word(rest);
            if own.is_empty() {
                break;
            }
            words.push(own);
            rest = after;
        }
        item.traits.group = self.group_for(group)?;
        item.traits.conceal |= self
            .buffer
            .rules
            .as_ref()
            .is_some_and(|rules| rules.conceal);
        self.contain(&mut item.traits);
        for own in words {
            let Some(open) = own.iter().position(|b| *b == b'[') else {
                self.add_word(&item.traits, own.to_vec());
                continue;
            };
            // Vim's reference manual, :syn-keyword: what is in brackets can be left out.
            let (start, more) = (&own[..open], &own[open + 1..]);
            let mut end = 0;
            self.add_word(&item.traits, start.to_vec());
            loop {
                match more.get(end) {
                    None => {
                        let text = [start, more].concat();
                        return Err(self.blame(&text, "E789: Missing ']': %s"));
                    }
                    Some(b']') if end + 1 == more.len() => break,
                    Some(b']') => {
                        let text = [start, more].concat();
                        return Err(self.blame(&text, "E890: Trailing char after ']': %s"));
                    }
                    Some(_) => {
                        let rest = std::str::from_utf8(&more[end..]).unwrap_or_default();
                        end += rest.chars().next().map_or(1, char::len_utf8);
                        self.add_word(&item.traits, [start, &more[..end]].concat());
                    }
                }
            }
        }
        Ok(())
    }
    fn add_word(&mut self, traits: &Traits, text: Vec<u8>) {
        let traits = traits.clone();
        self.rules_mut().add_word(Word { traits, text });
    }
    /// Say of a rule that comes with an include that it is contained in something.
    fn contain(&mut self, traits: &mut Traits) {
        let rules = self.rules_mut();
        traits.inner = traits.contained;
        traits.tag = rules.tag;
        if rules.tag == 0 {
            return;
        }
        traits.contained = true;
        let list = rules.list.filter(|_| !traits.inner);
        if let Some(cluster) = list.and_then(|at| rules.clusters.get_mut(at)) {
            let list = &mut Rc::make_mut(cluster).list;
            let own = Wanted::Group(traits.group);
            if !list.contains(&own) {
                list.push(own);
            }
        }
    }
    fn add_item(&mut self, mut item: Item) {
        let conceals = self
            .buffer
            .rules
            .as_ref()
            .is_some_and(|rules| rules.conceal);
        item.traits.conceal |= conceals;
        self.contain(&mut item.traits);
        if item.excludenl {
            // For a match it does not matter where it says so.
            item.starts
                .iter_mut()
                .filter(|_| !item.region)
                .for_each(|piece| piece.eol = false);
        }
        self.rules_mut().items.push(Rc::new(item));
    }
    /// `:syntax match`.
    fn match_rule(&mut self, args: &[u8]) -> Result<()> {
        let (group, mut rest) = self.group_of(args)?;
        let mut item = Item::default();
        self.options(Kind::Match, &mut rest, &mut item, args)?;
        let piece = self.piece(&mut rest, Outer::No, args)?;
        item.starts.push(piece);
        self.options(Kind::Match, &mut rest, &mut item, args)?;
        if !rest.is_empty() {
            return Err(self.blame(args, BAD));
        }
        item.traits.group = self.group_for(group)?;
        self.add_item(item);
        Ok(())
    }
    fn region_rule(&mut self, args: &[u8]) -> Result<()> {
        let (group, mut rest) = self.group_of(args)?;
        let mut item = Item {
            region: true,
            ..Item::default()
        };
        let mut own = None;
        loop {
            self.options(Kind::Region, &mut rest, &mut item, args)?;
            if rest.is_empty() {
                break;
            }
            let end = rest
                .iter()
                .take_while(|b| !b.is_ascii_whitespace() && **b != b'=');
            let (name, after) = rest.split_at(end.count());
            let name = lower(name);
            if !["matchgroup", "start", "skip", "end"].contains(&&name[..]) {
                return Err(self.blame(args, BAD));
            }
            let Some(after) = blanks(after).strip_prefix(b"=") else {
                return Err(self.blame(args, "E398: Missing '=': %s"));
            };
            rest = blanks(after);
            if rest.is_empty() {
                return Err(self.blame(args, FEW_PARTS));
            }
            if name == "matchgroup" {
                let (group, after) = word(rest);
                own = match group {
                    b"NONE" => None,
                    group => Some(self.group_for(group)?),
                };
                rest = after;
                continue;
            }
            if name == "skip" && item.skip.is_some() {
                return Err(self.blame(args, BAD));
            }
            let outer = if name == "start" {
                Outer::Start
            } else {
                Outer::End
            };
            let mut piece = self.piece(&mut rest, outer, args)?;
            piece.group = own;
            piece.eol &= !item.excludenl;
            match &name[..] {
                "start" => item.starts.push(piece),
                "skip" => item.skip = Some(piece),
                _ => item.ends.push(piece),
            }
        }
        if item.starts.is_empty() || item.ends.is_empty() {
            return Err(self.blame(args, FEW_PARTS));
        }
        item.traits.group = self.group_for(group)?;
        self.add_item(item);
        Ok(())
    }
    fn cluster_rule(&mut self, args: &[u8]) -> Result<()> {
        const NOTHING: &str = "E400: No cluster specified";
        let (name, mut rest) = word(args);
        if name.is_empty() {
            return Err(NOTHING);
        }
        let mut any = false;
        while !rest.is_empty() {
            let (what, after) = letters(rest);
            let known = ["contains", "add", "remove"].contains(&&what[..]);
            if !known || !blanks(after).starts_with(b"=") {
                break;
            }
            let (list, _) = self.list_of(&mut rest, what.len(), false)?;
            let (Groups::AllBut(list)
            | Groups::Top(list)
            | Groups::Contained(list)
            | Groups::These(list)) = list;
            let at = self.cluster_at(name);
            let own = &mut Rc::make_mut(&mut self.rules_mut().clusters[at]).list;
            match &what[..] {
                "contains" => *own = list,
                "add" => {
                    for wanted in list {
                        if !own.contains(&wanted) {
                            own.push(wanted);
                        }
                    }
                }
                _ => own.retain(|wanted| !list.contains(wanted)),
            }
            any = true;
        }
        match () {
            () if !any => Err(NOTHING),
            () if !rest.is_empty() => Err(self.blame(args, BAD)),
            () => Ok(()),
        }
    }

    /// `:syntax include`.
    fn include(&mut self, args: &[u8], out: &mut dyn Write) -> Result<()> {
        let mut name = args;
        let mut list = None;
        if let Some(rest) = args.strip_prefix(b"@") {
            let (cluster, rest) = word(rest);
            if rest.is_empty() {
                return Err("E397: Filename required");
            }
            (name, list) = (rest, Some(self.cluster_at(cluster)));
        }
        let place = self.command_expanded(name, true)?;
        let place = crate::files::expanded(&place);
        let text = String::from_utf8_lossy(&place).into_owned();
        let files = match place.first() {
            Some(b'/') => vec![PathBuf::from(&text)],
            Some(_) => self.own_files(&[&text], Part::All),
            None => Vec::new(),
        };
        let known = text.strip_prefix("syntax/");
        let known = known.and_then(|name| name.strip_suffix(".vim"));
        let known = known.filter(|name| crate::syntax::is_language(name));
        if files.is_empty() && known.is_none() || files.iter().any(|file| !file.is_file()) {
            return Err(self.blame(name, NO_FILE));
        }
        let rules = self.rules_mut();
        if rules.tags >= MOST_FILES {
            return Err("E847: Too many syntax includes");
        }
        rules.tags += 1;
        let cluster = rules.list.and_then(|at| rules.clusters.get(at)).cloned();
        let tag = std::mem::replace(&mut rules.tag, rules.tags);
        rules.list = list;
        let result = self.read_own(files, out);
        // The file can have taken all rules away, with the clusters.
        let list = cluster.and_then(|own| self.cluster_named(own.name.as_bytes()));
        let rules = self.rules_mut();
        (rules.tag, rules.list) = (tag, list);
        if let Some(known) = known.filter(|_| self.variable(CURRENT).is_none()) {
            // As with the file for it that Vim has.
            self.set_variable(CURRENT, Value::Text(known.as_bytes().to_vec()))?;
        }
        result
    }

    /// `:syntax clear`.
    pub(super) fn clear_rules(&mut self, args: &[u8]) -> Result<()> {
        let rules = self.buffer.rules.as_ref();
        if rules.is_some_and(|rules| rules.tag > 0) {
            // Vim's user manual, 44.9: a file that is included clears nothing. Measured: also
            // no group.
            return Ok(());
        }
        if args.is_empty() {
            self.drop_rules();
            self.events.bare.insert(self.number);
            return Ok(());
        }
        for name in args
            .split(u8::is_ascii_whitespace)
            .filter(|n| !n.is_empty())
        {
            if let Some(cluster) = name.strip_prefix(b"@") {
                let at = self.cluster_named(cluster);
                let at = at.ok_or_else(|| self.blame(name, NO_CLUSTER))?;
                Rc::make_mut(&mut self.rules_mut().clusters[at])
                    .list
                    .clear();
                continue;
            }
            let group = self.colors.find(name);
            let group = group.ok_or_else(|| self.blame(name, NO_NAME))?;
            self.rules_mut().forget(Some(group));
        }
        Ok(())
    }
    /// Nothing is left of the rules.
    fn drop_rules(&mut self) {
        self.buffer.rules = None;
        self.buffer.colors_changed();
        self.settings.version += 1;
        self.buffer.painted.get_mut().from_start(0);
        self.forget_variable(CURRENT);
    }
    /// `:syntax off`: no text has rules any more.
    pub(super) fn drop_all_rules(&mut self) {
        self.drop_rules();
        for other in &mut self.others {
            if let Some(text) = &mut other.text {
                text.rules = None;
                text.colors_changed();
            }
        }
    }

    /// `:syntax list`.
    pub(super) fn list_rules(&mut self, args: &[u8], out: &mut dyn Write) -> Result<()> {
        if !self.has_rules() {
            let known = self
                .language()
                .filter(|name| crate::syntax::is_language(name));
            return match known.map(str::to_owned) {
                Some(name) => {
                    let text = format!("The colors for {name} are a part of vi; see vi(1)");
                    self.tell_rules(text.as_bytes(), out)
                }
                None => out.write_all(NO_ITEMS).map_err(|_| WRITE),
            };
        }
        let mut lines = vec!["--- Syntax items ---".to_owned()];
        let empty = Rc::default();
        let rules = self.buffer.rules.clone().unwrap_or(empty);
        let width = self.cols.unwrap_or(80);
        if args.is_empty() {
            for group in 0..self.colors.groups.len() {
                let is_own = |own: &Traits| own.group == group;
                if rules.items.iter().any(|item| is_own(&item.traits))
                    || rules.words.iter().any(|word| is_own(&word.traits))
                {
                    self.list_group(&rules, group, width, &mut lines);
                }
            }
            lines.extend((0..rules.clusters.len()).map(|at| self.cluster_text(&rules, at)));
        }
        for name in args
            .split(u8::is_ascii_whitespace)
            .filter(|n| !n.is_empty())
        {
            if let Some(cluster) = name.strip_prefix(b"@") {
                let at = self.cluster_named(cluster);
                let at = at.ok_or_else(|| self.blame(name, NO_CLUSTER_LIST))?;
                lines.push(self.cluster_text(&rules, at));
                continue;
            }
            let group = self.colors.find(name);
            let group = group.ok_or_else(|| self.blame(name, NO_NAME))?;
            self.list_group(&rules, group, width, &mut lines);
        }
        self.table = true;
        self.tell_rules(lines.join("\n").as_bytes(), out)
    }
    fn list_names(&self, rules: &Rules, list: &[Wanted]) -> String {
        let names = list.iter().map(|wanted| match *wanted {
            Wanted::Group(at) => self.colors.groups[at].name.clone(),
            Wanted::Cluster(at) => {
                let own = rules.clusters.get(at);
                format!("@{}", own.map_or("", |own| &own.name))
            }
        });
        names.collect::<Vec<_>>().join(",")
    }
    fn groups_text(&self, rules: &Rules, groups: &Groups) -> String {
        let (first, list) = match groups {
            Groups::AllBut(list) if list.is_empty() => ("ALL", list),
            Groups::AllBut(list) => ("ALLBUT", list),
            Groups::Top(list) => ("TOP", list),
            Groups::Contained(list) => ("CONTAINED", list),
            Groups::These(list) => ("", list),
        };
        let names = self.list_names(rules, list);
        let comma = if first.is_empty() || names.is_empty() {
            ""
        } else {
            ","
        };
        format!("{first}{comma}{names}")
    }
    fn cluster_text(&self, rules: &Rules, at: usize) -> String {
        let own = &rules.clusters[at];
        match own.list.is_empty() {
            true => format!("{:<14} cluster=NONE", own.name),
            false => format!(
                "{:<14} cluster={} ",
                own.name,
                self.list_names(rules, &own.list)
            ),
        }
    }
    fn piece_text(&self, piece: &Piece) -> String {
        let signs = b"/+=-#@\"|'^&"
            .iter()
            .find(|sign| !piece.text.contains(sign));
        let sign = char::from(*signs.unwrap_or(&b'/'));
        let text = String::from_utf8_lossy(&piece.text);
        let offsets = piece
            .offsets
            .iter()
            .zip(NAMES)
            .filter_map(|(offset, name)| {
                let (from_end, count) = (*offset)?;
                Some(match (name, count) {
                    ("lc", count) => format!("lc={count}"),
                    (_, 0) => format!("{name}={}", if from_end { "e" } else { "s" }),
                    _ => format!("{name}={}{count:+}", if from_end { "e" } else { "s" }),
                })
            });
        let offsets = offsets.collect::<Vec<_>>().join(",");
        format!("{sign}{text}{sign}{offsets} ")
    }
    /// The options of a rule with groups in them.
    fn lists_text(&self, rules: &Rules, traits: &Traits, gap: &str) -> String {
        let mut text = String::new();
        if let Some(within) = &traits.within {
            text += &format!("containedin={}{gap}", self.groups_text(rules, within));
        }
        if let Some(next) = &traits.next {
            text += &format!("nextgroup={}{gap}", self.groups_text(rules, next));
        }
        for (on, name) in [
            (traits.skipwhite, "skipwhite "),
            (traits.skipnl, "skipnl "),
            (traits.skipempty, "skipempty "),
        ] {
            if on {
                text += name;
            }
        }
        text
    }
    fn item_text(&self, rules: &Rules, item: &Item) -> String {
        let mut text = String::new();
        if item.region {
            let mut group = None;
            let pieces = [
                ("start", item.starts.iter().rev().collect::<Vec<_>>()),
                ("skip", item.skip.iter().collect()),
                ("end", item.ends.iter().rev().collect()),
            ];
            for (name, pieces) in pieces {
                for piece in pieces {
                    if piece.group != group {
                        group = piece.group;
                        let name = group.map_or("NONE", |at| &self.colors.groups[at].name);
                        text += &format!("matchgroup={name} ");
                    }
                    text += &format!("{name}={}", self.piece_text(piece));
                }
            }
        } else {
            text += "match ";
            text += &item
                .starts
                .iter()
                .map(|piece| self.piece_text(piece))
                .collect::<String>();
        }
        text += " ";
        let traits = &item.traits;
        for (on, name) in [
            (item.display, "display "),
            (traits.contained, "contained "),
            (item.oneline && item.region, "oneline "),
            (item.keepend, "keepend "),
            (item.extend, "extend "),
            (item.excludenl, "excludenl "),
            (traits.transparent, "transparent "),
            (item.fold, "fold "),
            (traits.conceal, "conceal "),
            (item.concealends && item.region, "concealends "),
        ] {
            if on {
                text += name;
            }
        }
        if let Some(contains) = &item.contains {
            text += &format!("contains={} ", self.groups_text(rules, contains));
        }
        text + &self.lists_text(rules, traits, " ")
    }
    fn list_group(&self, rules: &Rules, group: usize, width: usize, lines: &mut Vec<String>) {
        let own = &self.colors.groups[group];
        let mut found = Vec::new();
        let mut last: Option<String> = None;
        for word in rules.words.iter().filter(|word| word.traits.group == group) {
            let kept = if word.traits.contained {
                "contained "
            } else {
                ""
            };
            let lists = self.lists_text(rules, &word.traits, "  ");
            let traits = format!("{kept}{lists}");
            let word = String::from_utf8_lossy(&word.text);
            let column = |line: &String| 19 + line.chars().count();
            match found.last_mut() {
                Some(line)
                    if last.as_ref() == Some(&traits)
                        && column(line) + 1 + word.chars().count() < width =>
                {
                    line.push(' ');
                    line.push_str(&word);
                }
                _ if last.as_ref() == Some(&traits) => found.push(word.into_owned()),
                _ => found.push(format!("{traits}{word}")),
            }
            last = Some(traits);
        }
        let items = rules.items.iter().filter(|item| item.traits.group == group);
        found.extend(items.map(|item| self.item_text(rules, item)));
        if let Some(link) = own.link {
            found.push(format!("links to {}", self.colors.groups[link].name));
        }
        for (n, text) in found.into_iter().enumerate() {
            match n {
                0 => lines.push(format!("{:<14} xxx {text}", own.name)),
                _ => lines.push(format!("{:19}{text}", "")),
            }
        }
    }

    /// `:syntax sync`.
    pub(super) fn sync_rule(&mut self, args: &[u8], out: &mut dyn Write) -> Result<()> {
        if args.is_empty() {
            return self.tell_sync(out);
        }
        let mut rest = args;
        while !rest.is_empty() {
            let (own, after) = word(rest);
            let (name, value) = match own.iter().position(|b| *b == b'=') {
                Some(at) => (lower(&own[..at]), Some(&own[at + 1..])),
                None => (lower(own), None),
            };
            let number = value.and_then(|value| std::str::from_utf8(value).ok()?.parse().ok());
            let bad = |editor: &mut Self| Err(editor.blame(rest, ILLEGAL_SYNC));
            match (&name[..], number) {
                ("clear", None) => {
                    let sync = &mut self.rules_mut().sync;
                    if after.is_empty() {
                        *sync = Default::default();
                        self.buffer.painted.get_mut().from_start(0);
                        return Ok(());
                    }
                    for name in after.split(u8::is_ascii_whitespace) {
                        let group = self.colors.find(name);
                        let group = group.ok_or_else(|| self.blame(name, NO_NAME))?;
                        let sync = &mut self.rules_mut().sync;
                        sync.items.retain(|own| own.0 != group);
                    }
                    return Ok(());
                }
                ("fromstart", None) => {
                    let sync = &mut self.rules_mut().sync;
                    (sync.least, sync.most) = (ALL, 0);
                    self.buffer.painted.get_mut().from_start(usize::MAX);
                }
                ("minlines" | "lines", Some(lines)) => {
                    self.rules_mut().sync.least = lines;
                    self.buffer.painted.get_mut().from_start(lines);
                }
                ("maxlines", Some(lines)) => self.rules_mut().sync.most = lines,
                ("linebreaks", Some(lines)) => self.rules_mut().sync.breaks = lines,
                ("ccomment", None) => {
                    self.rules_mut().sync.comment = true;
                    let (group, more) = word(after);
                    if !group.is_empty() && !group.contains(&b'=') {
                        self.group_for(group)?;
                        rest = more;
                        continue;
                    }
                }
                ("linecont", None) => {
                    if after.is_empty() {
                        return bad(self);
                    }
                    if self.rules_mut().sync.goes_on.is_some() {
                        return Err(
                            "E403: syntax sync: Line continuations pattern specified twice",
                        );
                    }
                    rest = after;
                    let piece = self.piece(&mut rest, Outer::No, args)?;
                    self.rules_mut().sync.goes_on = Some(piece.text);
                    rest = blanks(rest);
                    continue;
                }
                ("match" | "region", None) => return self.sync_item(&name, after),
                _ => return bad(self),
            }
            rest = after;
        }
        Ok(())
    }
    /// A pattern that says what is open at a place. All of a text is read here, so it is only
    /// looked at for what is wrong.
    fn sync_item(&mut self, kind: &str, args: &[u8]) -> Result<()> {
        let (group, mut rest) = self.group_of(args)?;
        let (word_before, after) = word(rest);
        if [&b"grouphere"[..], b"groupthere"].contains(&word_before) && kind == "match" {
            let (name, after) = word(after);
            if name.is_empty() {
                return Err(self.blame(args, BAD));
            }
            if name != b"NONE" {
                let known = self.colors.find(name);
                let rules = self.buffer.rules.as_ref();
                let is_own = |item: &Rc<Item>| item.region && Some(item.traits.group) == known;
                if !rules.is_some_and(|rules| rules.items.iter().any(is_own)) {
                    return Err(self.blame(name, "E394: Didn't find region item for %s"));
                }
            }
            rest = after;
        }
        if kind == "match" {
            let mut item = Item::default();
            self.options(Kind::Match, &mut rest, &mut item, args)?;
            self.piece(&mut rest, Outer::No, args)?;
        }
        let (group, text) = (self.group_for(group)?, args.to_vec());
        self.rules_mut().sync.items.push((group, text));
        Ok(())
    }
    fn tell_sync(&mut self, out: &mut dyn Write) -> Result<()> {
        let sync = self.buffer.rules.as_ref().map(|rules| rules.sync.clone());
        let sync = sync.unwrap_or_default();
        let usual = !sync.comment && sync.least == 0 && sync.most == 0 && sync.items.is_empty();
        if usual && self.language().is_some() && !self.has_rules() {
            let text = b"syncing from the start of the text, or from far above the window";
            return self.tell_rules(text, out);
        }
        let mut text = String::new();
        let above = |text: &mut String| {
            if sync.least == ALL {
                return;
            }
            let least = (sync.least > 0).then(|| format!("minimal {}", sync.least));
            let most = (sync.most > 0).then(|| format!("maximal {}", sync.most));
            let both: Vec<_> = least.into_iter().chain(most).collect();
            if !both.is_empty() {
                *text += &format!("; {} lines before top line", both.join(", "));
            }
        };
        if sync.comment {
            text += "syncing on C-style comments";
            if sync.least == ALL {
                text += "; from the first line";
            }
            above(&mut text);
        } else if sync.least == ALL {
            text += "syncing starts at the first line";
        } else if !sync.items.is_empty() {
            text += "syncing on items";
            above(&mut text);
        } else if sync.least > 0 || sync.most > 0 {
            text += &format!("syncing starts {} lines before top line", sync.least);
        } else {
            text += "no syncing";
        }
        if sync.breaks > 0 {
            text += &format!("; match {} line breaks", sync.breaks);
        }
        self.tell_rules(text.as_bytes(), out)
    }

    /// The option syntax has a value: load what the user has for that, around the colors that
    /// are a part of vi. Vim's reference manual, syntax-loading.
    pub(crate) fn load_syntax(&mut self, out: &mut dyn Write) -> Result<()> {
        if self.colors.loading {
            // Such a file sets the option itself.
            return Ok(());
        }
        self.drop_rules();
        if !self.colors.on || self.events.plain {
            return Ok(());
        }
        self.events.bare.remove(&self.number);
        let value = match self.value("syntax") {
            b"ON" | b"on" => self.value("filetype").to_vec(),
            b"OFF" => Vec::new(),
            value => value.to_vec(),
        };
        let Ok(value) = String::from_utf8(value) else {
            return Ok(());
        };
        self.colors.loading = true;
        let result = self.load_languages(&value, out);
        self.colors.loading = false;
        result
    }
    fn load_languages(&mut self, value: &str, out: &mut dyn Write) -> Result<()> {
        let mut alone = true;
        for name in value.split('.').filter(|name| !name.is_empty()) {
            let places = [format!("syntax/{name}.vim"), format!("syntax/{name}/*.vim")];
            let places = [&places[0][..], &places[1]];
            let files = self.own_files(&places, Part::Before);
            self.read_own(files, out)?;
            if self.variable(CURRENT).is_none() && crate::syntax::is_language(name) {
                alone = false;
                let name = Value::Text(name.as_bytes().to_vec());
                self.set_variable(CURRENT, name)?;
            }
            let files = self.own_files(&places, Part::After);
            self.read_own(files, out)?;
        }
        if alone && !value.is_empty() && self.variable(CURRENT).is_some() {
            self.rules_mut().alone = true;
        }
        Ok(())
    }
}
/// What a file for a language says when it is there.
const CURRENT: &[u8] = b"b:current_syntax";
