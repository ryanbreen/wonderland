//! The functions for the properties of texts: Vim's reference manual, textprop.txt.
use super::{
    buffer::properties::{Aligned, Kind, Property, Settings, Virtual},
    colors::Look,
    editing::{dictionary, item, NO_BUFFER},
    texts::{about, LIST},
    value::Value,
    Editor, Result,
};
use bu_bytes::ByteSlice;
use std::{cell::RefCell, io::Write, rc::Rc};
use Value::{List, Number, Text};

const NO_ROW: &str = "E966: Invalid line number:";
const NO_COLUMN: &str = "E964: Invalid column number:";
const NO_NAME: &str = "E965: Missing property type name";
const NO_KIND: &str = "E971: Property type %s does not exist";
const NO_GROUP: &str = "E970: Unknown highlight group name: '%s'";
const NOTHING_SOUGHT: &str = "E968: Need at least one of 'id' or 'type'";
const WRONG_VALUE: &str = "E475: Invalid value for argument %s";
const RANGE: &str = "E16: Invalid range";
const WRONG: &str = "E474: Invalid argument";

/// The types of properties, and what the next text of one gets as its number.
#[derive(Default)]
pub(crate) struct Kinds {
    all: Vec<Rc<Kind>>,
    last: i64,
    /// A property had a negative number of its own.
    negative: bool,
}

/// A look of some bytes of a line.
#[derive(Clone, Copy, Debug)]
pub struct Marked {
    pub from: usize,
    pub to: usize,
    pub look: Look,
    /// It is on top of the look of the syntax, or takes its place.
    pub combine: bool,
    pub over: bool,
}

/// A text that a line shows and that is not a part of it.
pub struct Floating {
    /// The byte that it stands before, where it is inside the line.
    pub at: usize,
    pub side: Aligned,
    pub padding: usize,
    pub wrap: bool,
    pub text: Vec<u8>,
    pub look: Look,
}

/// Which properties a function is for.
struct Sought {
    id: Option<i64>,
    kinds: Vec<Rc<Kind>>,
    both: bool,
}
impl Sought {
    fn fits(&self, own: &Property) -> bool {
        let id = self.id == Some(own.id);
        let kind = self.kinds.iter().any(|kind| Rc::ptr_eq(kind, &own.kind));
        match self.both {
            true => id && kind,
            false => id || kind,
        }
    }
}

/// The number of an item, or what it is without one.
fn number(what: &Value, name: &str, usual: i64) -> Result<i64> {
    item(what, name).map_or(Ok(usual), |value| value.number())
}
fn is_on(what: &Value, name: &str, usual: bool) -> Result<bool> {
    Ok(number(what, name, i64::from(usual))? != 0)
}

/// A property as the functions say it.
fn described(own: &Property, row: Option<usize>) -> Value {
    let truth = |on: bool| Number(i64::from(on));
    let mut all = vec![
        ("type_bufnr", Number(own.kind.file as i64)),
        ("start", truth(own.starts)),
        ("end", truth(own.ends)),
    ];
    if let Some(row) = row {
        all.push(("lnum", Number(row as i64)));
    }
    if !own.kind.gone.get() {
        all.push(("type", Text(own.kind.name.clone())));
    }
    let inside = own.side() == Aligned::Inside;
    all.push(("col", Number(if inside { own.from as i64 + 1 } else { 0 })));
    match &own.shown {
        None => {
            all.push(("length", Number((own.to - own.from) as i64)));
            all.push(("id", Number(own.id)));
        }
        Some(shown) => {
            all.push(("text", Text(shown.text.clone())));
            let side = match shown.side {
                Aligned::Above => "above",
                Aligned::Right => "right",
                Aligned::Below => "below",
                Aligned::Inside | Aligned::After => "",
            };
            if !side.is_empty() {
                all.push(("text_align", side.as_bytes().into()));
            }
            if shown.padding > 0 {
                all.push(("text_padding_left", Number(shown.padding as i64)));
            }
            if let Some(wrap) = shown.wrap {
                let wrap = if wrap { "wrap" } else { "truncate" };
                all.push(("text_wrap", wrap.as_bytes().into()));
            }
        }
    }
    dictionary(all)
}

impl Editor {
    /// The file that a dictionary names with bufnr, or the one that is edited.
    fn property_file(&mut self, what: Option<&Value>) -> Result<(usize, bool)> {
        let Some(file) = what.and_then(|what| item(what, "bufnr")) else {
            return Ok((self.number, false));
        };
        match self.buffer_named(&file)? {
            Some(file) => Ok((file, true)),
            None => {
                let text = file.text()?;
                Err(self.blame(&text, NO_BUFFER))
            }
        }
    }
    /// The file that a type is only for, or 0.
    fn kind_file(&mut self, what: Option<&Value>) -> Result<usize> {
        let (file, named) = self.property_file(what)?;
        Ok(if named { file } else { 0 })
    }
    fn property_kind(&self, name: &[u8], file: usize) -> Option<Rc<Kind>> {
        let like = |kind: &&Rc<Kind>| kind.file == file && kind.name == name;
        self.props.all.iter().find(like).cloned()
    }
    /// The type that a property of a file means by a name.
    /// The first property of a type, and of a number where that is not 0, in some lines: its line
    /// and its bytes from one to another.
    pub fn property_among(
        &self,
        name: &[u8],
        id: i64,
        rows: std::ops::Range<usize>,
    ) -> Option<(usize, usize, usize)> {
        let kind = self.kind_for(name, self.number).ok()?;
        rows.into_iter().find_map(|row| {
            let line = self.buffer.shared_line(row)?;
            let own = line.properties().iter().find(|own| {
                Rc::ptr_eq(&own.kind, &kind) && (id == 0 || own.id == id) && own.shown.is_none()
            })?;
            // It can end after its line does.
            let end = line.len();
            Some((row, own.from.min(end), own.to.min(end)))
        })
    }
    pub(crate) fn knows_property(&self, name: &[u8], file: usize) -> bool {
        self.kind_for(name, file).is_ok()
    }
    fn kind_for(&self, name: &[u8], file: usize) -> Result<Rc<Kind>> {
        let own = self.property_kind(name, file);
        own.or_else(|| self.property_kind(name, 0))
            .ok_or_else(|| about(name, NO_KIND))
    }
    /// The settings of a type that a dictionary has take the place of the ones that it has not.
    fn kind_settings(&mut self, what: &Value, settings: &mut Settings) -> Result<()> {
        if let Some(group) = item(what, "highlight") {
            let name = group.text()?;
            if name.is_empty() || !self.colors.has(&name) {
                return Err(about(name, NO_GROUP));
            }
            settings.highlight = Some(name);
        }
        settings.priority = number(what, "priority", settings.priority)?;
        settings.combine = is_on(what, "combine", settings.combine)?;
        settings.over = is_on(what, "override", settings.over)?;
        for (at, name) in ["start_incl", "end_incl"].into_iter().enumerate() {
            settings.incl[at] = is_on(what, name, settings.incl[at])?;
        }
        Ok(())
    }

    /// The functions of this file.
    pub(crate) fn on_properties(
        &mut self,
        name: &[u8],
        given: &[Value],
        _: &mut dyn Write,
    ) -> Result<Option<Value>> {
        let Some(what) = name.strip_prefix(b"prop_") else {
            return Ok(None);
        };
        let done = match what {
            b"type_add" | b"type_change" => self.set_kind(given, what == b"type_add")?,
            b"type_delete" => {
                let file = self.kind_file(given.get(1))?;
                if let Some(kind) = self.property_kind(&given[0].text()?, file) {
                    kind.gone.set(true);
                    self.props.all.retain(|own| !Rc::ptr_eq(own, &kind));
                }
                Number(0)
            }
            b"type_get" => {
                let file = self.kind_file(given.get(1))?;
                let Some(kind) = self.property_kind(&given[0].text()?, file) else {
                    return Ok(Some(dictionary([])));
                };
                let own = kind.settings.borrow();
                let truth = |on: bool| Number(i64::from(on));
                let mut all = vec![
                    ("priority", Number(own.priority)),
                    ("combine", truth(own.combine)),
                    ("start_incl", truth(own.incl[0])),
                    ("end_incl", truth(own.incl[1])),
                ];
                if let Some(group) = &own.highlight {
                    all.push(("highlight", Text(self.colors.written(group))));
                }
                if file > 0 {
                    all.push(("bufnr", Number(file as i64)));
                }
                dictionary(all)
            }
            b"type_list" => {
                let file = self.kind_file(given.first())?;
                let all = self.props.all.iter().filter(|kind| kind.file == file);
                let all = all.map(|kind| Text(kind.name.clone()));
                all.collect::<Vec<_>>().into()
            }
            b"add" => self.place_property(given)?,
            b"add_list" => self.place_properties(&given[0], &given[1])?,
            b"clear" => {
                let (file, _) = self.property_file(given.get(2))?;
                let from = given[0].number()?;
                let to = given.get(1).map_or(Ok(from), Value::number)?;
                if let Some(buffer) = self.buffer_of(file).filter(|text| text.has_properties()) {
                    for row in from.max(1)..=to.min(buffer.len() as i64) {
                        let row = row as usize;
                        if !buffer.properties(row).is_empty() {
                            buffer.put_properties(row, Vec::new());
                        }
                    }
                }
                Number(0)
            }
            b"list" => self.list_properties(given)?,
            b"find" => self.find_property(given)?,
            b"remove" => Number(self.remove_properties(given)?),
            _ => return Ok(None),
        };
        Ok(Some(done))
    }
    fn set_kind(&mut self, given: &[Value], new: bool) -> Result<Value> {
        let name = given[0].text()?;
        if name.is_empty() {
            return Err(about("\"\"", "E475: Invalid argument:"));
        }
        let file = self.kind_file(given.get(1))?;
        let known = self.property_kind(&name, file);
        let kind = match (known, new) {
            (Some(_), true) => {
                return Err(about(name, "E969: Property type %s already defined"));
            }
            (None, false) => return Err(about(name, NO_KIND)),
            (Some(kind), _) => kind,
            (None, _) => {
                let kind = Rc::new(Kind {
                    name,
                    file,
                    settings: RefCell::default(),
                    gone: false.into(),
                });
                // Measured: it is there also if something about it is wrong.
                self.props.all.push(kind.clone());
                kind
            }
        };
        let mut settings = kind.settings.borrow().clone();
        let done = self.kind_settings(&given[1], &mut settings);
        *kind.settings.borrow_mut() = settings;
        self.touch_properties();
        done.map(|()| Number(0))
    }
    /// The looks of properties may be others.
    fn touch_properties(&mut self) {
        self.props_version += 1;
    }
    /// The number that a dictionary gives its properties.
    fn property_id(&mut self, what: &Value) -> Result<i64> {
        let id = number(what, "id", 0)?;
        if id < 0 && self.props.last < 0 {
            return Err("E1293: Cannot use a negative id after adding a textprop with text");
        }
        self.props.negative |= id < 0;
        Ok(id)
    }
    /// Put a property on the bytes from one place to another, both from 1. An end after the text
    /// counts as one byte more.
    fn put_property(
        &mut self,
        file: usize,
        kind: &Rc<Kind>,
        id: i64,
        [first, col, last, end]: [i64; 4],
    ) -> Result<()> {
        let editor_text = self
            .buffer_of(file)
            .ok_or("E275: Cannot add text property to unloaded buffer")?;
        let rows = editor_text.len().max(1) as i64;
        for row in [first, last] {
            if row < 1 || row > rows {
                return Err(about(row.to_string(), NO_ROW));
            }
        }
        if last < first {
            return Err(about(last.to_string(), NO_ROW));
        }
        let width = |row: i64| editor_text.line(row as usize).map_or(0, <[u8]>::len) as i64;
        let (length, there) = (width(first), width(last));
        if col < 1 || col > length + 2 {
            return Err(about(col.to_string(), NO_COLUMN));
        }
        // Measured: a property has at most the bytes of its line and one more, wherever it is.
        let (start, usual) = if first == last {
            (col, length)
        } else {
            (1, there)
        };
        let end = end.clamp(start, start + usual + 1);
        for row in first..=last {
            let from = if row == first { col - 1 } else { 0 };
            let to = match row == last {
                true => end - 1,
                false => width_of(editor_text, row) + 1,
            };
            let new = Property {
                id,
                kind: kind.clone(),
                from: from as usize,
                to: to.max(from) as usize,
                starts: row == first,
                ends: row == last,
                shown: None,
            };
            editor_text.add_property(row as usize, new);
        }
        self.touch_properties();
        Ok(())
    }
    /// prop_add()
    pub(crate) fn place_property(&mut self, given: &[Value]) -> Result<Value> {
        let (row, col, what) = (given[0].number()?, given[1].number()?, &given[2]);
        let (file, _) = self.property_file(Some(what))?;
        let named = item(what, "type").ok_or(NO_NAME)?.text()?;
        let text = item(what, "text").map(|text| text.text()).transpose()?;
        let mut last = number(what, "end_lnum", row)?;
        if last < row {
            return Err(about("end_lnum", WRONG_VALUE));
        }
        let length = item(what, "length")
            .map(|length| length.number())
            .transpose()?;
        let end = item(what, "end_col").map(|end| end.number()).transpose()?;
        if text.is_some() && (length.is_some() || end.is_some() || item(what, "end_lnum").is_some())
        {
            return Err("E1305: Cannot use \"length\", \"end_col\" and \"end_lnum\" with \"text\"");
        }
        let end = match (length, end) {
            (Some(length), _) => {
                if length < 0 || last > row {
                    return Err(about("length", WRONG_VALUE));
                }
                last = row;
                col.saturating_add(length)
            }
            (None, Some(end)) if end <= 0 => return Err(about("end_col", WRONG_VALUE)),
            (None, Some(end)) => end,
            (None, None) if last > row => 1,
            (None, None) => col,
        };
        let id = self.property_id(what)?;
        let Some(text) = text else {
            let kind = self.kind_for(&named, file)?;
            if col < 1 {
                return Err(about(col.to_string(), NO_COLUMN));
            }
            self.put_property(file, &kind, id, [row, col, last, end])?;
            return Ok(Number(id));
        };
        let align = item(what, "text_align")
            .map(|side| side.text())
            .transpose()?;
        let wrap = item(what, "text_wrap")
            .map(|wrap| wrap.text())
            .transpose()?;
        let padding = number(what, "text_padding_left", 0)?;
        if align.is_some() && col != 0 {
            return Err("E1294: Can only use text_align when column is zero");
        }
        let side = match align.as_deref() {
            _ if col != 0 => Aligned::Inside,
            None | Some(b"after") => Aligned::After,
            Some(b"right") => Aligned::Right,
            Some(b"below") => Aligned::Below,
            Some(b"above") => Aligned::Above,
            Some(other) => {
                return Err(about([b"text_align: ", other].concat(), WRONG_VALUE));
            }
        };
        if padding < 0 {
            return Err(about(
                "text_padding_left",
                "E487: Argument must be positive:",
            ));
        }
        if padding > 0 && col != 0 {
            return Err("E1296: Can only use left padding when column is zero");
        }
        let wrap = match wrap.as_deref() {
            None => None,
            Some(b"wrap") => Some(true),
            Some(b"truncate") => Some(false),
            Some(other) => return Err(about([b"text_wrap: ", other].concat(), WRONG_VALUE)),
        };
        if self.props.negative {
            return Err(
                "E1339: Cannot add a textprop with text after using a textprop with a negative id",
            );
        }
        let kind = self.kind_for(&named, file)?;
        let id = self.props.last - 1;
        let buffer = self
            .buffer_of(file)
            .ok_or("E275: Cannot add text property to unloaded buffer")?;
        let rows = buffer.len().max(1) as i64;
        if row < 1 || row > rows {
            return Err(about(row.to_string(), NO_ROW));
        }
        if col < 0 || col > width_of(buffer, row) + 2 {
            return Err(about(col.to_string(), NO_COLUMN));
        }
        let shown = Virtual {
            // Measured: a character that would not be one of a line is a space.
            text: text
                .iter()
                .map(|&b| if b.is_ascii_control() { b' ' } else { b })
                .collect(),
            side,
            padding: padding as usize,
            wrap,
        };
        let from = (col.max(1) - 1) as usize;
        let new = Property {
            id,
            kind,
            from,
            to: from,
            starts: true,
            ends: true,
            shown: Some(Rc::new(shown)),
        };
        buffer.add_property(row as usize, new);
        self.props.last = id;
        self.touch_properties();
        Ok(Number(id))
    }
    /// prop_add_list()
    fn place_properties(&mut self, what: &Value, items: &Value) -> Result<Value> {
        let named = item(what, "type").ok_or(NO_NAME)?.text()?;
        let (file, _) = self.property_file(Some(what))?;
        let usual = self.property_id(what)?;
        let kind = self.kind_for(&named, file)?;
        let List(all) = items else {
            return Err(LIST);
        };
        let all = all.items.borrow().clone();
        for one in all {
            let List(one) = one else {
                return Err(LIST);
            };
            let one = one.items.borrow().clone();
            let mut place = [0; 4];
            for (at, place) in place.iter_mut().enumerate() {
                *place = match one.get(at) {
                    Some(Number(n)) => *n,
                    _ => return Err(WRONG),
                };
            }
            let id = one.get(4).map_or(Ok(usual), Value::number)?;
            self.put_property(file, &kind, id, place)?;
        }
        Ok(Number(0))
    }
    /// prop_list()
    fn list_properties(&mut self, given: &[Value]) -> Result<Value> {
        let row = given[0].number()?;
        let what = given.get(1);
        let (file, _) = self.property_file(what)?;
        let rows = match self.buffer_of(file) {
            Some(buffer) => buffer.len().max(1) as i64,
            None => return Err(RANGE),
        };
        let end = what.and_then(|what| item(what, "end_lnum"));
        let end = end.map(|end| end.number()).transpose()?;
        let last = match end {
            Some(end) if end < 0 => end + rows + 1,
            Some(end) => end.min(rows),
            None => row,
        };
        let mut kinds = None;
        if let Some(names) = what.and_then(|what| item(what, "types")) {
            let List(names) = names else {
                return Err("E714: List required");
            };
            let mut all = Vec::new();
            for name in names.items.borrow().iter() {
                all.push(self.kind_for(&name.text()?, file)?);
            }
            kinds = Some(all).filter(|all| !all.is_empty());
        }
        let mut ids = None;
        if let Some(own) = what.and_then(|what| item(what, "ids")) {
            let List(own) = own else {
                return Err("E714: List required");
            };
            let own = own.items.borrow();
            let own = own.iter().map(|id| match id {
                Number(id) => Some(*id),
                _ => None,
            });
            ids = Some(own.collect::<Vec<_>>()).filter(|all| !all.is_empty());
        }
        if row < 1 || row > rows || last < row {
            return Err(RANGE);
        }
        let mut all = Vec::new();
        if let Some(buffer) = self.buffer_of(file) {
            for row in row..=last {
                let row = row as usize;
                let own = buffer.properties(row).iter().filter(|own| {
                    kinds
                        .as_ref()
                        .is_none_or(|kinds| kinds.iter().any(|kind| Rc::ptr_eq(kind, &own.kind)))
                        && ids.as_ref().is_none_or(|ids| ids.contains(&Some(own.id)))
                });
                all.extend(own.map(|own| described(own, end.map(|_| row))));
            }
        }
        Ok(all.into())
    }
    /// What a function looks for: a number, a type, or both.
    fn sought(&mut self, what: &Value, file: usize, listed: bool) -> Result<Sought> {
        let id = item(what, "id").map(|id| id.number()).transpose()?;
        let mut names = Vec::new();
        if let Some(name) = item(what, "type") {
            if listed && item(what, "types").is_some() {
                return Err("E1295: Cannot specify both 'type' and 'types'");
            }
            names.push(name.text()?);
        }
        if let Some(List(all)) = item(what, "types").filter(|_| listed) {
            for name in all.items.borrow().iter() {
                names.push(name.text()?);
            }
        }
        let kinds = names.iter().map(|name| self.kind_for(name, file));
        let kinds = kinds.collect::<Result<Vec<_>>>()?;
        let both = is_on(what, "both", false)?;
        if id.is_none() && kinds.is_empty() {
            return Err(NOTHING_SOUGHT);
        }
        if both && (id.is_none() || kinds.is_empty()) {
            return Err("E860: Need 'id' and 'type' or 'types' with 'both'");
        }
        Ok(Sought { id, kinds, both })
    }
    /// prop_find()
    fn find_property(&mut self, given: &[Value]) -> Result<Value> {
        let what = &given[0];
        let (file, named) = self.property_file(Some(what))?;
        let back = match given.get(1).map(Value::text).transpose()?.as_deref() {
            None | Some(b"f") => false,
            Some(b"b") => true,
            Some(_) => return Err(WRONG),
        };
        let row = item(what, "lnum").map(|row| row.number()).transpose()?;
        let col = item(what, "col").map(|col| col.number()).transpose()?;
        if named && (row.is_none() || col.is_none()) {
            // Measured: without a place nothing is looked for in another text.
            return Ok(dictionary([]));
        }
        let (row, col) = match row {
            Some(row) => (row, col.unwrap_or(1)),
            None => (self.buffer.current().max(1) as i64, self.cursor as i64 + 1),
        };
        let rows = self.buffer_of(file).map_or(0, |text| text.len().max(1)) as i64;
        if row < 1 || row > rows {
            return Err(RANGE);
        }
        let skips = is_on(what, "skipstart", false)?;
        let sought = self.sought(what, file, false)?;
        let Some(buffer) = self.buffer_of(file) else {
            return Ok(dictionary([]));
        };
        let (row, col) = (row as usize, (col.max(1) - 1) as usize);
        // The first line of a property that goes on in others.
        let start = |mut row: usize, own: &Property| {
            let mut own = own.clone();
            while !own.starts && row > 1 {
                let before = buffer.properties(row - 1).iter().rev();
                let like = |last: &&Property| {
                    last.id == own.id && Rc::ptr_eq(&last.kind, &own.kind) && !last.ends
                };
                match before.into_iter().find(like) {
                    Some(before) => own = before.clone(),
                    None => break,
                }
                row -= 1;
            }
            (row, own)
        };
        let mut at = row;
        // The property at the start, which can go on in the lines where the search goes.
        let mut passed: Option<Property> = None;
        while (1..=rows as usize).contains(&at) {
            let all = buffer.properties(at).iter().filter(|own| sought.fits(own));
            let mut fits = |own: &&Property| {
                let like = |last: &Property| last.id == own.id && Rc::ptr_eq(&last.kind, &own.kind);
                if at != row {
                    return own.starts && !passed.as_ref().is_some_and(like);
                }
                let within = own.from <= col && (col < own.to || own.from == col);
                match (within, back) {
                    (true, _) if skips => {
                        passed = (!own.starts).then(|| (*own).clone());
                        false
                    }
                    (true, _) => true,
                    (false, true) => own.from < col && own.starts,
                    (false, false) => own.from > col && own.starts,
                }
            };
            let found = match back {
                true => all.rev().find(&mut fits),
                false => all.into_iter().find(&mut fits),
            };
            if let Some(found) = found {
                let (row, own) = start(at, found);
                return Ok(described(&own, Some(row)));
            }
            at = if back { at - 1 } else { at + 1 };
        }
        Ok(dictionary([]))
    }
    /// prop_remove()
    fn remove_properties(&mut self, given: &[Value]) -> Result<i64> {
        let what = &given[0];
        let first = given.get(1).map(Value::number).transpose()?;
        let last = given.get(2).map(Value::number).transpose()?;
        let (file, _) = self.property_file(Some(what))?;
        let sought = self.sought(what, file, true)?;
        let all = is_on(what, "all", false)?;
        let Some(buffer) = self.buffer_of(file).filter(|text| text.has_properties()) else {
            return Ok(0);
        };
        let rows = buffer.len().max(1) as i64;
        let (first, last) = match first {
            Some(first) => (first, last.unwrap_or(first)),
            None => (1, rows),
        };
        let mut count = 0;
        for row in first.max(1)..=last.min(rows) {
            let row = row as usize;
            let mut own = buffer.properties(row).to_vec();
            let before = count;
            own.retain(|own| {
                // Measured: without `all` it is the first one of each line.
                let gone = (all || count == before) && sought.fits(own);
                count += i64::from(gone);
                !gone
            });
            if count > before {
                buffer.put_properties(row, own);
            }
        }
        self.touch_properties();
        Ok(count)
    }

    /// How the properties of a line look, the ones on top last.
    pub fn marked_looks(&self, row: usize) -> Vec<Marked> {
        let mut all: Vec<_> = self.buffer.properties(row).iter().collect();
        all.retain(|own| own.shown.is_none() && !own.kind.gone.get());
        // Measured: of two with the same priority the later one is on top.
        all.sort_by_key(|own| own.kind.settings.borrow().priority);
        let look = |own: &Property| {
            let settings = own.kind.settings.borrow();
            let group = settings.highlight.as_ref()?;
            Some(Marked {
                from: own.from,
                to: own.to.max(own.from + 1),
                look: self.colors.named(group),
                combine: settings.combine,
                over: settings.over,
            })
        };
        all.into_iter().filter_map(look).collect()
    }
    /// The texts that a line shows and that are not a part of it, in their order.
    pub fn shown_texts(&self, row: usize) -> Vec<Floating> {
        let all = self.buffer.properties(row).iter();
        let mut all: Vec<_> = all
            .filter(|own| own.shown.is_some() && !own.kind.gone.get())
            .collect();
        // Measured: of two in the same place the one that was there first comes first.
        all.sort_by_key(|own| {
            let part = match own.side() {
                Aligned::Above => 0,
                Aligned::Inside => 1,
                Aligned::After => 2,
                Aligned::Right => 3,
                Aligned::Below => 4,
            };
            (part, own.from, std::cmp::Reverse(own.id))
        });
        all.into_iter()
            .filter_map(|own| {
                let shown = own.shown.as_ref()?;
                let settings = own.kind.settings.borrow();
                let group = settings.highlight.as_ref();
                Some(Floating {
                    at: own.from,
                    side: shown.side,
                    padding: shown.padding,
                    wrap: shown.wrap == Some(true),
                    text: shown.text.clone(),
                    look: group.map_or(Look::NONE, |group| self.colors.named(group)),
                })
            })
            .collect()
    }
    /// The column of a character, with the texts that a line shows before it.
    pub(crate) fn shown_column(&self, row: usize, at: usize, columns: crate::Columns) -> usize {
        let line = self.buffer.line(row).unwrap_or_default();
        let mut texts = match self.buffer.has_virtual() {
            true => self.shown_texts(row),
            false => Vec::new(),
        };
        texts.retain(|own| own.side == Aligned::Inside);
        if texts.is_empty() {
            return columns.column(line, at);
        }
        let (mut col, mut texts) = (0, texts.into_iter().peekable());
        let mut along = columns.along(0);
        for (offset, unit) in line.unit_indices() {
            while let Some(own) = texts.next_if(|own| own.at <= offset) {
                col += columns.width(&own.text);
            }
            let cells = along.cells(unit, col);
            if offset >= at {
                let last = unit == bu_bytes::Unit::Scalar('\t') && !columns.list;
                return col + if last { cells.max(1) - 1 } else { 0 };
            }
            col += cells;
        }
        col
    }
    /// A number that is another one when properties may look otherwise.
    pub fn properties_version(&self) -> u64 {
        self.props_version + self.buffer.properties_version()
    }
}

fn width_of(buffer: &super::buffer::Buffer, row: i64) -> i64 {
    buffer.line(row as usize).map_or(0, <[u8]>::len) as i64
}
