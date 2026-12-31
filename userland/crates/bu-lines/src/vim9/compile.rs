//! How the text of a function becomes something that runs: its variables, the functions in it,
//! and what these use of the ones around them.
use super::{
    classes::Class,
    code::{Code, Def, Expr, Place, State, Step, What},
    expressions::Typed,
    scopes::{Entry, Hold, Scope},
    text::{is_blank, is_word, word_length},
    types::{Signature, Type},
};
use crate::{functions::Lines, startup::Source, Editor, Result};
use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    io::Write,
    rc::Rc,
};

/// Where a variable of a function is.
#[derive(Clone, Copy, Debug)]
pub(super) enum Home {
    Slot(usize),
    /// One that functions in it use too.
    Cell(usize),
}
#[derive(Clone, Debug)]
pub(super) struct Local {
    pub name: Vec<u8>,
    pub kind: Type,
    pub home: Home,
    pub hold: Hold,
    pub place: Place,
    /// Whether a call gives it its value.
    pub argument: bool,
}
/// A function that is being made.
#[derive(Debug, Default)]
pub(super) struct Making {
    pub locals: Vec<Local>,
    pub slots: usize,
    /// The most slots that it had at once.
    pub most: usize,
    pub cells: usize,
    /// Where the function around it has the variables that this one uses of it, by the place
    /// of each in the text.
    pub outer: Vec<(Place, Expr)>,
    /// What it gives back: what its head says, and what its commands do.
    pub returns: Option<Type>,
    pub found: Type,
    pub loops: usize,
}
impl Making {
    pub fn slot(&mut self) -> usize {
        self.slots += 1;
        self.most = self.most.max(self.slots);
        self.slots - 1
    }
}

pub(super) enum Found {
    Variable(Expr, Type),
    Entry(Entry),
}

/// A parameter as the head of a function has it.
#[derive(Clone, Debug)]
pub(super) struct Taken {
    pub name: Vec<u8>,
    pub kind: Option<Type>,
    pub usual: Option<Place>,
    pub place: Place,
}

pub(crate) struct Compiler<'a> {
    pub editor: &'a mut Editor,
    pub out: &'a mut dyn Write,
    pub lines: Rc<Lines>,
    pub at: Place,
    /// The last line that belongs to it.
    pub last_row: usize,
    /// The number from which messages count lines.
    pub first_row: Option<usize>,
    pub scope: Rc<Scope>,
    pub class: Option<Rc<Class>>,
    pub makings: Vec<Making>,
    /// The variables that functions in the one around them use, by their places. These are only
    /// known at the end, and then all is made again.
    pub boxes: HashSet<Place>,
    pub again: bool,
    pub depth: usize,
    /// How many steps the code of the expression that was read last has in each other at most.
    pub tall: usize,
    /// Whether this only reads over the text, in a part that never runs.
    pub skips: bool,
    /// The row of the command that is read now.
    pub now: usize,
    /// The type of what the last item is one of, and the class of the last variable of an
    /// object or a class: who writes to it asks.
    pub holder_kind: Type,
    pub field_class: Option<Rc<Class>>,
    /// Where :redir keeps what is said, until its end, and whether what is there stays.
    pub redirects: Option<(super::code::Goal, bool)>,
    pub shared_class: Option<(Rc<Class>, Vec<u8>)>,
    /// A variable of another script that stays as it is, and its name.
    pub kept_there: Option<(super::code::Slot, Vec<u8>)>,
    /// Whether this is a method that makes an object.
    pub maker: bool,
    /// Whether :export is in front of a command.
    pub exports: bool,
    /// Whether the call that is read now is one of a script that nothing has run yet, so that
    /// a wrong argument fails only when it runs.
    pub late: bool,
    /// How many loops of a script are around the command.
    pub loops: usize,
    /// Whether this reads what :echo shows.
    pub saying: bool,
    /// Where a function without :enddef has the end of another kind of function.
    pub mismatch: Option<usize>,
    /// The variables that the class that is read now has for itself.
    pub own_names: Vec<Vec<u8>>,
    /// Whether the functions that are made here run in the sandbox. Those in another one have
    /// the mark of that, and not of who happens to call it first.
    pub boxed: bool,
}

impl<'a> Compiler<'a> {
    pub fn new(
        editor: &'a mut Editor,
        out: &'a mut dyn Write,
        lines: &Rc<Lines>,
        at: Place,
        scope: &Rc<Scope>,
    ) -> Self {
        Self {
            boxed: editor.is_boxed(),
            editor,
            out,
            lines: lines.clone(),
            at,
            last_row: lines.len().saturating_sub(1),
            first_row: None,
            scope: scope.clone(),
            class: None,
            makings: Vec::new(),
            boxes: HashSet::new(),
            again: false,
            depth: 0,
            tall: 0,
            skips: false,
            now: at.row,
            holder_kind: Type::Any,
            field_class: None,
            redirects: None,
            shared_class: None,
            kept_there: None,
            maker: false,
            loops: 0,
            saying: false,
            mismatch: None,
            own_names: Vec::new(),
            exports: false,
            late: false,
        }
    }

    /// What a name stands for: a variable of this function or of one around it, or something
    /// of the script.
    pub(super) fn found(&mut self, name: &[u8]) -> Result<Option<Found>> {
        for level in (0..self.makings.len()).rev() {
            let locals = &self.makings[level].locals;
            let Some(local) = locals.iter().rfind(|local| local.name == name).cloned() else {
                continue;
            };
            let code = self.use_of(level, &local);
            return Ok(Some(Found::Variable(code, local.kind)));
        }
        // What belongs to the class alone needs no name in front of it in there.
        if let Some(class) = self.class.clone().filter(|_| !self.makings.is_empty()) {
            if let Some(shared) = class.shared(name) {
                self.shared_class = Some((class, name.to_vec()));
                return Ok(Some(Found::Variable(
                    Expr::Shared(shared.slot),
                    shared.kind,
                )));
            }
            if let Some(method) = class.function(name) {
                return Ok(Some(Found::Entry(Entry::Function(method.def))));
            }
        }
        if let Some(entry) = self.scope.find(name) {
            return Ok(Some(Found::Entry(entry)));
        }
        if let Some(class) = self.class.clone() {
            // The class itself while its commands are read.
            if class.name == name {
                return Ok(Some(Found::Entry(Entry::Class(class, false))));
            }
        }
        if !self.scope.new {
            // A file of the older language has its variables without s: too.
            let own = name.strip_prefix(b"s:").unwrap_or(name);
            let whole = [b"s:", own].concat();
            if self.editor.has_variable(&whole) {
                return Ok(Some(Found::Variable(Expr::Named(whole), Type::Any)));
            }
            if name.starts_with(b"s:") {
                let called = self.editor.function_name(name);
                if self.editor.functions.contains_key(&called) {
                    return Ok(None);
                }
                return Ok(Some(Found::Variable(Expr::Named(whole), Type::Any)));
            }
        }
        Ok(None)
    }
    /// Whether a value is that of a variable whose items stay too: one of :const.
    pub(super) fn is_constant(&self, code: &Expr) -> bool {
        let locals = self.makings.last().map(|making| &making.locals);
        let is = |local: &Local| match (code, local.home) {
            (Expr::Local(at), Home::Slot(own)) | (Expr::Cell(at), Home::Cell(own)) => *at == own,
            _ => false,
        };
        match code {
            Expr::Shared(slot) => self.scope.keeps(slot),
            _ => locals
                .and_then(|locals| locals.iter().rfind(|local| is(local)))
                .is_some_and(|local| matches!(local.hold, Hold::Value)),
        }
    }
    /// Whether a value has a type that a script gave it: that of a variable, an item, or a
    /// function of the script.
    pub(super) fn is_declared(&self, code: &Expr) -> bool {
        match code {
            Expr::Local(_) | Expr::Cell(_) | Expr::Outer(_) | Expr::Shared(_) => true,
            Expr::Named(_) | Expr::Member(..) | Expr::Item(_) => true,
            Expr::Field(..) | Expr::NamedField(..) => true,
            Expr::Call(..) | Expr::CallNamed(..) | Expr::CallValue(..) => !self.loose(),
            Expr::Method(..) | Expr::NamedMethod(..) | Expr::Fixed(..) => !self.loose(),
            Expr::AnyMath(b'+', pair) => self.is_declared(&pair.0),
            Expr::Check(of, ..) | Expr::Marked(of, _) => self.is_declared(of),
            Expr::Builtin(name, _, given) => {
                let same = matches!(
                    *name,
                    "add" | "extend" | "filter" | "insert" | "reverse" | "sort" | "uniq"
                );
                same && given.first().is_some_and(|first| self.is_declared(first))
            }
            _ => false,
        }
    }
    /// How the innermost function gets at a variable of one of those that are being made.
    fn use_of(&mut self, level: usize, local: &Local) -> Expr {
        let last = self.makings.len() - 1;
        if level == last {
            return match local.home {
                Home::Slot(at) => Expr::Local(at),
                Home::Cell(at) => Expr::Cell(at),
            };
        }
        let mut code = match local.home {
            Home::Cell(at) => Expr::Cell(at),
            Home::Slot(at) => {
                self.boxes.insert(local.place);
                self.again = true;
                Expr::Local(at)
            }
        };
        for making in &mut self.makings[level + 1..] {
            let known = making
                .outer
                .iter()
                .position(|(place, _)| *place == local.place);
            let at = known.unwrap_or_else(|| {
                making.outer.push((local.place, code));
                making.outer.len() - 1
            });
            code = Expr::Outer(at);
        }
        code
    }
    /// A new variable of the innermost function.
    pub(super) fn declare(&mut self, name: &[u8], kind: Type, hold: Hold, place: Place) -> Home {
        let shared = self.boxes.contains(&place);
        let Some(making) = self.makings.last_mut() else {
            return Home::Slot(0);
        };
        let home = match shared {
            true => {
                making.cells += 1;
                Home::Cell(making.cells - 1)
            }
            false => Home::Slot(making.slot()),
        };
        making.locals.push(Local {
            name: name.to_vec(),
            kind,
            home,
            hold,
            place,
            argument: false,
        });
        home
    }
    /// Fail if a variable cannot have a name, because something else has it.
    pub(super) fn is_new(&mut self, name: &[u8]) -> Result<()> {
        let shown = String::from_utf8_lossy(name).into_owned();
        if let Some(making) = self.makings.last() {
            if let Some(local) = making.locals.iter().find(|local| local.name == name) {
                return self.fail(match local.argument {
                    true => format!("E1006: {shown} is used as an argument"),
                    false => format!("E1017: Variable already declared: {shown}"),
                });
            }
            let class = self.class.as_ref();
            if class.is_some_and(|class| class.shared(name).is_some()) {
                return self.fail(format!(
                    "E1341: Variable already declared in the class: {shown}"
                ));
            }
            if name == b"_" {
                return self.fail("E1181: Cannot use an underscore here");
            }
            let around = self
                .makings
                .iter()
                .any(|making| making.locals.iter().any(|local| local.name == name));
            if around {
                return self.fail(format!("E1006: {shown} is used as an argument"));
            }
            if self.scope.find(name).is_some() {
                return self.fail(format!(
                    "E1054: Variable already declared in the script: {shown}"
                ));
            }
        }
        Ok(())
    }
    /// Run something in a block of its own, whose variables nobody sees after it.
    pub(super) fn blocked<T>(&mut self, run: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let before = self
            .makings
            .last()
            .map(|making| (making.locals.len(), making.slots));
        let result = run(self);
        if let (Some(making), Some((locals, slots))) = (self.makings.last_mut(), before) {
            making.locals.truncate(locals);
            making.slots = slots;
        }
        result
    }

    /// The parameters of a function, from behind the parenthesis up to the one that closes
    /// them. `free` ones need no types.
    pub(super) fn parameters(&mut self, free: bool) -> Result<(Vec<Taken>, bool)> {
        let mut taken: Vec<Taken> = Vec::new();
        let mut rest = false;
        self.space();
        while !self.reads(b")") {
            if rest {
                return self.fail_here("E125: Illegal argument: ");
            }
            rest = self.reads(b"...");
            let place = self.at;
            let mut count = word_length(self.rest());
            if self.word() == b"this" && self.rest().get(4) == Some(&b'.') {
                // The variable of an object that new() sets.
                count = 5 + word_length(&self.rest()[5..]);
            }
            if count == 0 || self.rest()[0].is_ascii_digit() {
                if self.rest().is_empty() || rest && self.starts(b")") {
                    return self.fail(match rest {
                        true => "E1055: Missing name after ...",
                        false => "E110: Missing ')'",
                    });
                }
                return self.fail_here("E125: Illegal argument: ");
            }
            let name = self.rest()[..count].to_vec();
            if name == b"this" && !free {
                return self.fail("E1034: Cannot use reserved name this");
            }
            if !free && self.own_names.contains(&name) {
                let shown = String::from_utf8_lossy(&name).into_owned();
                return self.fail(format!(
                    "E1340: Argument already declared in the class: {shown}"
                ));
            }
            if name != b"_" && taken.iter().any(|other| other.name == name) {
                let shown = String::from_utf8_lossy(&name).into_owned();
                return self.fail(format!("E853: Duplicate argument name: {shown}"));
            }
            if name != b"_" && !name.contains(&b'.') {
                let used = |making: &Making| making.locals.iter().any(|local| local.name == name);
                let script = self.scope.find(&name);
                let shown = String::from_utf8_lossy(&name).into_owned();
                let other = matches!(script, Some(Entry::Function(_) | Entry::Import(_)));
                if script.is_some() && !other {
                    let shown = self.shown(self.at);
                    return self.fail(format!(
                        "E1168: Argument already declared in the script: {shown}"
                    ));
                }
                if other || self.makings.iter().any(used) {
                    return self.fail(format!(
                        "E1167: Argument name shadows existing variable: {shown}"
                    ));
                }
            }
            self.go(count);
            let mut kind = None;
            if self.rest().first().is_some_and(is_blank)
                && self.rest().trim_ascii_start().starts_with(b":")
            {
                self.blanks();
                return self.fail_here("E1059: No white space allowed before colon: ");
            }
            if name.contains(&b'.') && self.starts(b":") {
                return self.fail_here("E125: Illegal argument: ");
            }
            if self.reads(b":") {
                self.blank_after(":")?;
                self.blanks();
                kind = Some(self.kind()?);
            }
            let mut usual = None;
            let ahead = self.ahead();
            if rest && !free && self.text_at(ahead).starts_with(b"=") {
                return self.fail("E1160: Cannot use a default for variable arguments");
            }
            if !rest
                && self.text_at(ahead).starts_with(b"=")
                && !self.text_at(ahead).starts_with(b"=>")
            {
                // Measured: it needs no blanks around it.
                self.at = ahead;
                self.go(1);
                self.space();
                usual = Some(self.at);
                if name.starts_with(b"this.") && !self.starts(b"v:none") {
                    let shown = self.shown(ahead);
                    return self.fail(format!(
                        "E1328: Constructor default value must be v:none: {shown}"
                    ));
                }
                // Its names have to be there only when the function is made.
                let skips = std::mem::replace(&mut self.skips, true);
                let read = self.expression();
                self.skips = skips;
                read?;
                if kind.is_none() && !self.skips {
                    kind = self.kind_of_usual(usual);
                }
            } else if !rest && taken.iter().any(|other| other.usual.is_some()) {
                return self.fail("E989: Non-default argument follows default argument");
            }
            if kind.is_none() && usual.is_none() && !free && name != b"_" && !name.contains(&b'.') {
                let shown = String::from_utf8_lossy(&name).into_owned();
                return self.fail(format!("E1077: Missing argument type for {shown}"));
            }
            let function = matches!(kind, Some(Type::Function(_))) && !free;
            if function && name.first().is_some_and(u8::is_ascii_lowercase) && !name.contains(&b'.')
            {
                let shown = String::from_utf8_lossy(&name).into_owned();
                return self.fail(format!(
                    "E704: Funcref variable name must start with a capital: {shown}"
                ));
            }
            if rest {
                if kind
                    .as_ref()
                    .is_some_and(|kind| !matches!(kind, Type::List(_) | Type::Any))
                {
                    return self.fail("E1180: Variable arguments type must be a list: ...");
                }
            }
            taken.push(Taken {
                name,
                kind,
                usual,
                place,
            });
            if self.rest().first().is_some_and(is_blank)
                && self.rest().trim_ascii_start().starts_with(b",")
            {
                self.blanks();
                return self.fail_here("E1068: No white space allowed before ',': ");
            }
            self.space();
            if self.reads(b",") {
                self.blank_after(",")?;
                self.space();
            } else if !self.starts(b")") {
                if self.rest().is_empty() {
                    return self.fail("E110: Missing ')'");
                }
                return self.fail_here("E475: Invalid argument: ");
            }
        }
        Ok((taken, rest))
    }
    /// The type of the value that a parameter usually has, if that is known already.
    fn kind_of_usual(&mut self, place: Option<Place>) -> Option<Type> {
        let after = std::mem::replace(&mut self.at, place?);
        let (boxes, again) = (self.boxes.clone(), self.again);
        self.makings.push(Making::default());
        let made = self.expression();
        self.makings.pop();
        (self.boxes, self.again, self.at) = (boxes, again, after);
        let made = made.map_err(|_| self.editor.detail.clear()).ok()?;
        match made.kind {
            Type::Unknown | Type::Null | Type::Void => None,
            kind => Some(kind),
        }
    }
    /// The type that a function gives back, if its head says one.
    pub(super) fn returned(&mut self) -> Result<Option<Type>> {
        if self.rest().first().is_some_and(is_blank)
            && self.rest().trim_ascii_start().starts_with(b":")
        {
            self.blanks();
            return self.fail_here("E1059: No white space allowed before colon: ");
        }
        if !self.reads(b":") {
            return Ok(None);
        }
        self.blank_after(":")?;
        self.blanks();
        self.one_kind()?;
        Ok(Some(self.kind()?))
    }
    pub(super) fn signature_of(taken: &[Taken], rest: bool, returns: Type) -> Signature {
        let least = taken.iter().filter(|one| one.usual.is_none()).count();
        Signature {
            params: taken
                .iter()
                .enumerate()
                .map(|(at, one)| match &one.kind {
                    Some(kind) => kind.clone(),
                    None if rest && at + 1 == taken.len() => Type::list(Type::Any),
                    None => Type::Any,
                })
                .collect(),
            least: least - usize::from(rest),
            rest,
            known: true,
            returns,
        }
    }
    /// Give the function that is being made its parameters.
    pub(super) fn take(
        &mut self,
        taken: &[Taken],
        signature: &mut Signature,
        code: &mut Code,
    ) -> Result<()> {
        // They have the first places, whatever uses them.
        let mut slots = Vec::new();
        if let Some(making) = self.makings.last_mut() {
            for _ in taken {
                slots.push(making.slot());
            }
        }
        for (at, one) in taken.iter().enumerate() {
            let mut kind = signature.params[at].clone();
            let slot = slots[at];
            if let Some(place) = one.usual {
                // Measured: an error in it has no line of the function.
                self.now = self.now.saturating_sub(1);
                let back = std::mem::replace(&mut self.at, place);
                let value = self.expression()?;
                self.at = back;
                if one.kind.is_none() && !one.name.contains(&b'.') {
                    kind = match &value.kind {
                        Type::Null | Type::Unknown => Type::Any,
                        kind => kind.clone(),
                    };
                    signature.params[at] = kind.clone();
                }
                let value = self.wanted(value, &kind, u8::try_from(at + 1).unwrap_or(u8::MAX))?;
                self.now += 1;
                code.usual.push((slot, value));
            }
            if let Some(name) = one.name.strip_prefix(b"this.") {
                // new(this.x) sets that variable.
                self.sets_field(
                    name,
                    slot,
                    one.usual.is_some(),
                    &mut code.steps,
                    signature,
                    at,
                )?;
                continue;
            }
            if one.name == b"_" {
                continue;
            }
            let shared = self.boxes.contains(&one.place);
            let Some(making) = self.makings.last_mut() else {
                continue;
            };
            let home = match shared {
                true => {
                    making.cells += 1;
                    code.shared.push((slot, making.cells - 1));
                    Home::Cell(making.cells - 1)
                }
                false => Home::Slot(slot),
            };
            making.locals.push(Local {
                name: one.name.clone(),
                kind,
                home,
                hold: Hold::Name,
                place: one.place,
                argument: true,
            });
        }
        Ok(())
    }
    /// A function without a name, if one starts here: (argument) => expression.
    pub(super) fn lambda(&mut self) -> Result<Option<Typed>> {
        let start = self.at;
        if !self.is_lambda() {
            self.at = start;
            return Ok(None);
        }
        self.at = start;
        let name = self.editor.name_lambda();
        let outermost = self.makings.is_empty();
        loop {
            self.at = start;
            let made = self.lambda_made(&name, start);
            if outermost && std::mem::take(&mut self.again) && made.is_ok() {
                continue;
            }
            if outermost {
                self.boxes.clear();
            }
            return made.map(Some);
        }
    }
    /// Whether what is in the parentheses here are the parameters of a function.
    fn is_lambda(&mut self) -> bool {
        if !self.over_brackets() {
            return false;
        }
        if self.starts(b":") {
            self.go(1);
            self.blanks();
            let skips = std::mem::replace(&mut self.skips, true);
            let kind = self.kind();
            self.skips = skips;
            if kind.is_err() {
                return true;
            }
        }
        let ahead = self.ahead();
        self.text_at(ahead).starts_with(b"=>")
    }
    fn lambda_made(&mut self, name: &[u8], start: Place) -> Result<Typed> {
        self.go(1);
        let (taken, rest) = self.parameters(true)?;
        let usual = taken.iter().any(|one| one.usual.is_some());
        let returns = self.returned()?;
        let ahead = self.ahead();
        self.blanks_around(ahead, "=>")?;
        self.at = ahead;
        self.go(2);
        self.space();
        let body = self.at;
        let block = self.starts(b"{")
            && self.rest()[1..]
                .trim_ascii_start()
                .first()
                .is_none_or(|b| *b == b'#');
        if self.starts(b"{") && !block && !self.skips {
            let rest = String::from_utf8_lossy(self.rest()[1..].trim_ascii_start()).into_owned();
            return self.fail(format!("E488: Trailing characters: {rest}"));
        }
        if usual && !block {
            return self.fail("E1172: Cannot use default values in a lambda");
        }
        let signature = Self::signature_of(&taken, rest, returns.clone().unwrap_or_default());
        self.inner(
            name,
            start,
            (body, block),
            taken,
            signature,
            returns,
            |compiler, returns| {
                if block {
                    compiler.go(1);
                    let steps = compiler.commands(&["}"]).map_err(|error| {
                        if compiler.editor.detail == b"E1026: Missing }" {
                            compiler.editor.detail =
                                b"E1171: Missing } after inline function".to_vec();
                        }
                        error
                    })?;
                    compiler.go(1);
                    if returns
                        .as_ref()
                        .is_some_and(|kind| !matches!(kind, Type::Void))
                    {
                        compiler.always_returns(&steps)?;
                    }
                    return Ok(steps);
                }
                let row = compiler.row_of(compiler.at.row);
                let value = compiler.expression()?;
                let value = match &returns {
                    Some(want) if !matches!(want, Type::Void) => {
                        compiler.wanted(value, want, 0)?
                    }
                    _ => {
                        if let Some(making) = compiler.makings.last_mut() {
                            making.found = making.found.common(&value.whole());
                        }
                        value.code
                    }
                };
                Ok(vec![Step {
                    row,
                    what: What::Return(Some(value)),
                }])
            },
        )
    }
    /// A function in this one, whose commands `read` reads.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn inner(
        &mut self,
        name: &[u8],
        start: Place,
        (body, block): (Place, bool),
        taken: Vec<Taken>,
        mut signature: Signature,
        returns: Option<Type>,
        read: impl FnOnce(&mut Self, Option<Type>) -> Result<Vec<Step>>,
    ) -> Result<Typed> {
        if let (false, row, Some(source)) = (
            self.makings.is_empty(),
            self.row_of(self.now),
            self.editor.sources.last_mut(),
        ) {
            source.row = row as usize;
        }
        // The lines of one with commands are counted from the one after its bracket.
        let before = usize::from(!block);
        let first = self
            .first_row
            .replace(self.number_at(start.row).saturating_sub(before));
        let now = std::mem::replace(&mut self.now, body.row);
        self.makings.push(Making {
            returns: returns.clone(),
            ..Making::default()
        });
        self.editor.sources.push(Source {
            function: true,
            ..Source::other(name)
        });
        let mut code = Code::default();
        let made = self
            .take(&taken, &mut signature, &mut code)
            .and_then(|()| read(self, returns.clone()));
        let made = made.map_err(|error| self.failed(error));
        self.editor.sources.pop();
        (self.first_row, self.now) = (first, now);
        let making = self.makings.pop().unwrap_or_default();
        code.steps.extend(made?);
        (code.slots, code.cells) = (making.most, making.cells);
        if returns.is_none() {
            signature.returns = match making.found {
                Type::Unknown if signature.returns.is_open() => Type::Void,
                kind => kind,
            };
        }
        let signature = Rc::new(signature);
        let def = Rc::new(Def {
            name: name.into(),
            short: name.to_vec(),

            signature: RefCell::new(signature.clone()),
            lines: self.lines.clone(),
            head: start,
            body,
            last: body.row,
            scope: self.scope.clone(),
            class: self.class.clone(),
            fixed: true,
            boxed: self.boxed,
            state: RefCell::new(State::Made(Rc::new(code))),
            exported: Cell::new(false),
        });
        let outer = making.outer.into_iter().map(|(_, code)| code).collect();
        let kind = Type::Function(signature);
        Ok(Typed::new(Expr::Closure(def, outer), kind))
    }

    /// Say what is wrong with a function while it is made, unless commands try something. Who
    /// asked for it hears only that it failed.
    pub(super) fn failed(&mut self, error: &'static str) -> &'static str {
        let row = self.row_of(self.now) as usize;
        if let Some(source) = self.editor.sources.last_mut() {
            source.row = row.max(1);
        }
        self.editor.fail_def(error, b"", true, self.out)
    }
}

/// The length of a name with dots in it, such as that of an imported class.
pub(super) fn dotted(s: &[u8]) -> usize {
    let mut at = word_length(s);
    while s.get(at) == Some(&b'.') && s.get(at + 1).is_some_and(is_word) {
        at += 1 + word_length(&s[at + 1..]);
    }
    at
}

impl Editor {
    /// Make a function ready to run, if that was not done before.
    pub(crate) fn make_def(&mut self, def: &Rc<Def>, out: &mut dyn Write) -> Result<Rc<Code>> {
        match &*def.state.borrow() {
            State::Made(code) => return Ok(code.clone()),
            State::Wrong => {
                let name = String::from_utf8_lossy(&def.name).into_owned();
                self.detail = format!("E1091: Function is not compiled: {name}").into_bytes();
                return Err(crate::functions::WHOLE);
            }
            State::Gone => {
                self.detail = def.name.to_vec();
                return Err("E933: Function was deleted:");
            }
            State::Starts => {
                self.detail = b"E1271: Compiling closure without context: ".to_vec();
                return Err(crate::functions::WHOLE);
            }
            State::Waits => {}
        }
        def.state.replace(State::Starts);
        self.sources.push(Source {
            name: def.name.clone(),
            function: true,
            ..Source::default()
        });
        let script = std::mem::replace(&mut self.script, def.scope.script);
        let before = self.speak(Some(def.scope.clone()));
        // It can read files, which have to stay in the sandbox as the function does.
        self.sandboxes += usize::from(def.boxed);
        let refusals = self.nine.refusals;
        let made = self.code_of(def, out);
        self.sandboxes -= usize::from(def.boxed);
        self.speak(before);
        self.script = script;
        self.sources.pop();
        let made = made.map(Rc::new);
        def.state.replace(match &made {
            // A script that only the sandbox refused can be there the next time.
            _ if refusals != self.nine.refusals => State::Waits,
            Ok(code) => State::Made(code.clone()),
            Err(_) => State::Wrong,
        });
        made
    }
    fn code_of(&mut self, def: &Rc<Def>, out: &mut dyn Write) -> Result<Code> {
        let mut boxes = HashSet::new();
        loop {
            let mut compiler = Compiler::new(self, out, &def.lines, def.head, &def.scope);
            compiler.boxes = boxes;
            compiler.boxed = def.boxed;
            compiler.class.clone_from(&def.class);
            compiler.first_row = Some(compiler.number_at(def.head.row));
            compiler.now = def.head.row + 1;
            let made = compiler.whole_def(def);
            let made = made.map_err(|error| compiler.failed(error))?;
            if !compiler.again {
                return Ok(made);
            }
            boxes = std::mem::take(&mut compiler.boxes);
        }
    }
}
impl Compiler<'_> {
    fn whole_def(&mut self, def: &Rc<Def>) -> Result<Code> {
        let mut signature = (*def.signature()).clone();
        // The names of its parameters are not in use yet.
        let (taken, _) = self.head_again()?;
        let returns = signature.returns.clone();
        self.makings.push(Making {
            returns: Some(returns.clone()),
            ..Making::default()
        });
        let mut code = Code::default();
        if let Some(class) = def.class.clone().filter(|_| !def.fixed) {
            let making = &mut self.makings[0];
            let slot = making.slot();
            let place = Place {
                row: def.head.row,
                col: 0,
            };
            let shared = self.boxes.contains(&place);
            let home = match shared {
                true => {
                    making.cells += 1;
                    code.shared.push((slot, making.cells - 1));
                    Home::Cell(making.cells - 1)
                }
                false => Home::Slot(slot),
            };
            making.locals.push(Local {
                name: b"this".to_vec(),
                kind: Type::Object(Some(class)),
                home,
                hold: Hold::Name,
                place,
                argument: false,
            });
        }
        self.maker = def.class.is_some() && !def.fixed && def.short.starts_with(b"new");
        // A variable of the script can be newer than the function.
        for one in &taken {
            let name = || String::from_utf8_lossy(&one.name).into_owned();
            let error = match self.scope.find(&one.name) {
                Some(Entry::Var(_)) => "E1168: Argument already declared in the script",
                Some(Entry::Function(_)) => "E1167: Argument name shadows existing variable",
                _ => continue,
            };
            let name = name();
            return self.fail(format!("{error}: {name}"));
        }
        self.take(&taken, &mut signature, &mut code)?;
        def.signature.replace(Rc::new(signature));
        self.at = def.body;
        let makes = self.maker;
        let steps = self.commands(&["enddef"])?;
        if !matches!(returns, Type::Void | Type::Unknown) && !makes {
            self.now = self.at.row;
            self.always_returns(&steps)?;
        }
        let making = self.makings.pop().unwrap_or_default();
        code.steps.extend(steps);
        (code.slots, code.cells) = (making.most, making.cells);
        Ok(code)
    }
    /// The parameters of the function whose parenthesis is here.
    pub(super) fn head_again(&mut self) -> Result<(Vec<Taken>, bool)> {
        self.go(1);
        // What is wrong with them was said when the function came.
        let scope = std::mem::take(&mut self.scope);
        let (names, back) = (scope.clone(), self.skips);
        self.scope = Rc::new(Scope {
            script: names.script,
            new: names.new,
            ..Scope::default()
        });
        self.skips = true;
        let taken = self.parameters(true);
        self.skips = back;
        self.scope = scope;
        taken
    }
    /// Fail unless commands end with a value, whatever way they go.
    pub(super) fn always_returns(&mut self, steps: &[Step]) -> Result<()> {
        match returns(steps) {
            true => Ok(()),
            false => {
                // It is one of the last line before the end.
                self.now = self.now.max(self.at.row).saturating_sub(1);
                self.fail("E1027: Missing return statement")
            }
        }
    }
}
/// Whether nothing comes after commands, because all their ways end with :return or :throw.
pub(super) fn returns(steps: &[Step]) -> bool {
    steps.iter().any(|step| match &step.what {
        What::Return(_) | What::Throw(_) => true,
        What::Block(steps) => returns(steps),
        What::Under(_, steps) => returns(steps),
        What::If(parts) => {
            // What never runs, because a condition is known, needs no value.
            let known = |condition: &Option<Expr>| match condition {
                Some(Expr::Value(value)) => value.truth().ok(),
                _ => None,
            };
            let last = parts.iter().position(|(one, _)| known(one) == Some(true));
            parts.last().is_some_and(|(one, _)| one.is_none())
                && parts[..last.map_or(parts.len(), |at| at + 1)]
                    .iter()
                    .filter(|(one, _)| known(one) != Some(false))
                    .all(|(_, steps)| returns(steps))
        }
        What::Try(parts) => match &parts.last {
            Some(last) => returns(last),
            None => returns(&parts.body) && parts.catches.iter().all(|(.., steps)| returns(steps)),
        },
        _ => false,
    })
}
