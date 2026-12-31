//! Events that come in the middle of a change of the files or the windows. Their commands wait
//! until that is done: they run before those of the next event, or after the command that led
//! to them, so that they always find an editor whose parts fit together. Vim's reference
//! manual, autocmd.txt.
use super::{
    buffer::RegisterShape, editing::dictionary, settings::Scope, value::Value, Editor, Result,
    Text as Line,
};
use std::io::Write;
use Value::{Number, Text};

/// Local bound for how many events wait.
const MOST: usize = 10_000;

/// The names of v: that events give a value while their commands run.
pub(crate) const GIVEN: &[(&str, bool)] = &[
    ("char", true),
    ("cmdarg", true),
    ("cmdbang", false),
    ("completed_item", false),
    ("event", false),
    ("fcs_choice", true),
    ("fcs_reason", true),
    ("option_command", true),
    ("option_new", true),
    ("option_old", true),
    ("option_oldglobal", true),
    ("option_oldlocal", true),
    ("option_type", true),
];

/// An event whose commands are still to run.
#[derive(Clone, Default)]
pub(crate) struct Coming {
    pub event: &'static str,
    /// What <afile> and <amatch> are. The second one is the whole name of the first where it
    /// says nothing else.
    pub file: Vec<u8>,
    pub about: Option<Vec<u8>>,
    /// The number of the file that it is about, or 0.
    pub number: usize,
    /// The variables with v: that go with it.
    pub values: Vec<(&'static str, Value)>,
}

/// The value of v:event.
pub(crate) fn facts(
    items: impl IntoIterator<Item = (&'static str, Value)>,
) -> (&'static str, Value) {
    ("event", dictionary(items))
}

impl Editor {
    /// An event about a file is on its way.
    pub(crate) fn tell(&mut self, event: &'static str, file: &[u8], number: usize) {
        if self.events.passing == Some(number) {
            return;
        }
        self.tell_of(Coming {
            event,
            file: file.to_vec(),
            number,
            ..Coming::default()
        });
    }
    /// The same for the file that is edited.
    pub fn tell_here(&mut self, event: &'static str) {
        if self.awaits(event) {
            let name = self.name.clone();
            self.tell(event, &name, self.number);
        }
    }
    pub(crate) fn tell_of(&mut self, coming: Coming) {
        if self.events.coming.len() < MOST && self.awaits(coming.event) {
            self.events.coming.push_back((self.events.level, coming));
        }
    }
    /// The option syntax has got a value.
    pub(crate) fn tell_syntax(&mut self) {
        self.tell_of(Coming {
            event: "Syntax",
            file: self.name.clone(),
            about: Some(self.value("syntax").to_vec()),
            number: self.number,
            values: Vec::new(),
        });
    }
    /// Run the commands for a name that nobody knows, of a command or a function, and tell
    /// whether there were some.
    pub(crate) fn ask_for(
        &mut self,
        event: &'static str,
        name: &[u8],
        out: &mut dyn Write,
    ) -> Result<bool> {
        if !self.awaits(event) {
            return Ok(false);
        }
        self.run_coming(out)?;
        self.events.told = Some((0, Some(name.to_vec())));
        let result = self.run_event(event, None, name, out);
        self.events.told = None;
        result
    }
    /// The values of an option before it is set: here, and those that new files get.
    pub(crate) fn before_option(&self, key: &str) -> Option<[Value; 2]> {
        if self.starting || self.opening || !self.awaits("OptionSet") {
            return None;
        }
        let value = |scope: &[u8]| self.option_in(scope, key.as_bytes());
        Some([value(b"l:")?, value(b"g:")?])
    }
    /// An option was set: OptionSet, with the values that it had.
    pub(crate) fn tell_option(&mut self, key: &'static str, scope: Scope, old: [Value; 2]) {
        let new = self.option_for(key.as_bytes()).unwrap_or(Number(0));
        let [local, global] = old;
        let nothing = || Text(Vec::new());
        let (kind, command) = match scope {
            Scope::Both => ("global", "set"),
            Scope::Local => ("local", "setlocal"),
            Scope::Global => ("global", "setglobal"),
        };
        // An option that has no value of its own here uses the one of all.
        let used = match &local {
            Number(-1) => &global,
            Text(text) if text.is_empty() => &global,
            _ => &local,
        };
        let text = |value: &Value| Text(value.text().unwrap_or_default());
        let values = vec![
            ("option_new", text(&new)),
            ("option_old", text(used)),
            (
                "option_oldlocal",
                match scope {
                    Scope::Global => nothing(),
                    _ => text(&local),
                },
            ),
            (
                "option_oldglobal",
                match scope {
                    Scope::Local => nothing(),
                    _ => text(&global),
                },
            ),
            ("option_command", Text(command.into())),
            ("option_type", Text(kind.into())),
        ];
        self.tell_of(Coming {
            event: "OptionSet",
            file: Vec::new(),
            about: Some(key.into()),
            number: 0,
            values,
        });
    }
    /// Whether commands wait for `run_coming`.
    pub fn has_coming(&self) -> bool {
        !self.events.is_off() && !self.events.coming.is_empty()
    }
    /// Run the commands of the events that came. The cursor stays where the command that led to
    /// them has put it, unless they move it.
    pub fn run_coming(&mut self, out: &mut dyn Write) -> Result<()> {
        let mut result = Ok(());
        // The commands of an event lead to no other, so what waits is for later.
        if !self.has_coming() {
            return result;
        }
        // Those can lead to others, which come after the ones that are here.
        let own = self.events.level;
        while let Some((level, coming)) = self.events.coming.pop_front() {
            self.events.level = own.max(level);
            result = result.and(self.with_place(|editor| editor.run_with(&coming, out)));
        }
        self.events.level = own;
        result
    }
    /// Run the commands of one event with what goes with it.
    pub(crate) fn run_with(&mut self, coming: &Coming, out: &mut dyn Write) -> Result<()> {
        if !self.awaits(coming.event) {
            return Ok(());
        }
        let give = |editor: &mut Self, (name, value): (&str, Option<Value>)| {
            let name = name.as_bytes().to_vec();
            match value {
                Some(value) => editor.own_variables.insert(name, value),
                None => editor.own_variables.remove(&name),
            }
        };
        let mut before = Vec::new();
        for (name, value) in &coming.values {
            before.push((*name, give(self, (name, Some(value.clone())))));
        }
        self.events.told = Some((coming.number, coming.about.clone()));
        let result = self.run_event(coming.event, None, &coming.file, out);
        self.events.told = None;
        for (name, value) in before {
            if name != "char" {
                give(self, (name, value));
            }
        }
        result.map(drop)
    }
    /// Run the commands for an event that has no file, but a word of its own.
    fn run_about(
        &mut self,
        event: &'static str,
        (file, about, number): (Vec<u8>, Vec<u8>, usize),
        values: Vec<(&'static str, Value)>,
        out: &mut dyn Write,
    ) -> Result<()> {
        if !self.awaits(event) {
            return Ok(());
        }
        self.run_coming(out)?;
        let coming = Coming {
            event,
            file,
            about: Some(about),
            number,
            values,
        };
        self.run_with(&coming, out)
    }
    /// Run the commands for an event of a file that is in another window.
    pub fn fire_of(
        &mut self,
        event: &'static str,
        file: &[u8],
        number: usize,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.run_coming(out)?;
        let coming = Coming {
            event,
            file: file.to_vec(),
            number,
            ..Coming::default()
        };
        self.run_with(&coming, out)
    }
    /// Something about the text that is edited, with a value of v:event.
    pub(crate) fn run_of_text(
        &mut self,
        event: &'static str,
        values: Vec<(&'static str, Value)>,
        out: &mut dyn Write,
    ) -> Result<()> {
        if !self.awaits(event) {
            return Ok(());
        }
        self.run_coming(out)?;
        let coming = Coming {
            event,
            file: self.name.clone(),
            about: None,
            number: self.number,
            values,
        };
        self.run_with(&coming, out)
    }
    /// The mode is another one: ModeChanged.
    pub fn run_mode(&mut self, old: &str, new: &str, out: &mut dyn Write) -> Result<()> {
        let what = facts([
            ("old_mode", Text(old.into())),
            ("new_mode", Text(new.into())),
        ]);
        let about = format!("{old}:{new}").into_bytes();
        self.run_about(
            "ModeChanged",
            (Vec::new(), about, self.number),
            vec![what],
            out,
        )
    }
    /// Something about a command line, whose kind is a character.
    pub fn run_prompt(&mut self, event: &'static str, kind: u8, out: &mut dyn Write) -> Result<()> {
        self.run_about(
            event,
            (vec![kind], vec![kind], self.number),
            Vec::new(),
            out,
        )
    }
    /// A window that is about to be made has nothing to tell yet, and a page that closes neither.
    pub fn run_blank(&mut self, event: &'static str, out: &mut dyn Write) -> Result<()> {
        self.run_about(event, Default::default(), Vec::new(), out)
    }
    /// Something about a window, whose number is its name, and the file that it has.
    pub fn run_window(
        &mut self,
        event: &'static str,
        (id, file): (usize, usize),
        out: &mut dyn Write,
    ) -> Result<()> {
        let name = id.to_string().into_bytes();
        self.run_about(event, (name.clone(), name, file), Vec::new(), out)
    }
    /// Windows show other parts of their texts, or have another size. Each has how much its
    /// width, its height, its first line, and its first columns changed.
    pub fn run_scrolls(
        &mut self,
        event: &'static str,
        changes: &[(usize, [i64; 5])],
        out: &mut dyn Write,
    ) -> Result<()> {
        let Some((first, _)) = changes.first() else {
            return Ok(());
        };
        let what = |sizes: [i64; 5]| {
            let [width, height, topline, leftcol, skipcol] = sizes.map(Number);
            dictionary([
                ("width", width),
                ("height", height),
                ("topline", topline),
                ("topfill", Number(0)),
                ("leftcol", leftcol),
                ("skipcol", skipcol),
            ])
        };
        let value = if event == "WinResized" {
            let ids: Vec<_> = changes.iter().map(|(id, _)| Number(*id as i64)).collect();
            dictionary([("windows", ids.into())])
        } else {
            let mut all = [0; 5];
            for (_, sizes) in changes {
                all.iter_mut()
                    .zip(sizes)
                    .for_each(|(sum, by)| *sum += by.abs());
            }
            let each = changes
                .iter()
                .map(|(id, sizes)| (id.to_string(), what(*sizes)));
            let each: Vec<_> = each.chain([("all".to_owned(), what(all))]).collect();
            dictionary(each.iter().map(|(name, value)| (&name[..], value.clone())))
        };
        let name = first.to_string().into_bytes();
        self.run_about(
            event,
            (name.clone(), name, self.number),
            vec![("event", value)],
            out,
        )
    }
    /// What the commands made of a character that is about to be typed: InsertCharPre.
    pub fn typed_as(&mut self, character: &[u8], out: &mut dyn Write) -> Result<Vec<u8>> {
        let (file, number) = (self.name.clone(), self.number);
        self.run_with(
            &Coming {
                event: "InsertCharPre",
                file,
                number,
                values: vec![("char", Text(character.to_vec()))],
                about: None,
            },
            out,
        )?;
        match self.own_variables.remove(&b"char"[..]) {
            Some(value) => value.text(),
            None => Ok(Vec::new()),
        }
    }
    /// Text was put in a register: TextYankPost.
    pub fn tell_yank(
        &mut self,
        operator: u8,
        register: Option<u8>,
        (text, shape): (&[Line], RegisterShape),
        (inclusive, visual): (bool, bool),
    ) {
        if !self.awaits("TextYankPost") || register == Some(b'_') {
            return;
        }
        let lines: Vec<Value> = text.iter().map(|line| Text(line.to_vec())).collect();
        let kind = match shape {
            RegisterShape::Chars => b"v".to_vec(),
            RegisterShape::Lines => b"V".to_vec(),
            RegisterShape::Block(width) => format!("\x16{width}").into_bytes(),
        };
        let register = register.filter(|name| *name != b'"');
        let what = facts([
            ("inclusive", Value::from_truth(inclusive)),
            ("operator", Text(vec![operator])),
            ("regcontents", lines.into()),
            ("regname", Text(register.into_iter().collect())),
            ("regtype", Text(kind)),
            ("visual", Value::from_truth(visual)),
        ]);
        self.tell_of(Coming {
            event: "TextYankPost",
            file: self.name.clone(),
            number: self.number,
            values: vec![what],
            about: None,
        });
    }
    /// The usual value of a variable of an event, while there is no event.
    pub(crate) fn no_event(name: &[u8]) -> Option<Value> {
        let text = GIVEN.iter().find(|own| own.0.as_bytes() == name)?.1;
        Some(match (name, text) {
            (b"event" | b"completed_item", _) => dictionary([]),
            (_, true) => Text(Vec::new()),
            (_, false) => Number(0),
        })
    }
}
