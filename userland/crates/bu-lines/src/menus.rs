//! Menus as a terminal has them: Vim's reference manual, gui.txt, menus and popup-menu, and
//! mlang.txt, multilang-menus. How they are listed, found, and offered is measured.
use super::{
    editing::dictionary, endings::Ending, names, script::SAID, seen, settings::INVALID,
    value::Value, Coming, Editor, Lock, Press, Result, WindowCommand, WRITE,
};
use std::{collections::BTreeMap, io::Write};
use Value::{Number, Text};

/// The modes that have menus, in the order of a listing. The last one is for tips.
const SIGNS: [&str; 9] = ["n", "v", "s", "o", "i", "c", "tl", "t", ""];
const MODES: usize = 8;
pub const NORMAL: u16 = 1;
pub const VISUAL: u16 = 2;
pub const SELECT: u16 = 4;
pub const OPERATOR: u16 = 8;
pub const INSERT: u16 = 16;
pub const COMMAND: u16 = 32;
const TERMINAL: u16 = 64;
const TIP: u16 = 128;
/// Those of :menu, of :menu!, and of :amenu.
const PLAIN: u16 = NORMAL | VISUAL | SELECT | OPERATOR;
const BANG: u16 = INSERT | COMMAND;
const EVERY: u16 = PLAIN | BANG;

const USUAL: usize = 500;

/// What a command of the :menu family does.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Menus {
    Make {
        modes: u16,
        again: bool,
        /// Whether each mode is left first: :amenu.
        leaves: bool,
    },
    Remove {
        modes: u16,
    },
    Translate,
    /// Do what an item does.
    Pick,
    /// Show a menu.
    Pop,
}

/// Those that have a mode in their name.
pub(crate) const fn make(modes: u16, again: bool) -> Menus {
    Menus::Make {
        modes,
        again,
        leaves: false,
    }
}
pub(crate) const PLAIN_MENU: Menus = make(PLAIN, true);
pub(crate) const PLAIN_NOREMENU: Menus = make(PLAIN, false);
pub(crate) const PLAIN_UNMENU: Menus = Menus::Remove { modes: PLAIN };
pub(crate) const EVERY_MENU: Menus = Menus::Make {
    modes: EVERY,
    again: true,
    leaves: true,
};
pub(crate) const EVERY_NOREMENU: Menus = Menus::Make {
    modes: EVERY,
    again: false,
    leaves: true,
};
pub(crate) const EVERY_UNMENU: Menus = Menus::Remove { modes: EVERY };
pub(crate) const VISUALS: u16 = VISUAL | SELECT;
pub(crate) const PROGRAM: u16 = TERMINAL;
pub(crate) const TIPS: u16 = TIP;

/// What an item types in a mode.
#[derive(Clone, Debug, Default)]
struct Keys {
    keys: Vec<u8>,
    again: bool,
    local: bool,
    silent: bool,
}

impl Keys {
    fn shown(&self) -> Vec<u8> {
        super::maps::shown_keys(&self.keys)
    }
}

#[derive(Clone, Debug)]
struct Menu {
    /// Its name with the & before the letter that picks it, and what comes after a tab.
    name: Vec<u8>,
    /// The name that a script gave it, if :menutranslate has another one for that.
    english: Option<Vec<u8>>,
    priority: usize,
    /// What is in it, unless it is an item.
    inner: Option<Vec<Menu>>,
    keys: [Option<Keys>; MODES],
    /// The modes in which it can be used.
    on: u16,
}

/// The part of a name before a tab.
fn head(name: &[u8]) -> &[u8] {
    let end = name.iter().position(|b| *b == b'\t');
    &name[..end.unwrap_or(name.len())]
}
/// A name without the & before the letter that picks it.
fn bare(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < name.len() {
        at += usize::from(name[at] == b'&' && at + 1 < name.len());
        out.push(name[at]);
        at += 1;
    }
    out
}
/// The letter that picks it.
fn letter(name: &[u8]) -> Vec<u8> {
    let mut at = 0;
    while at + 1 < name.len() {
        if name[at] == b'&' {
            if name[at + 1] != b'&' {
                let text = String::from_utf8_lossy(&name[at + 1..]);
                return text.chars().take(1).collect::<String>().into();
            }
            at += 1;
        }
        at += 1;
    }
    Vec::new()
}
fn separates(name: &[u8]) -> bool {
    name.len() > 1 && name.starts_with(b"-") && name.ends_with(b"-")
}
/// Whether a menu at the top is not one of those that a person sees there.
fn is_hidden(name: &[u8]) -> bool {
    name.starts_with(b"]") || name.starts_with(b"PopUp") && name.len() > 5
}

fn on_bar(name: &[u8]) -> bool {
    let others = [&b"]"[..], b"PopUp", b"ToolBar", b"WinBar"];
    !others.iter().any(|other| name.starts_with(other))
}

impl Menu {
    fn modes(&self) -> u16 {
        if let Some(inner) = &self.inner {
            return inner.iter().fold(0, |all, menu| all | menu.modes());
        }
        let has = |at: &usize| self.keys[*at].is_some();
        (0..MODES).filter(has).fold(0, |all, at| all | 1 << at)
    }
    fn is_named(&self, part: &[u8]) -> bool {
        let fits = |name: &[u8]| head(name) == part || bare(head(name)) == part;
        fits(&self.name) || self.english.as_deref().is_some_and(fits)
    }
    fn display(&self) -> Vec<u8> {
        bare(head(&self.name))
    }
}

/// Take a word off a text, up to a blank that no backslash or Ctrl-V is in front of.
fn word<'a>(rest: &mut &'a [u8]) -> &'a [u8] {
    let mut end = 0;
    while end < rest.len() && !b" \t".contains(&rest[end]) {
        end += 1 + usize::from(b"\\\x16".contains(&rest[end]) && end + 1 < rest.len());
    }
    let (word, after) = rest.split_at(end);
    *rest = after.trim_ascii_start();
    word
}

/// The names in a path, with `<Tab>` as a tab.
fn parts(path: &[u8]) -> Vec<Vec<u8>> {
    let mut out = vec![Vec::new()];
    let mut rest = path;
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        if b == b'\\' && tail.is_empty() {
            break;
        }
        let one = match b {
            b'\\' | 22 if !tail.is_empty() => {
                rest = &tail[1..];
                tail[0]
            }
            b'.' => {
                out.push(Vec::new());
                continue;
            }
            b'<' if tail.len() > 3 && tail[..4].eq_ignore_ascii_case(b"tab>") => {
                rest = &tail[4..];
                b'\t'
            }
            _ => b,
        };
        out.last_mut().expect("There is always one").push(one);
    }
    if out.len() > 1 && out.last().is_some_and(Vec::is_empty) {
        out.pop();
    }
    out
}
/// A name as a path has it.
fn escaped(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for &b in name {
        if b" .\\\t".contains(&b) {
            out.push(b'\\');
        }
        out.push(b);
    }
    out
}

/// The menus that are there, and other names for some.
#[derive(Default)]
pub(crate) struct AllMenus {
    all: Vec<Menu>,
    /// Those in the first row of a window, by its identity.
    bars: BTreeMap<usize, Vec<Menu>>,
    names: Vec<(Vec<u8>, Vec<u8>)>,
}

/// A menu that is shown until something is picked: the name of each row and the path to its
/// item, or None for a separator.
#[derive(Clone, Debug, Default)]
pub struct Shown {
    pub rows: Vec<Option<(Vec<u8>, Vec<u8>)>>,
    /// The mode whose items it has.
    pub mode: u16,
    /// The row that the next Enter picks.
    pub picked: Option<usize>,
    /// The cell of the screen that it belongs to, if that is not the one of the cursor.
    pub at: Option<(usize, usize)>,
    /// Where the pointer was when the menu came, and whether it has moved since. To let go of
    /// a button where it was pressed picks nothing.
    pub pointer: Option<(usize, usize)>,
    pub moved: bool,
    /// Where it was drawn last, and the rows of the screen as they are without it.
    pub area: Area,
    pub under: Vec<Vec<u8>>,
    /// How it ended, with the row that was picked.
    pub ended: Option<Option<usize>>,
}

/// The cells of the screen that a menu has.
#[derive(Clone, Copy, Debug, Default)]
pub struct Area {
    pub top: usize,
    pub left: usize,
    pub height: usize,
    pub width: usize,
}

impl Shown {
    /// The path to the item that a row stands for.
    pub fn path(&self, row: Option<usize>) -> Option<Vec<u8>> {
        let (_, path) = self.rows.get(row?)?.as_ref()?;
        Some(path.clone())
    }
}

fn no_menu(name: &[u8]) -> Vec<u8> {
    [b"E329: No menu \"", name, b"\""].concat()
}
const NOT_SUB: &str = "E327: Part of menu-item path is not sub-menu";
const OTHER_MODE: &str = "E328: Menu only exists in another mode";

/// Put a menu where its priority says, unless it is there.
fn place<'a>(level: &'a mut Vec<Menu>, new: Menu, top: bool, find: &[&[u8]]) -> &'a mut Menu {
    let known = find
        .iter()
        .find_map(|part| level.iter().position(|menu| menu.is_named(part)));
    let at = known.unwrap_or_else(|| {
        // Measured: a menu goes after those of the bar alone, and an item after all.
        let before = |menu: &Menu| menu.priority <= new.priority && (!top || on_bar(&menu.name));
        let at = level.iter().rposition(before).map_or(0, |at| at + 1);
        level.insert(at, new);
        at
    });
    &mut level[at]
}

/// Take something out of the modes of a menu and of what is in it.
fn strip(menu: &mut Menu, modes: u16) {
    match &mut menu.inner {
        Some(inner) => {
            inner.iter_mut().for_each(|menu| strip(menu, modes));
            inner.retain(|menu| menu.modes() != 0);
        }
        None => {
            for (at, keys) in menu.keys.iter_mut().enumerate() {
                if modes & 1 << at != 0 {
                    *keys = None;
                }
            }
            // A tip alone is no item.
            if modes != TIP && menu.keys[..MODES - 1].iter().all(Option::is_none) {
                menu.keys[MODES - 1] = None;
            }
        }
    }
}

type Failure = Vec<u8>;

/// Remove what a path leads to.
fn remove(
    level: &mut Vec<Menu>,
    path: &[Vec<u8>],
    modes: u16,
    top: bool,
) -> std::result::Result<(), Failure> {
    let Some((first, rest)) = path.split_first().filter(|_| !top || !level.is_empty()) else {
        return Ok(());
    };
    if first == b"*" && rest.is_empty() && top {
        level.iter_mut().for_each(|menu| strip(menu, modes));
    } else {
        let part = head(first);
        let found = level.iter_mut().find(|menu| menu.is_named(part));
        let menu = found.ok_or_else(|| no_menu(part))?;
        if menu.inner.is_none() && !rest.is_empty() {
            return Err(NOT_SUB.into());
        }
        if menu.modes() & modes == 0 {
            return Err(OTHER_MODE.into());
        }
        match &mut menu.inner {
            Some(inner) if !rest.is_empty() => remove(inner, rest, modes, false)?,
            _ => strip(menu, modes),
        }
    }
    level.retain(|menu| menu.modes() != 0);
    Ok(())
}

/// Allow what a path leads to, or not.
fn turn(
    level: &mut [Menu],
    path: &[Vec<u8>],
    modes: u16,
    on: bool,
) -> std::result::Result<(), Failure> {
    let Some((first, rest)) = path.split_first() else {
        return Ok(());
    };
    let set = |menu: &mut Menu| match on {
        true => menu.on |= modes,
        false => menu.on &= !modes,
    };
    if first == b"*" && rest.is_empty() {
        level.iter_mut().for_each(set);
        return Ok(());
    }
    let part = head(first);
    let found = level.iter_mut().find(|menu| menu.is_named(part));
    let menu = found.ok_or_else(|| no_menu(part))?;
    let other = menu.modes() & modes == 0;
    match &mut menu.inner {
        None if !rest.is_empty() => Err(NOT_SUB.into()),
        _ if other => Err(OTHER_MODE.into()),
        Some(inner) if !rest.is_empty() => turn(inner, rest, modes, on),
        _ => {
            set(menu);
            Ok(())
        }
    }
}

/// The menu that a path leads to.
fn found<'a>(level: &'a [Menu], path: &[Vec<u8>]) -> std::result::Result<&'a Menu, Failure> {
    let mut level = level;
    let mut parts = path.iter().peekable();
    while let Some(part) = parts.next() {
        let part = head(part);
        let menu = level.iter().find(|menu| menu.is_named(part));
        let menu = menu.ok_or_else(|| no_menu(part))?;
        if parts.peek().is_none() {
            return Ok(menu);
        }
        level = menu.inner.as_deref().ok_or(NOT_SUB)?;
    }
    Err(no_menu(b""))
}

impl From<&Menu> for Vec<u8> {
    fn from(menu: &Menu) -> Self {
        menu.name.clone()
    }
}

/// The lines of a listing for a menu and what is in it.
fn list(menu: &Menu, modes: u16, depth: usize, lines: &mut Vec<(Option<usize>, Vec<u8>)>) {
    if menu.modes() & modes == 0 {
        return;
    }
    let start = format!("{:1$}{2} ", "", 2 * depth, menu.priority);
    lines.push((
        Some(start.len()),
        [start.as_bytes(), &shown_name(&menu.name)].concat(),
    ));
    let inner = menu.inner.iter().flatten();
    for inner in inner.filter(|menu| !is_hidden(&menu.name)) {
        list(inner, modes, depth + 1, lines);
    }
    for (at, keys) in menu.keys.iter().enumerate() {
        let Some(keys) = keys.as_ref().filter(|_| modes & 1 << at != 0) else {
            continue;
        };
        let sign = |is: bool, sign: u8| if is { sign } else { b' ' };
        let again = match (keys.local, keys.again) {
            (true, _) => b'&',
            (_, again) => sign(!again, b'*'),
        };
        let mut line = format!("{:1$}{2}", "", 2 * depth + 4, SIGNS[at]).into_bytes();
        line.extend([again, sign(keys.silent, b's')]);
        line.extend([sign(menu.on & 1 << at == 0, b'-'), b' ']);
        line.extend(match at {
            7 => seen(&keys.keys).into_owned(),
            _ => seen(&keys.shown()).into_owned(),
        });
        lines.push((None, line));
    }
}

/// A name in a list, where a tab is seen too.
fn shown_name(name: &[u8]) -> Vec<u8> {
    let parts: Vec<_> = name.split(|b| *b == b'\t').map(seen).collect();
    parts.join(&b"^I"[..])
}

/// The bits of the modes that a letter names, for menu_info().
fn modes_of(letters: &[u8]) -> u16 {
    match letters {
        [b'n', ..] => NORMAL,
        [b'v', ..] => VISUALS,
        [b'x', ..] => VISUAL,
        [b's', ..] => SELECT,
        [b'o', ..] => OPERATOR,
        [b'i', ..] => INSERT,
        [b'c', ..] => COMMAND,
        [b't', b'l', ..] => TERMINAL,
        [b't', ..] => TIP,
        [b'!', ..] => BANG,
        [b'a', ..] => EVERY,
        _ => PLAIN,
    }
}
/// How menu_info() names some modes. Measured: only the first of these names that fits.
fn named_modes(modes: u16) -> Vec<u8> {
    let kinds = [
        (EVERY, "a"),
        (PLAIN, " "),
        (BANG, "!"),
        (VISUALS, "v"),
        (VISUAL, "x"),
        (SELECT, "s"),
        (OPERATOR, "o"),
        (INSERT, "i"),
        (TERMINAL, "tl"),
        (COMMAND, "c"),
        (NORMAL, "n"),
        (TIP, "t"),
    ];
    let name = kinds.iter().find(|(bits, _)| modes & bits == *bits);
    name.map_or(Vec::new(), |(_, name)| name.as_bytes().to_vec())
}

impl Editor {
    fn say_menu(&mut self, text: impl Into<Vec<u8>>) -> &'static str {
        self.detail = text.into();
        SAID
    }
    /// The menus among which a path starts.
    fn menus_of(&self, first: &[u8]) -> &[Menu] {
        match first.starts_with(b"WinBar") {
            true => self.menus.bars.get(&self.window_id).map_or(&[], |all| all),
            false => &self.menus.all,
        }
    }
    fn menus_to_change(&mut self, first: &[u8]) -> &mut Vec<Menu> {
        match first.starts_with(b"WinBar") {
            true => self.menus.bars.entry(self.window_id).or_default(),
            false => &mut self.menus.all,
        }
    }
    /// A menu for each of some modes goes along with PopUp. Measured: an item is in it for all
    /// the modes of the command, and leaves it as a whole.
    fn with_popups(path: &[Vec<u8>], modes: u16, there: u16) -> Vec<(Vec<Vec<u8>>, u16)> {
        let mut all = vec![(path.to_vec(), modes)];
        if path[0] == b"PopUp" {
            for (at, sign) in SIGNS[..6].iter().enumerate() {
                if modes & 1 << at != 0 {
                    let mut path = path.to_vec();
                    path[0].extend(sign.bytes());
                    all.push((path, there));
                }
            }
        }
        all
    }

    pub(crate) fn menu_command(
        &mut self,
        what: Menus,
        bang: bool,
        range: Option<(usize, usize)>,
        args: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        let modes = match what {
            Menus::Translate if !bang => return self.translate_menu(args),
            Menus::Pick if !bang => return self.pick_menu(range, args, out),
            Menus::Pop => return self.pop_menu(args, out),
            Menus::Make { modes, leaves, .. } if !leaves && modes == PLAIN && bang => BANG,
            Menus::Remove { modes } if modes == PLAIN && bang => BANG,
            _ if bang => return Err(super::own::NO_BANG),
            Menus::Make { modes, .. } | Menus::Remove { modes } => modes,
            _ => PLAIN,
        };
        let mut rest = args.trim_ascii_start();
        let (mut silent, mut local) = (false, false);
        while let Some(end) = rest.iter().position(|b| *b == b'>') {
            match rest[..=end].to_ascii_lowercase().as_slice() {
                b"<silent>" => silent = true,
                b"<script>" => local = true,
                b"<special>" => {}
                _ => break,
            }
            rest = rest[end + 1..].trim_ascii_start();
        }
        if rest.starts_with(b"icon=") {
            word(&mut rest);
        }
        let mut priorities = Vec::new();
        let digits = rest
            .iter()
            .take_while(|b| b.is_ascii_digit() || **b == b'.');
        let digits = digits.count();
        if digits > 0 && rest.get(digits).is_some_and(|b| b" \t".contains(b)) {
            for number in rest[..digits].split(|b| *b == b'.') {
                let number = std::str::from_utf8(number)
                    .ok()
                    .and_then(|n| n.parse().ok());
                priorities.push(number.filter(|n| *n != 0).unwrap_or(USUAL));
            }
            rest = rest[digits..].trim_ascii_start();
        } else if let Some((_, count)) = range.filter(|range| range.1 != 0) {
            priorities.push(count);
        }
        let turned = [(&b"enable"[..], true), (b"disable", false)];
        let turned = turned.into_iter().find_map(|(name, on)| {
            let after = rest.strip_prefix(name)?;
            let blank = after.first().is_some_and(|b| b" \t".contains(b));
            blank.then(|| (after.trim_ascii_start(), on))
        });
        let removes = matches!(what, Menus::Remove { .. });
        if let Some((after, on)) = turned {
            rest = after;
            let path = word(&mut rest);
            if !rest.is_empty() {
                return Err(self.blame(rest, "Trailing characters"));
            }
            let path = parts(path);
            for (path, modes) in Self::with_popups(&path, modes, modes) {
                let level = self.menus_to_change(&path[0]);
                if let Err(error) = turn(level, &path, modes, on) {
                    return Err(self.say_menu(error));
                }
            }
            return Ok(());
        }
        let whole = rest;
        let path = word(&mut rest);
        if path.starts_with(b".") {
            return Err(self.say_menu([b"E475: Invalid argument: ", whole].concat()));
        }
        if path.is_empty() || !removes && rest.is_empty() {
            return self.list_menus(&parts(path), path.is_empty(), modes, out);
        }
        let path = parts(path);
        if removes {
            if !rest.is_empty() {
                return Err(self.blame(rest, "Trailing characters"));
            }
            for (path, modes) in Self::with_popups(&path, modes, !0) {
                let level = self.menus_to_change(&path[0]);
                let result = remove(level, &path, modes, true);
                self.menus.bars.retain(|_, bar| !bar.is_empty());
                if let Err(error) = result {
                    return Err(self.say_menu(error));
                }
            }
            return Ok(());
        }
        let Menus::Make { again, leaves, .. } = what else {
            return Ok(());
        };
        let keys = Keys {
            keys: match modes {
                TIP => rest.to_vec(),
                _ => self.typed_keys(rest),
            },
            again,
            local,
            silent,
        };
        for (path, modes) in Self::with_popups(&path, modes, modes) {
            let names = self.menus.names.clone();
            let level = self.menus_to_change(&path[0]);
            let result = add(level, &path, &priorities, &names, modes, leaves, &keys);
            self.menus.bars.retain(|_, bar| !bar.is_empty());
            if let Err(error) = result {
                return Err(self.say_menu(error));
            }
        }
        Ok(())
    }

    fn list_menus(
        &mut self,
        path: &[Vec<u8>],
        all: bool,
        modes: u16,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut lines = Vec::new();
        if all {
            let shown = self.menus.all.iter();
            for menu in shown.filter(|menu| !is_hidden(&menu.name)) {
                list(menu, modes, 0, &mut lines);
            }
        } else {
            match found(self.menus_of(&path[0]), path) {
                Ok(menu) if menu.modes() & modes == 0 => return Err(self.say_menu(OTHER_MODE)),
                Ok(menu) => list(menu, modes, 0, &mut lines),
                Err(error) => return Err(self.say_menu(error)),
            }
        }
        let mut text = b"--- Menus ---\n".to_vec();
        for (_, line) in lines {
            if self.sifts(&line) {
                text.extend(line);
                text.push(b'\n');
            }
        }
        out.write_all(&text).map_err(|_| WRITE)
    }

    /// :menutranslate
    fn translate_menu(&mut self, args: &[u8]) -> Result<()> {
        let mut rest = args.trim_ascii_start();
        if rest.starts_with(b"clear") && rest[5..].trim_ascii().is_empty() {
            self.menus.names.clear();
            return Ok(());
        }
        let (from, to) = (parts(word(&mut rest)), parts(word(&mut rest)));
        match (&from[..], &to[..]) {
            ([from], [to]) if !from.is_empty() && !to.is_empty() && rest.is_empty() => {
                let names = &mut self.menus.names;
                names.retain(|(known, _)| known != from);
                names.push((from.clone(), to.clone()));
                Ok(())
            }
            _ => Err(INVALID),
        }
    }

    /// The mode whose items a command picks, if no letter names it.
    fn menu_mode(&self) -> u16 {
        match self.mode.as_bytes() {
            [b'n', b'i', ..] => INSERT,
            [b'v' | b'V' | 22, ..] => VISUAL,
            [b's' | b'S' | 19, ..] => SELECT,
            [b't', ..] => TERMINAL,
            _ => NORMAL,
        }
    }

    /// :emenu
    fn pick_menu(
        &mut self,
        range: Option<(usize, usize)>,
        args: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        if args.is_empty() {
            return Err("Argument required");
        }
        let mut path = args;
        let mut mode = None;
        if let [letter, b' ' | b'\t', after @ ..] = args {
            mode = Some(match letter {
                b'n' => NORMAL,
                b'v' => VISUAL,
                b's' => SELECT,
                b'o' => OPERATOR,
                b't' => TERMINAL,
                b'i' => INSERT,
                b'c' => COMMAND,
                _ => return Err(self.say_menu([b"E475: Invalid argument: ", args].concat())),
            });
            path = after.trim_ascii_start();
        }
        let names = parts(path);
        let menu = match found(self.menus_of(&names[0]), &names) {
            Ok(menu) if menu.inner.is_some() => {
                return Err("E333: Menu path must lead to a menu item")
            }
            Ok(menu) => menu.clone(),
            Err(error) if error == NOT_SUB.as_bytes() => return Err(NOT_SUB),
            Err(_) => return Err(self.say_menu([b"E334: Menu not found: ", path].concat())),
        };
        let selects = range.filter(|_| mode.is_none());
        let mode = match (mode, selects) {
            (Some(mode), _) => mode,
            (_, Some(_)) => VISUAL,
            _ => self.menu_mode(),
        };
        let later = self.is_typed();
        self.use_item(&menu, mode, selects, later, out)
    }

    fn use_item(
        &mut self,
        menu: &Menu,
        mode: u16,
        selects: Option<(usize, usize)>,
        later: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        let at = mode.trailing_zeros() as usize;
        let Some(keys) = menu.keys[at].clone() else {
            let name = match mode {
                VISUAL => "Visual",
                SELECT => "Select",
                OPERATOR => "Op-pending",
                TERMINAL => "Terminal",
                INSERT => "Insert",
                COMMAND => "Cmdline",
                _ => "Normal",
            };
            let text = format!("E335: Menu not defined for {name} mode");
            return Err(self.say_menu(text));
        };
        let mut before = Vec::new();
        if let Some((low, high)) = selects {
            let last = self.buffer.rows();
            let (low, high) = (low.clamp(1, last), high.clamp(1, last));
            let row = |mark| self.buffer.marked(mark).map(|mark| mark.0).ok();
            before = if (row(b'<'), row(b'>')) == (Some(low), Some(high)) {
                b"gv".to_vec()
            } else {
                self.buffer.focus(low);
                (self.cursor, self.went) = (1, None);
                let down = match high - low {
                    0 => String::new(),
                    rows => format!("{rows}j"),
                };
                format!("V{down}$").into_bytes()
            };
        }
        let feed = super::Feed {
            typed: false,
            before,
            keys: keys.keys,
            mapped: keys.again || keys.local,
            first: true,
            local: keys.local,
            silent: keys.silent,
        };
        // A script goes on when the keys are typed, and what a person typed is done before them.
        if later {
            self.keys_to_type.insert(0, feed);
            return Ok(());
        }
        if self.typist.is_none() {
            return Err("Recursive use of :normal");
        }
        let held = self.buffer.hold(true);
        if !feed.before.is_empty() {
            self.type_keys(&feed.before, false, false, out);
        }
        self.own_keys = feed.local;
        self.type_keys(&feed.keys, false, feed.mapped, out);
        self.buffer.hold(held);
        self.typed = true;
        self.checkpoint()?;
        self.thrown_by_keys()
    }

    /// Whether a command comes from what a person typed, and not from a script.
    fn is_typed(&self) -> bool {
        self.ask && self.sources.is_empty() && self.frames.is_empty()
    }

    /// :popup
    fn pop_menu(&mut self, args: &[u8], out: &mut dyn Write) -> Result<()> {
        if args.is_empty() {
            return Err("Argument required");
        }
        let names = parts(args);
        let menu = match found(self.menus_of(&names[0]), &names) {
            Ok(menu) if menu.inner.is_none() => {
                return Err("E336: Menu path must lead to a sub-menu")
            }
            Ok(_) => names,
            Err(_) => return Err("E337: Menu not found - check menu names"),
        };
        // While a line of the screen is drawn there is none to show it on.
        let free = self.ask && self.lock != Lock::Drawing;
        let shown = free.then(|| self.menu_to_show(&menu, self.menu_mode()));
        let Some(shown) = shown.flatten() else {
            return Ok(());
        };
        if self.is_inside() || self.in_global || !self.is_typed() && !self.starting {
            return self.ask_menu(shown, out);
        }
        (self.pulled, self.popping) = (Some(shown), true);
        Ok(())
    }
    /// Show a menu until the user has done something with it, and do that. Measured: then the
    /// function or the file goes on. Timers go on meanwhile.
    fn ask_menu(&mut self, menu: Shown, out: &mut dyn Write) -> Result<()> {
        self.say_pending(out)?;
        let outer = self.pulled.replace(menu);
        let waited = std::mem::take(&mut self.popping);
        let asker = self.asker.clone();
        let mut result = Ok(());
        let shown = loop {
            if self.next_timer().is_some_and(|left| left.is_zero()) {
                self.run_timers(out);
            }
            match &self.pulled {
                Some(menu) if menu.ended.is_none() && !self.done() => {}
                _ => break self.pulled.take(),
            }
            result = self.window_command(WindowCommand::Redraw, out).map(drop);
            let press = match (self.key_ahead(), &asker) {
                _ if result.is_err() => Press::Gone,
                (Coming::Key(key), _) => Press::Key(key),
                (Coming::End, _) | (_, None) => Press::Gone,
                (_, Some(asker)) => asker.press(self.next_timer()),
            };
            if press == Press::Gone {
                break self.pulled.take();
            }
            let resized = matches!(press, Press::Screen(..));
            result = self
                .window_command(WindowCommand::Menu(press), out)
                .map(drop);
            if resized {
                self.tell_here("VimResized");
            }
        };
        result?;
        if asker.is_some_and(|asker| asker.stopped()) {
            // Ctrl-C ends all that runs, or else nobody can answer any more.
            self.checkpoint()?;
            self.aborted = true;
            return Err(super::REFUSED);
        }
        let shown = shown.unwrap_or_default();
        let path = shown.path(shown.ended.flatten());
        // The keys of the item are none for a menu that was there before.
        let result = path.map_or(Ok(()), |path| self.use_shown(&path, shown.mode, false, out));
        (self.pulled, self.popping) = (outer, waited);
        result
    }
    /// The rows of a menu that can be used in a mode.
    fn menu_to_show(&self, path: &[Vec<u8>], mode: u16) -> Option<Shown> {
        let menu = found(self.menus_of(&path[0]), path).ok()?;
        let start: Vec<Vec<u8>> = path.iter().map(|part| escaped(part)).collect();
        let start = start.join(&b'.');
        let inner = menu.inner.iter().flatten();
        let inner = inner.filter(|menu| menu.modes() & mode != 0 && menu.on & mode != 0);
        let rows = inner.map(|menu| {
            let path = [&start[..], b".", &escaped(&menu.name)].concat();
            (!separates(&menu.name)).then(|| (menu.display(), path))
        });
        let rows: Vec<_> = rows.collect();
        rows.iter().any(Option::is_some).then_some(Shown {
            rows,
            mode,
            ..Shown::default()
        })
    }
    /// Whether the command that was typed last lists menus.
    pub fn lists_menus(&self) -> bool {
        let command = self.last_command();
        let letters = command.iter().take_while(|b| b.is_ascii_alphabetic());
        let name = super::endings::command_named(&command[..letters.count()]);
        name.is_some_and(|name| name.ends_with("menu"))
    }
    /// Show the menu that the right button of the mouse has in a mode, by its letter.
    pub fn show_popup(&mut self, mode: &str) {
        let at = SIGNS.iter().position(|sign| *sign == mode);
        self.pulled = at.and_then(|at| self.popup_of(1 << at));
    }
    fn popup_of(&self, mode: u16) -> Option<Shown> {
        let sign = SIGNS[mode.trailing_zeros() as usize];
        self.menu_to_show(&[[b"PopUp", sign.as_bytes()].concat()], mode)
    }
    /// Do what a row of a menu says that was shown.
    fn use_shown(
        &mut self,
        path: &[u8],
        mode: u16,
        later: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        let names = parts(path);
        match found(self.menus_of(&names[0]), &names).cloned() {
            Ok(menu) => self.use_item(&menu, mode, None, later, out),
            Err(error) => Err(self.say_menu(error)),
        }
    }
    /// The menu that was shown is gone. Do what its row says, if one was picked, and then what
    /// waited for it.
    pub fn leave_menu(
        &mut self,
        path: Option<&[u8]>,
        mode: u16,
        out: &mut dyn Write,
    ) -> Result<()> {
        let later = self.is_typed();
        let result = path.map_or(Ok(()), |path| self.use_shown(path, mode, later, out));
        self.go_on(out).and(result)
    }
    /// The names in the first row of a window and the paths to their items.
    pub fn bar_of(&self, window: usize) -> Vec<(Vec<u8>, Vec<u8>)> {
        let bar = self.menus.bars.get(&window).into_iter().flatten();
        let of = |top: &Menu| {
            let start = [&escaped(&top.name)[..], b"."].concat();
            let inner = top.inner.iter().flatten().cloned();
            let row = |menu: Menu| {
                let path = [&start[..], &escaped(&menu.name)].concat();
                (menu.name, path)
            };
            inner.map(row).collect::<Vec<_>>()
        };
        bar.flat_map(of).collect()
    }
    /// Do what such an item says in Normal mode, if it has something to do there.
    pub fn use_bar(&mut self, path: &[u8], out: &mut dyn Write) -> Result<()> {
        let names = parts(path);
        match found(self.menus_of(&names[0]), &names).cloned() {
            Ok(menu) if menu.modes() & NORMAL != 0 => {
                let later = self.is_typed();
                self.use_item(&menu, NORMAL, None, later, out)
            }
            _ => Ok(()),
        }
    }
    pub fn has_bar(&self, window: usize) -> bool {
        self.menus.bars.contains_key(&window)
    }

    /// menu_info()
    pub(crate) fn menu_info(&self, path: &[u8], modes: &[u8]) -> Value {
        let texts = |menus: &[Menu], top: bool| {
            let menus = menus.iter().filter(|menu| !top || !is_hidden(&menu.name));
            Value::from(menus.map(|menu| Text(menu.display())).collect::<Vec<_>>())
        };
        if path.is_empty() {
            return match self
                .menus
                .all
                .iter()
                .any(|menu| !is_hidden(&menu.name) && menu.name != b"PopUp")
            {
                true => dictionary([("submenus", texts(&self.menus.all, true))]),
                false => dictionary([]),
            };
        }
        let names = parts(path);
        let modes = modes_of(modes);
        let found = found(self.menus_of(&names[0]), &names);
        let Some(menu) = found.ok().filter(|menu| menu.modes() & modes != 0) else {
            return dictionary([]);
        };
        let mut all = vec![
            ("display", Text(menu.display())),
            ("modes", Text(named_modes(menu.modes()))),
            ("name", Text(menu.name.clone())),
            ("priority", Number(menu.priority as i64)),
            ("shortcut", Text(letter(head(&menu.name)))),
        ];
        if menu.name.len() > head(&menu.name).len() {
            let text = &menu.name[head(&menu.name).len() + 1..];
            all.push(("accel", Text(text.to_vec())));
        }
        if let Some(inner) = &menu.inner {
            all.push(("submenus", texts(inner, false)));
            return dictionary(all);
        }
        // The first of the modes that were asked for.
        let first = (0..MODES).find(|at| modes & 1 << at != 0).unwrap_or(0);
        all.push((
            "enabled",
            Value::from_truth(menu.on & menu.modes() & modes != 0),
        ));
        let keys = menu.keys[first].as_ref();
        let is = |what: fn(&Keys) -> bool| Value::from_truth(keys.is_some_and(what));
        all.extend([
            ("noremenu", is(|keys| !keys.again && !keys.local)),
            ("script", is(|keys| keys.local)),
            ("silent", is(|keys| keys.silent)),
        ]);
        all.extend(keys.map(|keys| ("rhs", Text(super::maps::plain_keys(&keys.keys)))));
        dictionary(all)
    }

    /// Whether the last word of a line is a path of menus.
    pub fn is_menu_word(&self, line: &[u8]) -> bool {
        super::further::kind_of_word(self, line).1 == b"menu"
    }

    /// Where the last name of a path starts in the arguments of a command, and what can go on
    /// there.
    pub(crate) fn menu_endings(&self, command: &str, args: &[u8]) -> Option<(usize, Vec<Ending>)> {
        let mut rest = args.trim_ascii_start();
        let digits = rest
            .iter()
            .take_while(|b| b.is_ascii_digit() || **b == b'.');
        let digits = digits.count();
        if digits > 0 && rest.get(digits).is_some_and(|b| b" \t".contains(b)) {
            rest = rest[digits..].trim_ascii_start();
        }
        for name in [&b"enable"[..], b"disable"] {
            let after = rest.strip_prefix(name);
            if let Some(after) = after.filter(|after| after.starts_with(b" ")) {
                rest = after.trim_ascii_start();
            }
        }
        let mut after = rest;
        if word(&mut after).len() < rest.len() {
            return Some((args.len(), Vec::new()));
        }
        let mut at = 0;
        let mut start = 0;
        while at < rest.len() {
            match rest[at] {
                b'\\' | 22 => at += 1,
                b'.' => start = at + 1,
                _ => {}
            }
            at += 1;
        }
        let (path, last) = rest.split_at(start);
        let from = args.len() - last.len();
        let path = parts(path);
        let top = path[0].is_empty();
        let level = match top {
            true => &self.menus.all[..],
            false => match found(self.menus_of(&path[0]), &path) {
                Ok(menu) => menu.inner.as_deref().unwrap_or_default(),
                Err(_) => &[],
            },
        };
        let wild = last.iter().any(|b| b"*?[".contains(b));
        let typed = parts(last).swap_remove(0);
        let pattern = [last, b"*"].concat();
        let every: Vec<usize> = (0..pattern.len()).collect();
        let fits = |name: &[u8]| match wild {
            true => names::matches(&pattern, &every, name),
            false => name.starts_with(&typed),
        };
        let bar = self.menus.bars.get(&self.window_id).filter(|_| top);
        let level = || level.iter().chain(bar.into_iter().flatten());
        let of = |modes: u16| level().filter(move |menu| menu.modes() & modes != 0);
        let modes = match command {
            "tunmenu" => TIP,
            "unmenu" => PLAIN,
            "aunmenu" => EVERY,
            "nunmenu" => NORMAL,
            "vunmenu" => VISUALS,
            "xunmenu" => VISUAL,
            "sunmenu" => SELECT,
            "ounmenu" => OPERATOR,
            "iunmenu" => INSERT,
            "cunmenu" => COMMAND,
            "tlunmenu" => TERMINAL,
            _ => !TIP,
        };
        let mut all = Vec::new();
        for menu in of(modes) {
            if top && is_hidden(&menu.name) {
                continue;
            }
            let line = separates(&menu.name);
            if line && command == "emenu" || menu.inner.is_none() && command == "popup" {
                continue;
            }
            let dot = menu.inner.is_some() && command != "popup";
            let dot = &b"."[..usize::from(dot)];
            let mut add = |name: &[u8]| {
                let name = bare(head(name));
                if fits(&name) {
                    let shown = if line { b"|".to_vec() } else { name.clone() };
                    all.push(Ending {
                        text: [&escaped(&name), dot].concat(),
                        name: [&shown, dot].concat(),
                    });
                }
            };
            add(&menu.name);
            if let Some(name) = &menu.english {
                add(name);
            }
        }
        Some((from, all))
    }
}

/// Make an item and the menus that it is in.
fn add(
    level: &mut Vec<Menu>,
    path: &[Vec<u8>],
    priorities: &[usize],
    names: &[(Vec<u8>, Vec<u8>)],
    modes: u16,
    leaves: bool,
    keys: &Keys,
) -> std::result::Result<(), Failure> {
    let mut level = level;
    let last = path.len() - 1;
    for (at, part) in path.iter().enumerate() {
        let known = head(part);
        if known.is_empty() {
            return Err(b"E792: Empty menu name".into());
        }
        if at < last && separates(part) {
            return Err(b"E332: Separator cannot be part of a menu path".into());
        }
        let exists = level
            .iter()
            .position(|menu| menu.is_named(known) || menu.is_named(&bare(known)));
        if at == 0 && last == 0 {
            let error = match exists.map(|at| level[at].inner.is_some()) {
                Some(true) => "E330: Menu path must not lead to a sub-menu",
                _ => "E331: Must not add menu items directly to menu bar",
            };
            return Err(error.into());
        }
        // Measured: the whole name comes first, and then the one without & and a tab.
        let whole = names
            .iter()
            .find(|(from, _)| from.eq_ignore_ascii_case(part));
        let plain = bare(known);
        let other = whole.or_else(|| {
            let same = |(from, _): &&(Vec<u8>, _)| bare(from).eq_ignore_ascii_case(&plain);
            names.iter().find(same)
        });
        let (name, english) = match other {
            Some((_, to)) => (to.clone(), Some(part.clone())),
            None => (part.clone(), None),
        };
        let new = Menu {
            name: name.clone(),
            english,
            priority: priorities.get(at).copied().unwrap_or(USUAL),
            inner: (at < last).then(Vec::new),
            keys: Default::default(),
            on: if modes == TIP { 0 } else { u16::MAX },
        };
        let translated = head(&name);
        let find = match other {
            Some(_) => [translated, translated],
            None => [known, &plain],
        };
        let menu = place(level, new, at == 0, &find);
        if at < last {
            let Some(inner) = &mut menu.inner else {
                return Err(NOT_SUB.into());
            };
            level = inner;
            continue;
        }
        if menu.inner.is_some() {
            return Err(b"E330: Menu path must not lead to a sub-menu".into());
        }
        for at in (0..MODES).filter(|at| modes & 1 << at != 0) {
            let mode = 1 << at;
            let mut keys = keys.clone();
            if leaves && !keys.keys.is_empty() {
                let (before, after): (&[u8], &[u8]) = match mode {
                    INSERT => (b"\x1c\x0f", b""),
                    NORMAL => (b"", b""),
                    _ => (b"\x03", b"\x1c\x07"),
                };
                keys.keys = [before, &keys.keys, after].concat();
            }
            menu.keys[at] = Some(keys);
        }
        if modes != TIP {
            menu.on |= modes;
        }
        break;
    }
    Ok(())
}
