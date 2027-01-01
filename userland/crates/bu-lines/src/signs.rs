//! Signs beside the lines: Vim's reference manual, sign.txt. What it lists, the order of signs in a
//! line, and what it says to what is wrong is measured.
use super::{
    buffers::Leaving,
    editing::{dictionary, item},
    value::Value,
    Editor, Result, WindowCommand, WRITE,
};
use std::{collections::BTreeMap, io::Write};
use Value::{Number, Text};

const UNKNOWN: &str = "E155: Unknown sign: %s";
const NO_NAME: &str = "E156: Missing sign name";
const NO_ID: &str = "E157: Invalid sign ID: %s";
const NO_BUFFER: &str = "E158: Invalid buffer name: %s";
const NO_NUMBER: &str = "E159: Missing sign number";
const NO_COMMAND: &str = "E160: Unknown sign command: %s";
const BAD_TEXT: &str = "E239: Invalid sign text: %s";
const WRONG: &str = "E474: Invalid argument";
const WRONG_ONE: &str = "E475: Invalid argument: %s";
const TRAILING: &str = "E488: Trailing characters: %s";
const FIXED: &str = "E885: Not possible to change sign %s";
const NO_FILE: &str = "E934: Cannot jump to a buffer that does not have a name";
const NEEDS: &str = "E471: Argument required";
const DICTIONARY: &str = "E715: Dictionary required";

/// The priority of a sign that says nothing of it, and one that comes before the line of the
/// cursor.
const USUAL: i64 = 10;
const ABOVE_CURSOR: i64 = 100;
/// Local bounds, far above what the names and places of a program need.
const MOST_NAMES: usize = 10_000;
const MOST_PLACED: usize = 1_000_000;

const COMMANDS: [&str; 6] = ["define", "jump", "list", "place", "undefine", "unplace"];
/// What a sign can have, in the order of the listing.
const LOOKS: [&str; 4] = ["texthl", "linehl", "culhl", "numhl"];
const ATTRIBUTES: [&str; 7] = [
    "culhl=",
    "icon=",
    "linehl=",
    "numhl=",
    "priority=",
    "text=",
    "texthl=",
];
const PLACES: [&str; 3] = ["buffer=", "file=", "group="];

/// What a sign is that a name stands for.
#[derive(Clone, Default)]
struct Defined {
    /// What placed ones know it by. Another sign can have the name later.
    key: usize,
    name: Vec<u8>,
    icon: Vec<u8>,
    text: Vec<u8>,
    priority: Option<i64>,
    /// The groups in the order of LOOKS.
    looks: [Vec<u8>; 4],
}

#[derive(Clone, PartialEq)]
struct Placed {
    line: usize,
    id: i64,
    group: Vec<u8>,
    key: usize,
    priority: i64,
}

#[derive(Default)]
pub(crate) struct Signs {
    defined: Vec<Defined>,
    last_key: usize,
    /// The signs of each file, by their lines, and in a line the ones that count first.
    placed: BTreeMap<usize, Vec<Placed>>,
    /// The last identity that was made up in a group.
    given: BTreeMap<Vec<u8>, i64>,
    count: usize,
}

/// What a line shows of its signs.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Beside {
    /// Two cells, or nothing.
    pub text: Vec<u8>,
    /// The groups for the text, for the text in the line of the cursor, for the number, and for the
    /// line.
    pub look: Vec<u8>,
    pub current: Vec<u8>,
    pub number: Vec<u8>,
    pub line: Vec<u8>,
    /// The look of the line counts more than that of the line of the cursor.
    pub strong: bool,
}

impl Signs {
    fn called(&self, name: &[u8]) -> Option<&Defined> {
        self.defined.iter().find(|sign| sign.name == name)
    }
    fn by_key(&self, key: usize) -> Option<&Defined> {
        self.defined.iter().find(|sign| sign.key == key)
    }
    fn name(&self, key: usize) -> &[u8] {
        self.by_key(key).map_or(b"[Deleted]", |sign| &sign.name)
    }
    pub fn forget_file(&mut self, file: usize) {
        self.keep(Some(file), |_| false);
    }
    /// Take away the signs that do not pass. Returns how many went.
    fn keep(&mut self, file: Option<usize>, passes: impl Fn(&Placed) -> bool) -> usize {
        let before = self.count;
        for (_, all) in self
            .placed
            .iter_mut()
            .filter(|(own, _)| file.is_none_or(|n| n == **own))
        {
            let len = all.len();
            all.retain(&passes);
            self.count -= len - all.len();
        }
        self.placed.retain(|_, all| !all.is_empty());
        if before != self.count {
            // Measured: a group that has no signs any more counts from 1 again.
            let placed = &self.placed;
            self.given.retain(|group, _| {
                let mut all = placed.values().flatten();
                group.is_empty() || all.any(|sign| sign.group == *group)
            });
        }
        before - self.count
    }
    /// An identity that nothing in a group has.
    fn next(&mut self, group: &[u8]) -> i64 {
        let own = self
            .placed
            .values()
            .flatten()
            .filter(|sign| sign.group == group);
        let taken: std::collections::HashSet<i64> = own.map(|sign| sign.id).collect();
        let last = self.given.entry(group.to_vec()).or_default();
        loop {
            *last = last.wrapping_add(1).max(1);
            if !taken.contains(last) {
                return *last;
            }
        }
    }
    /// Bring the signs of a file to where their lines are.
    pub fn move_with(&mut self, file: usize, moved: &std::collections::HashMap<usize, usize>) {
        let Some(all) = self.placed.get_mut(&file) else {
            return;
        };
        for sign in all.iter_mut() {
            if let Some(now) = moved.get(&sign.line) {
                sign.line = *now;
            }
        }
        // Those of one line stay as they are among themselves.
        all.sort_by_key(|sign| (sign.line, -sign.priority));
    }
    pub fn lines(&self, file: usize) -> Vec<usize> {
        let all = self.placed.get(&file).into_iter().flatten();
        all.map(|sign| sign.line).collect()
    }
}

fn blanks(text: &[u8]) -> &[u8] {
    text.trim_ascii_start()
}
/// The first word, where a backslash takes what is after it along, and what comes after it.
fn word(text: &[u8]) -> (&[u8], &[u8]) {
    let mut at = 0;
    while at < text.len() && !matches!(text[at], b' ' | b'\t') {
        at += 1 + usize::from(text[at] == b'\\');
    }
    let (word, rest) = text.split_at(at.min(text.len()));
    (word, blanks(rest))
}
fn bare(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut all = text.iter().copied();
    while let Some(b) = all.next() {
        match b {
            b'\\' => out.extend(all.next()),
            b => out.push(b),
        }
    }
    out
}
/// The name of a sign as a command has it: a number has no zeros in front.
fn numbered(name: &[u8]) -> &[u8] {
    if name.is_empty() || !name.iter().all(u8::is_ascii_digit) {
        return name;
    }
    let zeros = name.iter().take_while(|b| **b == b'0').count();
    &name[zeros.min(name.len() - 1)..]
}
/// The number that a text starts with, or 0.
fn number(text: &[u8]) -> i64 {
    super::value::number_of(text)
}

/// Two cells for a text of one or two.
fn two_cells(text: &[u8]) -> Option<Vec<u8>> {
    let known = std::str::from_utf8(text).ok()?;
    let mut cells = 0;
    for c in known.chars() {
        cells += usize::try_from(crate::width_of(c)).ok()?;
    }
    if !(1..=2).contains(&cells) || text.len() > 64 {
        return None;
    }
    let mut text = text.to_vec();
    text.resize(text.len() + 2 - cells, b' ');
    Some(text)
}

/// The words after an identity.
#[derive(Default)]
struct Said {
    group: Option<Vec<u8>>,
    line: Option<i64>,
    name: Option<Vec<u8>>,
    priority: Option<i64>,
    file: Option<usize>,
}

impl Editor {
    /// The signs go with the lines from now on.
    fn follow_signs(&mut self, file: usize, line: usize) {
        self.lists.files.insert(file);
        self.with_lines(file, |all| all.follow(vec![line]));
    }

    /// `:sign`.
    pub(crate) fn sign(&mut self, args: &[u8], out: &mut dyn Write) -> Result<()> {
        if args.is_empty() {
            return Err(self.blame(b"sign", "E471: Argument required: %s"));
        }
        let (what, rest) = word(args);
        match what {
            b"define" => {
                let (name, rest) = word(rest);
                if name.is_empty() {
                    return Err(NO_NAME);
                }
                self.define_words(numbered(name), rest)
            }
            b"undefine" => match numbered(word(rest).0) {
                b"" => Err(NO_NAME),
                name => self.undefine_sign(name),
            },
            b"list" => {
                let text = match numbered(word(rest).0) {
                    b"" => self.signs.defined.iter().map(listed).collect(),
                    name => match self.signs.called(name) {
                        Some(sign) => vec![listed(sign)],
                        None => return Err(self.blame(name, UNKNOWN)),
                    },
                };
                if text.is_empty() {
                    return Ok(());
                }
                self.table = true;
                let text = [&text.join(&b'\n')[..], b"\n"].concat();
                out.write_all(&text).map_err(|_| WRITE)
            }
            b"place" | b"unplace" | b"jump" => self.on_placed(what, rest, out),
            _ => Err(self.blame(args, NO_COMMAND)),
        }
    }

    fn define_words(&mut self, name: &[u8], mut rest: &[u8]) -> Result<()> {
        let mut sign = self.signs.called(name).cloned().unwrap_or_default();
        let mut given = Vec::new();
        while !rest.is_empty() {
            let (own, after) = word(rest);
            let (key, value) = match own.iter().position(|b| *b == b'=') {
                Some(at) => own.split_at(at + 1),
                None => (own, &b""[..]),
            };
            if !ATTRIBUTES.iter().any(|name| name.as_bytes() == key) {
                return Err(self.blame(own, WRONG_ONE));
            }
            given.push((&key[..key.len() - 1], value));
            rest = after;
        }
        let mut given = given.into_iter();
        let result = given.try_for_each(|(key, value)| match key {
            b"text" => self.sign_attribute(&mut sign, key, &bare(value)),
            _ => self.sign_attribute(&mut sign, key, value),
        });
        // Measured: a new sign is there also if its text is wrong.
        self.keep_sign(name, sign)?;
        result
    }
    fn sign_attribute(&mut self, sign: &mut Defined, key: &[u8], value: &[u8]) -> Result<()> {
        match key {
            b"icon" => sign.icon = value.to_vec(),
            b"priority" => sign.priority = Some(number(value)).filter(|n| *n > 0),
            b"text" => match two_cells(value) {
                Some(text) => sign.text = text,
                None => return Err(self.blame(value, BAD_TEXT)),
            },
            key => {
                let at = LOOKS.iter().position(|name| name.as_bytes() == key);
                if let Some(at) = at {
                    self.colors.group(&String::from_utf8_lossy(value));
                    sign.looks[at] = value.to_vec();
                }
            }
        }
        Ok(())
    }
    fn keep_sign(&mut self, name: &[u8], mut sign: Defined) -> Result<()> {
        if let Some(at) = self.signs.defined.iter().position(|own| own.name == name) {
            self.signs.defined[at] = sign;
            return Ok(());
        }
        if self.signs.defined.len() >= MOST_NAMES {
            return Err("E612: Too many signs defined");
        }
        self.signs.last_key += 1;
        (sign.key, sign.name) = (self.signs.last_key, name.to_vec());
        self.signs.defined.push(sign);
        Ok(())
    }
    fn undefine_sign(&mut self, name: &[u8]) -> Result<()> {
        let Some(at) = self.signs.defined.iter().position(|sign| sign.name == name) else {
            return Err(self.blame(name, UNKNOWN));
        };
        self.signs.defined.remove(at);
        Ok(())
    }

    /// The buffer of a file's name, which has no pattern here.
    fn sign_file(&mut self, name: &[u8]) -> Result<usize> {
        let named = Text(name.to_vec());
        match self.buffer_named(&named)?.filter(|_| !name.is_empty()) {
            Some(number) => Ok(number),
            None => Err(self.blame(name, NO_BUFFER)),
        }
    }

    /// `:sign place`, `:sign unplace`, and `:sign jump`.
    fn on_placed(&mut self, what: &[u8], args: &[u8], out: &mut dyn Write) -> Result<()> {
        let (places, removes) = (what == b"place", what == b"unplace");
        let mut rest = args;
        let mut id = None;
        let (first, after) = word(rest);
        if first == b"*" && removes {
            (id, rest) = (Some(-1), after);
        } else if first.first().is_some_and(u8::is_ascii_digit) {
            if !first.iter().all(u8::is_ascii_digit) {
                return Err(WRONG);
            }
            (id, rest) = (Some(number(first)), after);
        }
        let mut said = Said::default();
        while !rest.is_empty() {
            let (own, after) = word(rest);
            let value = |key: &str| own.strip_prefix(key.as_bytes());
            if let Some(line) = value("line=") {
                said.line = Some(number(line));
            } else if let Some(name) = value("name=") {
                said.name = Some(numbered(name).to_vec());
            } else if let Some(group) = value("group=") {
                said.group = Some(group.to_vec());
            } else if let Some(priority) = value("priority=") {
                said.priority = Some(number(priority));
            } else if value("file=").is_some() {
                let name = rest[b"file=".len()..].to_vec();
                said.file = Some(self.sign_file(&name)?);
                break;
            } else if let Some(text) = value("buffer=") {
                let digits = text.iter().take_while(|b| b.is_ascii_digit()).count();
                let file = usize::try_from(number(text)).unwrap_or(0);
                if digits < text.len() || !after.is_empty() {
                    let from = b"buffer=".len() + digits;
                    let left = rest[from..].to_vec();
                    return Err(self.blame(&left, TRAILING));
                }
                if file == 0 || self.name_of(file).is_none() {
                    let text = text.to_vec();
                    return Err(self.blame(&text, NO_BUFFER));
                }
                said.file = Some(file);
            } else {
                return Err(WRONG);
            }
            rest = after;
        }
        self.settle_entries();
        let group = said.group.clone().unwrap_or_default();
        if said.group.as_ref().is_some_and(Vec::is_empty) {
            return Err(WRONG);
        }
        if places {
            let Some(id) = id else {
                if said.line.is_some() || said.name.is_some() || said.priority.is_some() {
                    return Err(WRONG);
                }
                return self.list_placed(said.file, &group, out);
            };
            let named = said.file.is_some();
            let Some(name) = said
                .name
                .filter(|_| id > 0 && (named || said.line.is_some()))
            else {
                return Err(WRONG);
            };
            if group == b"*" {
                return Ok(());
            }
            let file = said.file.unwrap_or(self.number);
            let placed = self.put_sign(file, id, &group, &name, said.line, said.priority);
            return placed.map(drop);
        }
        if said.line.is_some() || said.name.is_some() || said.priority.is_some() {
            return Err(WRONG);
        }
        if removes {
            let Some(id) = id else {
                let row = self.buffer.current();
                let own = self.signs.placed.get(&self.number).into_iter().flatten();
                let mut own = own.filter(|sign| sign.line == row && in_group(sign, &group));
                let Some(sign) = own.next().cloned() else {
                    return Err(NO_NUMBER);
                };
                let same = |own: &Placed| own.id == sign.id && own.group == sign.group;
                self.signs
                    .keep(Some(self.number), |own| !(same(own) && own.line == row));
                return Ok(());
            };
            self.remove_signs(said.file, &group, Some(id).filter(|id| *id >= 0));
            return Ok(());
        }
        match id {
            None if args.is_empty() => Err(NEEDS),
            None => Err(WRONG),
            Some(id) => {
                let file = said.file.unwrap_or(self.number);
                self.jump_to_sign(id, &group, file, out).map(drop)
            }
        }
    }

    fn remove_signs(&mut self, file: Option<usize>, group: &[u8], id: Option<i64>) -> usize {
        let goes = |sign: &Placed| id.is_none_or(|id| sign.id == id) && in_group(sign, group);
        if id.is_none() || group == b"*" {
            return self.signs.keep(file, |sign| !goes(sign));
        }
        // Measured: of several with one identity the first in each file goes.
        let files = self.signs.placed.iter();
        let files = files.filter(|(own, _)| file.is_none_or(|file| file == **own));
        let first = |(own, all): (&usize, &Vec<Placed>)| {
            Some((*own, all.iter().find(|sign| goes(sign))?.clone()))
        };
        let all: Vec<_> = files.filter_map(first).collect();
        for (file, sign) in &all {
            self.signs.keep(Some(*file), |own| own != sign);
        }
        all.len()
    }

    /// Place a sign, or change one that is there. Without a line it has to be there already.
    fn put_sign(
        &mut self,
        file: usize,
        id: i64,
        group: &[u8],
        name: &[u8],
        line: Option<i64>,
        priority: Option<i64>,
    ) -> Result<i64> {
        let Some(sign) = self.signs.called(name) else {
            return Err(self.blame(name, UNKNOWN));
        };
        let key = sign.key;
        let priority = priority.or(sign.priority).unwrap_or(USUAL);
        let line = line
            .and_then(|line| usize::try_from(line).ok())
            .filter(|line| *line > 0);
        if self.signs.count >= MOST_PLACED {
            return Err("E612: Too many signs defined");
        }
        let id = match (id, line) {
            (0, Some(_)) => self.signs.next(group),
            (id, _) => id,
        };
        let all = self.signs.placed.get(&file).map_or(&[][..], |all| all);
        let from = line.map_or(0, |line| all.partition_point(|own| own.line < line));
        let all = all.iter().enumerate().skip(from);
        let mut all = all.take_while(|(_, own)| line.is_none_or(|line| own.line == line));
        let old = all.find(|(_, own)| own.id == id && own.group == group);
        let old = old.map(|(at, own)| (at, own.line));
        let Some(line) = line.or(old.map(|(_, line)| line)) else {
            return Err(self.blame(name, FIXED));
        };
        let all = self.signs.placed.entry(file).or_default();
        match old {
            Some((at, _)) => drop(all.remove(at)),
            None => self.signs.count += 1,
        }
        // Measured: the last one comes first where the priority is the same.
        let at = all.partition_point(|own| (own.line, -own.priority) < (line, -priority));
        let group = group.to_vec();
        let sign = Placed {
            line,
            id,
            group,
            key,
            priority,
        };
        all.insert(at, sign);
        self.follow_signs(file, line);
        Ok(id)
    }

    fn jump_to_sign(
        &mut self,
        id: i64,
        group: &[u8],
        file: usize,
        out: &mut dyn Write,
    ) -> Result<usize> {
        let mut own = self.signs.placed.get(&file).into_iter().flatten();
        let Some(sign) = own.find(|sign| sign.id == id && in_group(sign, group)) else {
            return Err(self.blame(id.to_string().as_bytes(), NO_ID));
        };
        let line = sign.line;
        if file != self.number {
            let there = self.windows_now(out)?.into_iter();
            let there = there
                .filter(|shape| shape.file == file)
                .map(|shape| shape.id);
            match there.min() {
                Some(id) => drop(self.window_command(WindowCommand::Visit(id), out)?),
                None if self.name_of(file).is_none_or(<[u8]>::is_empty) => return Err(NO_FILE),
                None => {
                    let how = Leaving {
                        hide: self.flag("hidden"),
                        ..Leaving::default()
                    };
                    self.go_to_buffer(file, how, out)?;
                }
            }
        }
        let row = line.min(self.buffer.len().max(1));
        self.arrive_at((row, 0));
        let col = self.first_text();
        self.arrive_at((row, col));
        Ok(line)
    }

    fn list_placed(
        &mut self,
        file: Option<usize>,
        group: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut text = b"--- Signs ---\n".to_vec();
        for (own, all) in &self.signs.placed {
            if file.is_some_and(|file| file != *own) {
                continue;
            }
            let name = match self.name_of(*own) {
                None | Some(b"") => b"[NULL]",
                Some(_) => self.called(*own),
            };
            text.extend([b"Signs for ", name, b":\n"].concat());
            for sign in all.iter().filter(|sign| in_group(sign, group)) {
                text.extend(format!("    line={}  id={}", sign.line, sign.id).bytes());
                if !sign.group.is_empty() {
                    text.extend([b"  group=", &sign.group[..]].concat());
                }
                text.extend([b"  name=", self.signs.name(sign.key)].concat());
                text.extend(format!("  priority={}\n", sign.priority).bytes());
            }
        }
        text.push(b'\n');
        self.table = true;
        out.write_all(&text).map_err(|_| WRITE)
    }

    /// The functions of this file.
    pub(crate) fn on_signs(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        let Some(what) = name.strip_prefix(b"sign_") else {
            return Ok(None);
        };
        self.settle_entries();
        let first = given.first();
        Ok(Some(match what {
            b"define" => match first {
                Some(Value::List(all)) => {
                    let all = all.items.borrow().clone();
                    self.each_sign(&all, |editor, one| {
                        let name = item(one, "name").map(|name| name.text()).transpose()?;
                        editor.define_values(&name.unwrap_or_default(), one)
                    })?
                }
                _ => {
                    let what = given.get(1).cloned().unwrap_or_else(|| dictionary([]));
                    Number(self.define_values(&given[0].text()?, &what)?)
                }
            },
            b"undefine" => match first {
                None => {
                    self.signs.defined.clear();
                    Number(0)
                }
                Some(Value::List(all)) => {
                    let all = all.items.borrow().clone();
                    let mut done = Vec::new();
                    for name in all {
                        self.undefine_sign(&name.text()?)?;
                        done.push(Number(0));
                    }
                    done.into()
                }
                Some(name) => {
                    self.undefine_sign(&name.text()?)?;
                    Number(0)
                }
            },
            b"getdefined" => {
                let name = first.map(Value::text).transpose()?;
                let all = self.signs.defined.iter();
                let all = all.filter(|sign| name.as_ref().is_none_or(|name| *name == sign.name));
                all.map(described).collect::<Vec<_>>().into()
            }
            b"getplaced" => self.placed_values(first, given.get(1))?,
            b"place" => {
                let what = given.get(4).cloned().unwrap_or_else(|| dictionary([]));
                let id = given[0].number()?;
                let (group, name) = (given[1].text()?, given[2].text()?);
                Number(self.place_value(id, &group, &name, &given[3], &what)?)
            }
            b"placelist" => {
                let all = all_of(&given[0])?;
                self.each_sign(&all, |editor, one| {
                    let text = |key: &str| {
                        let text = item(one, key).map(|value| value.text()).transpose();
                        text.map(Option::unwrap_or_default)
                    };
                    let id = item(one, "id").map_or(Ok(0), |id| id.number())?;
                    let file = item(one, "buffer").ok_or("E158: Invalid buffer name: ")?;
                    editor.place_value(id, &text("group")?, &text("name")?, &file, one)
                })?
            }
            b"unplace" => {
                let what = given.get(1).cloned().unwrap_or_else(|| dictionary([]));
                Number(self.unplace_value(&given[0].text()?, &what)?)
            }
            b"unplacelist" => {
                let all = all_of(&given[0])?;
                self.each_sign(&all, |editor, one| {
                    let group = item(one, "group").map(|group| group.text()).transpose()?;
                    editor.unplace_value(&group.unwrap_or_default(), one)
                })?
            }
            b"jump" => {
                let id = given[0].number()?;
                if id <= 0 {
                    return Err(WRONG);
                }
                let file = self.sign_buffer(&given[2])?;
                let line = self.jump_to_sign(id, &given[1].text()?, file, out)?;
                Number(line as i64)
            }
            _ => return Ok(None),
        }))
    }
    /// Do something for each dictionary of a list, and give what comes of it.
    fn each_sign(
        &mut self,
        all: &[Value],
        mut run: impl FnMut(&mut Self, &Value) -> Result<i64>,
    ) -> Result<Value> {
        let mut done = Vec::new();
        let mut wrong = Ok(());
        for one in all {
            if !matches!(one, Value::Dict(_)) {
                return Err(DICTIONARY);
            }
            // Measured: those after one that is wrong count too.
            match run(self, one) {
                Ok(n) => done.push(Number(n)),
                Err(error) if wrong.is_ok() => {
                    wrong = Err((error, std::mem::take(&mut self.detail)));
                }
                Err(_) => {}
            }
        }
        match wrong {
            Ok(()) => Ok(done.into()),
            Err((error, about)) => {
                self.detail = about;
                Err(error)
            }
        }
    }
    fn define_values(&mut self, name: &[u8], what: &Value) -> Result<i64> {
        if name.is_empty() {
            return Ok(-1);
        }
        let mut sign = self.signs.called(name).cloned().unwrap_or_default();
        let mut result = Ok(());
        for key in ["icon", "text", "priority"].into_iter().chain(LOOKS) {
            let Some(value) = item(what, key) else {
                continue;
            };
            if key == "priority" {
                sign.priority = Some(value.number()?).filter(|n| *n > 0);
                continue;
            }
            result = self.sign_attribute(&mut sign, key.as_bytes(), &value.text()?);
            if result.is_err() {
                break;
            }
        }
        self.keep_sign(name, sign)?;
        result.map(|()| 0)
    }
    fn sign_buffer(&mut self, value: &Value) -> Result<usize> {
        match self.buffer_named(value)? {
            Some(number) => Ok(number),
            None => {
                let text = value.text()?;
                Err(self.blame(&text, NO_BUFFER))
            }
        }
    }
    /// The line that a dictionary names: a number, or a sign such as $.
    fn sign_line(&self, what: &Value) -> Result<Option<i64>> {
        let Some(line) = item(what, "lnum") else {
            return Ok(None);
        };
        Ok(Some(match &line {
            Text(text) if text == b"$" => self.buffer.len().max(1) as i64,
            Text(text) if text == b"." => self.buffer.current().max(1) as i64,
            line => line.number()?,
        }))
    }
    fn place_value(
        &mut self,
        id: i64,
        group: &[u8],
        name: &[u8],
        file: &Value,
        what: &Value,
    ) -> Result<i64> {
        if group == b"*" {
            return Ok(-1);
        }
        if id < 0 {
            return Err(WRONG);
        }
        let file = self.sign_buffer(file)?;
        let line = self.sign_line(what)?;
        if line.is_some_and(|line| line <= 0) {
            return Err(WRONG);
        }
        let priority = item(what, "priority").map(|n| n.number()).transpose()?;
        self.put_sign(file, id, group, name, line, priority)
    }
    fn unplace_value(&mut self, group: &[u8], what: &Value) -> Result<i64> {
        let file = item(what, "buffer");
        let file = file.map(|file| self.sign_buffer(&file)).transpose()?;
        let id = item(what, "id").map(|id| id.number()).transpose()?;
        let id = id.filter(|id| *id > 0);
        // Measured: each buffer that has signs has to have this one.
        let files = match file {
            Some(file) => vec![file],
            None => self.signs.placed.keys().copied().collect(),
        };
        let mut all = true;
        for file in files {
            all &= self.remove_signs(Some(file), group, id) > 0;
        }
        Ok(if !all && id.is_some() { -1 } else { 0 })
    }
    fn placed_values(&mut self, file: Option<&Value>, what: Option<&Value>) -> Result<Value> {
        let empty = dictionary([]);
        let what = what.unwrap_or(&empty);
        let file = file.map(|file| self.sign_buffer(file)).transpose()?;
        let group = item(what, "group").map(|group| group.text()).transpose()?;
        let group = group.unwrap_or_default();
        let id = item(what, "id").map(|id| id.number()).transpose()?;
        let line = self.sign_line(what)?;
        let (id, line) = (id.filter(|id| *id != 0), line.filter(|line| *line != 0));
        let files = match file {
            Some(file) => vec![file],
            None => self.signs.placed.keys().copied().collect(),
        };
        let one = |sign: &Placed| {
            dictionary([
                ("group", Text(sign.group.clone())),
                ("id", Number(sign.id)),
                ("lnum", Number(sign.line as i64)),
                ("name", Text(self.signs.name(sign.key).to_vec())),
                ("priority", Number(sign.priority)),
            ])
        };
        let all = files.into_iter().map(|file| {
            let own = self.signs.placed.get(&file).into_iter().flatten();
            let own = own.filter(|sign| {
                in_group(sign, &group)
                    && id.is_none_or(|id| sign.id == id)
                    && line.is_none_or(|line| sign.line as i64 == line)
            });
            dictionary([
                ("bufnr", Number(file as i64)),
                ("signs", own.map(one).collect::<Vec<_>>().into()),
            ])
        });
        Ok(all.collect::<Vec<_>>().into())
    }

    /// Whether the text has signs that show in a window.
    pub fn has_signs(&self) -> bool {
        let mut own = self.signs.placed.get(&self.number).into_iter().flatten();
        own.any(|sign| !sign.group.starts_with(b"PopUp"))
    }
    /// What the signs of a line show. Those with the highest priority count together.
    pub fn beside(&self, row: usize) -> Option<Beside> {
        let all = self.signs.placed.get(&self.number)?;
        let from = all.partition_point(|sign| sign.line < row);
        let own = all[from..].iter().take_while(|sign| sign.line == row);
        let mut own = own
            .filter(|sign| !sign.group.starts_with(b"PopUp"))
            .peekable();
        let first = own.peek()?.priority;
        let mut beside = Beside {
            strong: first >= ABOVE_CURSOR,
            ..Beside::default()
        };
        for sign in own.take_while(|sign| sign.priority == first) {
            let Some(sign) = self.signs.by_key(sign.key) else {
                // Measured: one whose name is gone shows nothing, and hides the others.
                break;
            };
            let [text, line, current, number] = &sign.looks;
            if beside.text.is_empty() && !sign.text.is_empty() {
                beside.text.clone_from(&sign.text);
                (beside.look, beside.current) = (text.clone(), current.clone());
            }
            for (to, from) in [(&mut beside.line, line), (&mut beside.number, number)] {
                if to.is_empty() {
                    to.clone_from(from);
                }
            }
        }
        Some(beside)
    }

    /// What the last word of the arguments of `:sign` can be, and where that starts.
    pub(crate) fn sign_words(&self, args: &[u8]) -> (usize, Vec<Vec<u8>>) {
        let start = args
            .iter()
            .rposition(|b| b.is_ascii_whitespace())
            .map_or(0, |at| at + 1);
        let last = &args[start..];
        let before = args[..start].split(u8::is_ascii_whitespace);
        let before: Vec<&[u8]> = before.filter(|word| !word.is_empty()).collect();
        let texts = |all: &[&str]| all.iter().map(|text| (*text).into()).collect::<Vec<_>>();
        let names = || {
            self.signs
                .defined
                .iter()
                .map(|sign| sign.name.clone())
                .collect()
        };
        let Some((what, more)) = before.split_first() else {
            return (start, starting(texts(&COMMANDS), last));
        };
        let equals = last.iter().position(|b| *b == b'=');
        let defines = *what == b"define";
        let all = match (*what, equals) {
            (b"list" | b"undefine", _) => names(),
            (b"define", None) => texts(&ATTRIBUTES),
            (b"place", None) if !more.is_empty() => {
                texts(&["buffer=", "file=", "group=", "line=", "name=", "priority="])
            }
            (b"place" | b"unplace" | b"jump", None) => texts(&PLACES),
            (_, Some(at)) => {
                let (key, value) = (&last[..at], &last[at + 1..]);
                let found = match key {
                    b"name" if !defines => names(),
                    b"file" if !defines => {
                        let all = self.buffer_endings(value).into_iter();
                        return (start + at + 1, all.map(|ending| ending.name).collect());
                    }
                    b"group" if !defines => {
                        let all = self.signs.placed.values().flatten();
                        let mut all: Vec<_> = all.map(|sign| sign.group.clone()).collect();
                        all.sort_unstable();
                        all.dedup();
                        all.retain(|group| !group.is_empty());
                        all
                    }
                    key if defines && LOOKS.iter().any(|name| name.as_bytes() == key) => {
                        self.names_of_kind(b"highlight", value).unwrap_or_default()
                    }
                    _ => Vec::new(),
                };
                return (start + at + 1, starting(found, value));
            }
            _ => Vec::new(),
        };
        (start, starting(all, last))
    }
}

fn all_of(list: &Value) -> Result<Vec<Value>> {
    match list {
        Value::List(all) => Ok(all.items.borrow().clone()),
        _ => Err("E1211: List required for argument 1"),
    }
}

fn starting(mut all: Vec<Vec<u8>>, word: &[u8]) -> Vec<Vec<u8>> {
    all.retain(|name| name.starts_with(word));
    all
}

/// Whether a group that a command names has a sign: * is all of them, and nothing is the one that
/// has no name.
fn in_group(sign: &Placed, group: &[u8]) -> bool {
    group == b"*" || sign.group == group
}

fn listed(sign: &Defined) -> Vec<u8> {
    let mut text = [b"sign ", &sign.name[..]].concat();
    if !sign.icon.is_empty() {
        text.extend([b" icon=", &sign.icon[..], b" (not supported)"].concat());
    }
    if !sign.text.is_empty() {
        text.extend([b" text=", &sign.text[..]].concat());
    }
    if let Some(priority) = sign.priority {
        text.extend(format!(" priority={priority}").bytes());
    }
    for (key, look) in LOOKS.iter().zip(&sign.looks) {
        if !look.is_empty() {
            text.extend([b" ", key.as_bytes(), b"=", look].concat());
        }
    }
    text
}

fn described(sign: &Defined) -> Value {
    let texts = [
        ("name", &sign.name),
        ("icon", &sign.icon),
        ("text", &sign.text),
    ];
    let looks = LOOKS.iter().copied().zip(&sign.looks);
    let all = texts.into_iter().chain(looks);
    let all = all.filter(|(_, text)| !text.is_empty());
    let all = all.map(|(key, text)| (key, Text(text.clone())));
    let priority = sign.priority.map(|n| ("priority", Number(n)));
    dictionary(all.chain(priority))
}
