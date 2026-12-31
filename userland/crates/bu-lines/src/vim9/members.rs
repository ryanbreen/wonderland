//! What comes after a value in Vim9 script: items, members, calls, and methods. And the types
//! that a script names: Vim's reference manual, vim9.txt, vim9-types.
use super::{
    classes::{Access, Class},
    code::{Def, Expr, Goal, Step, Target, What},
    compile::{Compiler, Found},
    expressions::Typed,
    scopes::{Entry, Import},
    text::{blanks, is_blank, is_word, word_length},
    types::{Signature, Type},
};
use crate::{
    value::{Special, Value},
    Result,
};
use std::rc::Rc;

fn shown(name: &[u8]) -> String {
    String::from_utf8_lossy(name).into_owned()
}

impl Compiler<'_> {
    /// The items, the members, and the calls after a value.
    pub(super) fn parts(&mut self, mut value: Typed) -> Result<Typed> {
        let mut first = true;
        loop {
            if !std::mem::take(&mut first) {
                self.grow()?;
            }
            let ahead = self.ahead();
            let text = self.text_at(ahead);
            if text.starts_with(b"->") {
                self.at = ahead;
                self.go(2);
                self.blanks();
                value = self.method(value)?;
                continue;
            }
            let member = matches!(text, [b'.', b, ..] if is_word(b));
            if member && (ahead == self.at || ahead.row != self.at.row) {
                self.at = ahead;
                self.go(1);
                let count = word_length(self.rest());
                let name = self.rest()[..count].to_vec();
                self.go(count);
                value = self.member(value, &name)?;
                continue;
            }
            match self.rest() {
                [b'[', ..] => {
                    if !self.skips {
                        self.no_alias(&value.kind)?;
                    }
                    value = self.item(value)?;
                }
                [b'(', ..]
                    if !matches!(value.code, Expr::Value(Value::Number(_) | Value::Text(_))) =>
                {
                    let given = self.arguments(b"[expression]")?;
                    value = self.call_value(value, given, b"[expression]")?;
                }
                _ => return Ok(value),
            }
        }
    }
    /// What an expression gives with -> and a function behind it.
    fn method(&mut self, value: Typed) -> Result<Typed> {
        if let [b'(', ..] = self.rest() {
            let callee = match self.lambda()? {
                Some(lambda) => lambda,
                None => {
                    self.go(1);
                    self.space();
                    let callee = self.expression()?;
                    self.space();
                    if !self.reads(b")") {
                        return self.fail("E110: Missing ')'");
                    }
                    callee
                }
            };
            if !self.starts(b"(") {
                return self.fail_here("E107: Missing parentheses: ");
            }
            let mut given = self.arguments(b"lambda")?;
            given.insert(0, value);
            return self.call_value(callee, given, b"lambda");
        }
        let count = self.name_length();
        if count == 0 {
            return self.no_expression();
        }
        let name = self.rest()[..count].to_vec();
        self.go(count);
        if self.starts(b".") && !self.skips {
            // A function of another script, or an item of a dictionary.
            let Some(found) = self.found(&name)? else {
                return self.fail(format!("E1001: Variable not found: {}", shown(&name)));
            };
            let mut callee = match found {
                Found::Variable(code, kind) => Typed::new(code, self.seen(kind)),
                Found::Entry(Entry::Import(import)) => self.exported(&import, &name)?,
                Found::Entry(_) => return self.no_expression(),
            };
            while self.reads(b".") {
                let count = word_length(self.rest());
                let part = self.rest()[..count].to_vec();
                self.go(count);
                callee = self.member_value(callee, &part)?;
            }
            let mut given = self.call_arguments(&name)?;
            given.insert(0, value);
            if let Expr::Function(def) = callee.code {
                return self.call_def(&def, given);
            }
            return self.call_value(callee, given, &name);
        }
        let mut given = self.call_arguments(&name)?;
        given.insert(0, value);
        if self.skips {
            return Ok(Typed::new(Expr::Value(Value::Number(0)), Type::Any));
        }
        match self.found(&name)? {
            Some(Found::Entry(Entry::Function(def))) => self.call_def(&def, given),
            Some(Found::Entry(Entry::Var(var))) => {
                let kind = self.seen(var.kind.borrow().clone());
                let callee = Typed::new(Expr::Shared(var.slot.clone()), kind);
                self.call_value(callee, given, &name)
            }
            Some(Found::Variable(code, kind)) if !crate::known::is_known(&name) => {
                let callee = Typed::new(code, self.seen(kind));
                self.call_value(callee, given, &name)
            }
            _ => {
                let place = crate::known::place_of_base(&name).min(given.len() - 1);
                given[..=place].rotate_left(1);
                self.call_with(&name, given)
            }
        }
    }
    fn call_arguments(&mut self, name: &[u8]) -> Result<Vec<Typed>> {
        if self.rest().first().is_some_and(is_blank)
            && self.rest().trim_ascii_start().starts_with(b"(")
        {
            return self.fail_here("E1068: No white space allowed before '(': ");
        }
        if !self.starts(b"(") {
            return self.fail(format!("E107: Missing parentheses: {}", shown(name)));
        }
        self.arguments(name)
    }
    /// An item in brackets, or some of them.
    fn item(&mut self, value: Typed) -> Result<Typed> {
        self.go(1);
        self.space();
        let nothing = || Expr::Value(Value::Number(0));
        let first = match self.starts(b":") {
            true => None,
            false => Some(self.expression()?),
        };
        self.space();
        if self.starts(b":") {
            let line = self.line();
            let before = first.is_none() || self.at.col == 0 || is_blank(&line[self.at.col - 1]);
            let after = matches!(self.rest(), [_] | [_, b' ' | b'\t' | b']', ..]);
            if !before || !after {
                let rest = shown(self.rest());
                return self.fail(format!(
                    "E1004: White space required before and after ':' at \"{rest}\""
                ));
            }
            self.go(1);
            self.space();
            let last = match self.starts(b"]") {
                true => None,
                false => Some(self.expression()?),
            };
            self.space();
            if !self.reads(b"]") {
                return self.fail("E111: Missing ']'");
            }
            if self.skips {
                return Ok(Typed::new(nothing(), Type::Any));
            }
            let kind = match &value.kind {
                Type::Number | Type::Float => Type::Text,
                kind => kind.clone(),
            };
            self.has_items(&value.kind, true)?;
            let mut places = [first, last].map(|one| one);
            for place in places.iter_mut().flatten() {
                let one = std::mem::replace(place, Typed::new(nothing(), Type::Number));
                place.code = self.wanted(one, &Type::Number, 0)?;
            }
            let [first, last] = places.map(|one| one.map(|one| one.code));
            return Ok(Typed::new(
                Expr::Items(Box::new((value.code, first, last))),
                kind,
            ));
        }
        if !self.reads(b"]") {
            return self.fail("E111: Missing ']'");
        }
        let Some(first) = first.filter(|_| !self.skips) else {
            return Ok(Typed::new(nothing(), Type::Any));
        };
        self.has_items(&value.kind, false)?;
        let kind = match &value.kind {
            Type::List(item) | Type::Dict(item) => match &**item {
                Type::Unknown => Type::Any,
                item => item.clone(),
            },
            Type::Text | Type::Number | Type::Float => Type::Text,
            Type::Blob => Type::Number,
            _ => Type::Any,
        };
        let place = match &value.kind {
            _ if self.loose() => first.code,
            Type::Dict(_) => {
                self.can_be_text(&first)?;
                first.code
            }
            Type::List(_) | Type::Text | Type::Blob => self.wanted(first, &Type::Number, 0)?,
            _ => first.code,
        };
        Ok(Typed::new(Expr::Item(Box::new((value.code, place))), kind))
    }
    /// Fail if values of a type have no items.
    fn has_items(&mut self, kind: &Type, many: bool) -> Result<()> {
        if self.loose() {
            return Ok(());
        }
        match kind {
            Type::Dict(_) if many => self.fail("E719: Cannot slice a Dictionary"),
            Type::Bool | Type::Null | Type::Void => {
                self.fail("E909: Cannot index a special variable")
            }
            Type::Number | Type::Float => self.fail("E1107: String, List, Dict or Blob required"),
            Type::Function(_) => self.fail("E695: Cannot index a Funcref"),
            Type::Object(_) => self.fail("E909: Cannot index a special variable"),
            _ => Ok(()),
        }
    }
    /// A member with a dot in front of it, which can be a call.
    fn member(&mut self, value: Typed, name: &[u8]) -> Result<Typed> {
        let called = self.starts(b"(");
        if self.skips {
            if called {
                self.arguments(name)?;
            }
            return Ok(Typed::new(Expr::Value(Value::Number(0)), Type::Any));
        }
        let class = match &value.kind {
            Type::Object(Some(class)) => Some(class.clone()),
            _ => None,
        };
        if let Some(class) = class {
            return self.of_known(value, &class, name, called);
        }
        if called && !matches!(value.kind, Type::Dict(_)) {
            let given = self.arguments(name)?;
            let given = given.into_iter().map(|one| one.code).collect();
            let code = Expr::NamedMethod(value.boxed(), name.to_vec(), given);
            return Ok(Typed::new(code, Type::Any));
        }
        let member = self.member_value(value, name)?;
        if !called {
            return Ok(member);
        }
        let given = self.arguments(name)?;
        self.call_value(member, given, name)
    }
    fn member_value(&mut self, value: Typed, name: &[u8]) -> Result<Typed> {
        let kind = match &value.kind {
            Type::Dict(item) => match &**item {
                Type::Unknown => Type::Any,
                item => item.clone(),
            },
            kind if matches!(kind, Type::Any | Type::Unknown | Type::Object(_)) || self.loose() => {
                let code = Expr::NamedField(value.boxed(), name.to_vec());
                return Ok(Typed::new(code, Type::Any));
            }
            kind => {
                let kind = kind.name();
                let name = shown(name);
                return self.fail(format!(
                    "E1229: Expected dictionary for using key \"{name}\", but got {kind}"
                ));
            }
        };
        Ok(Typed::new(Expr::Member(value.boxed(), name.to_vec()), kind))
    }
    /// Whether the commands that are read now belong to a class, so that they see what is its
    /// own.
    pub(super) fn inside(&self, class: &Rc<Class>) -> bool {
        self.class
            .as_ref()
            .is_some_and(|own| own.is_a(class) || class.is_a(own))
    }
    /// A variable or a method of an object whose class is known.
    fn of_known(
        &mut self,
        value: Typed,
        class: &Rc<Class>,
        name: &[u8],
        called: bool,
    ) -> Result<Typed> {
        let whose = shown(&class.name);
        if called {
            if let Some((at, method)) = class.method(name) {
                if name.starts_with(b"_") && !self.inside(class) {
                    let name = shown(name);
                    let end = if self.loose() { "" } else { "()" };
                    return self.fail(format!(
                        "E1366: Cannot access protected method: {name}{end}"
                    ));
                }
                let given = self.arguments(name)?;
                let signature = method.def.signature();
                let given = self.checked(&signature, given, name, 0)?;
                let kind = self.seen(signature.returns.clone());
                let code = match class.shape.get() {
                    super::classes::Shape::Interface => {
                        Expr::NamedMethod(value.boxed(), name.to_vec(), given)
                    }
                    _ => Expr::Method(value.boxed(), at, given),
                };
                return Ok(Typed::new(code, kind));
            }
        }
        if let Some((at, field)) = class.field(name) {
            if field.access == Access::Own && !self.inside(class) {
                let name = shown(name);
                return self.fail(format!(
                    "E1333: Cannot access protected variable \"{name}\" in class \"{whose}\""
                ));
            }
            let kind = self.seen(field.kind.clone());
            self.field_class = Some(class.clone());
            let code = match class.shape.get() {
                super::classes::Shape::Interface => Expr::NamedField(value.boxed(), name.to_vec()),
                _ => Expr::Field(value.boxed(), at, name.to_vec()),
            };
            let member = Typed::new(code, kind);
            if called {
                let given = self.arguments(name)?;
                return self.call_value(member, given, name);
            }
            return Ok(member);
        }
        if let Some((at, method)) = class.method(name) {
            let kind = self.seen(method.def.kind());
            return Ok(Typed::new(Expr::Bound(value.boxed(), at), kind));
        }
        let name_shown = shown(name);
        if class.shared(name).is_some() {
            return self.fail(format!(
                "E1375: Class variable \"{name_shown}\" accessible only using class \"{whose}\""
            ));
        }
        if class.function(name).is_some() {
            return self.fail(format!(
                "E1385: Class method \"{name_shown}\" accessible only using class \"{whose}\""
            ));
        }
        match called {
            true => self.fail(format!(
                "E1325: Method \"{name_shown}\" not found in class \"{whose}\""
            )),
            false => self.fail(format!(
                "E1326: Variable \"{name_shown}\" not found in object \"{whose}\""
            )),
        }
    }
    /// this and super.
    pub(super) fn of_object(&mut self, name: &[u8]) -> Result<Typed> {
        self.go(name.len());
        if self.skips {
            return Ok(Typed::new(Expr::Value(Value::Number(0)), Type::Any));
        }
        let Some(Found::Variable(code, kind)) = self.found(b"this")? else {
            return self.fail(format!("E1001: Variable not found: {}", shown(name)));
        };
        if name == b"this" {
            return Ok(Typed::new(code, kind));
        }
        let parent = self
            .class
            .as_ref()
            .and_then(|class| class.parent.get().cloned());
        let Some(parent) = parent else {
            return self.fail("E1358: Using \"super\" not in a child class");
        };
        if !self.reads(b".") {
            return self.fail_here("E1356: \"super\" must be followed by a dot");
        }
        let count = word_length(self.rest());
        let member = self.rest()[..count].to_vec();
        self.go(count);
        let object = Typed::new(code, Type::Object(Some(parent.clone())));
        if let Some((_, method)) = parent.method(&member).filter(|_| self.starts(b"(")) {
            let given = self.arguments(&member)?;
            let signature = method.def.signature();
            let given = self.checked(&signature, given, &member, 0)?;
            let kind = self.seen(signature.returns.clone());
            return Ok(Typed::new(
                Expr::Fixed(method.def, object.boxed(), given),
                kind,
            ));
        }
        let called = self.starts(b"(");
        self.of_known(object, &parent, &member, called)
    }
    /// What follows the name of a class: a variable or a method of it, or one that makes an
    /// object.
    pub(super) fn of_class(&mut self, class: &Rc<Class>, _: &[u8]) -> Result<Typed> {
        let whose = shown(&class.name);
        if !matches!(self.rest(), [b'.', b, ..] if is_word(b)) {
            return Ok(Typed::new(
                Expr::Value(Value::Class(Some(class.clone()))),
                Type::Class(Some(class.clone())),
            ));
        }
        self.go(1);
        let count = word_length(self.rest());
        let name = self.rest()[..count].to_vec();
        let member = shown(&name);
        self.go(count);
        let called = self.starts(b"(");
        let own = self
            .class
            .as_ref()
            .is_some_and(|own| Rc::ptr_eq(own, class));
        let sees = self.inside(class);
        if name == b"values" && class.is_enum() {
            let values = class.values.borrow();
            let values = values
                .iter()
                .map(|(_, slot)| Expr::Shared(slot.clone()))
                .collect();
            let kind = Type::Object(Some(class.clone()));
            return Ok(Typed::new(
                Expr::List(values, Some(Rc::new(kind.clone()))),
                Type::list(kind),
            ));
        }
        let value = class
            .values
            .borrow()
            .iter()
            .find(|(own, _)| *own == name)
            .cloned();
        if let Some((_, slot)) = value {
            self.shared_class = Some((class.clone(), name.clone()));
            let kind = Type::Object(Some(class.clone()));
            return Ok(Typed::new(Expr::Shared(slot), self.seen(kind)));
        }
        if let Some(maker) = class.maker(&name).filter(|_| called) {
            if class.is_enum() {
                return self.fail(format!(
                    "E1325: Method \"new\" not found in class \"{whose}\""
                ));
            }
            if name.starts_with(b"_") && !own {
                return self.fail(format!("E1366: Cannot access protected method: {member}"));
            }
            let given = self.arguments(&name)?;
            let signature = maker.def.signature();
            let given = self.checked(&signature, given, &name, 0)?;
            let kind = self.seen(Type::Object(Some(class.clone())));
            return Ok(Typed::new(
                Expr::New(class.clone(), Some(maker.def), given),
                kind,
            ));
        }
        if name == b"new" && called && !class.is_enum() {
            use super::classes::Shape;
            match class.shape.get() {
                Shape::Abstract | Shape::Interface => {
                    return self.fail(format!(
                        "E1325: Method \"new\" not found in class \"{whose}\""
                    ));
                }
                _ => {}
            }
            let given = self.arguments(&name)?;
            let signature = self.usual_maker(class);
            let given = self.checked(&signature, given, &name, 0)?;
            let kind = self.seen(Type::Object(Some(class.clone())));
            return Ok(Typed::new(Expr::New(class.clone(), None, given), kind));
        }
        if let Some(shared) = class.shared(&name) {
            if shared.access == Access::Own && !sees {
                return self.fail(format!(
                    "E1333: Cannot access protected variable \"{member}\" in class \"{whose}\""
                ));
            }
            let kind = self.seen(shared.kind);
            self.shared_class = Some((class.clone(), name.clone()));
            return Ok(Typed::new(Expr::Shared(shared.slot), kind));
        }
        if let Some(method) = class.function(&name) {
            if name.starts_with(b"_") && !sees {
                return self.fail(format!("E1366: Cannot access protected method: {member}"));
            }
            if called {
                let given = self.arguments(&name)?;
                return self.call_def(&method.def, given);
            }
            let kind = self.seen(method.def.kind());
            return Ok(Typed::new(Expr::Function(method.def), kind));
        }
        if class.field(&name).is_some() {
            return self.fail(format!(
                "E1376: Object variable \"{member}\" accessible only using class \"{whose}\" object"
            ));
        }
        if class.method(&name).is_some() {
            return self.fail(format!(
                "E1386: Object method \"{member}\" accessible only using class \"{whose}\" object"
            ));
        }
        match (called, class.is_enum()) {
            (true, _) => self.fail(format!(
                "E1325: Method \"{member}\" not found in class \"{whose}\""
            )),
            (_, true) => self.fail(format!(
                "E1422: Enum value \"{member}\" not found in enum \"{whose}\""
            )),
            _ => self.fail(format!(
                "E1337: Class variable \"{member}\" not found in class \"{whose}\""
            )),
        }
    }
    /// What new() takes where a class does not say it: its variables, each of which can stay
    /// as it is.
    fn usual_maker(&self, class: &Rc<Class>) -> Signature {
        let fields = class.fields.borrow();
        Signature {
            params: fields.iter().map(|field| field.kind.clone()).collect(),
            least: 0,
            rest: false,
            known: true,
            returns: Type::Object(Some(class.clone())),
        }
    }
    /// A name of another script, after the name of the import.
    pub(super) fn of_import(
        &mut self,
        import: &Rc<Import>,
        name: &[u8],
        _: super::code::Place,
    ) -> Result<Typed> {
        if import.script.get() == 0 || self.loose() {
            import.early.set(!self.loose());
        }
        self.late = import.early.get();
        let value = self.of_import_here(import, name);
        let late = std::mem::replace(&mut self.late, false);
        let mut value = value?;
        if late && !matches!(value.code, Expr::Shared(_) | Expr::Function(_)) {
            // What the script says of it is known when it runs.
            (value.kind, value.truth) = (Type::Any, false);
        }
        Ok(value)
    }
    fn of_import_here(&mut self, import: &Rc<Import>, name: &[u8]) -> Result<Typed> {
        let mut value = self.exported(import, name)?;
        if let (Expr::Function(_), false) = (&value.code, self.loose()) {
            // Measured: what a function of another script takes and gives is known when it runs.
            self.late = true;
            value.kind = Type::function();
        }
        if self.starts(b"(") {
            let given = self.arguments(name)?;
            return match value.code {
                Expr::Function(def) => {
                    let signature = def.signature();
                    let fits = given.len() >= signature.least
                        && (signature.rest || given.len() <= signature.params.len());
                    if self.late && !fits {
                        let code = Box::new(Expr::Function(def));
                        let given = given.into_iter().map(|one| one.code).collect();
                        return Ok(Typed::new(Expr::CallValue(code, given), Type::Any));
                    }
                    self.call_def(&def, given)
                }
                Expr::Named(name) => {
                    let given = given.into_iter().map(|one| one.code).collect();
                    Ok(Typed::new(Expr::CallNamed(name, given), Type::Any))
                }
                _ => self.call_value(value, given, name),
            };
        }
        Ok(value)
    }
    /// What is only an error when it runs.
    fn fails_there(&mut self, error: String) -> Typed {
        self.editor.detail.clear();
        let code = Expr::Fail(crate::functions::WHOLE, error.into_bytes());
        Typed::new(code, Type::Any)
    }
    /// The value of the name after the one of an import.
    fn exported(&mut self, import: &Rc<Import>, name: &[u8]) -> Result<Typed> {
        if !matches!(self.rest(), [b'.', b, ..] if is_word(b)) {
            if self.rest().first().is_some_and(is_blank)
                && self.rest().trim_ascii_start().starts_with(b".")
            {
                self.blanks();
                return self.fail_here("E1074: No white space allowed after dot: ");
            }
            return self.fail(format!(
                "E1060: Expected dot after name: {}{}",
                shown(name),
                self.shown(self.at)
            ));
        }
        self.go(1);
        let count = word_length(self.rest());
        let member = self.rest()[..count].to_vec();
        self.go(count);
        if let (0, Some(prefix), true) = (import.script.get(), &import.prefix, self.starts(b"(")) {
            // The file is read when the function is called.
            let whole = [&prefix[..], &member].concat();
            return Ok(Typed::new(Expr::Named(whole), Type::Any));
        }
        if import.script.get() == 0 && !self.loose() && self.starts(b"(") {
            return Ok(Typed::new(Expr::There(import.clone(), member), Type::Any));
        }
        let entry = self.editor.exported_by(import, &member, self.out);
        let missing = entry.is_err() && self.editor.detail.starts_with(b"E1048:");
        let hidden = entry.is_err() && self.editor.detail.starts_with(b"E1049:");
        let called = self.starts(b"(");
        let entry = match &import.prefix {
            _ if !import.early.get() => entry?,
            Some(prefix) if missing => {
                // It may be there when this runs.
                let whole = [&prefix[..], &member].concat();
                if called {
                    return Ok(Typed::new(Expr::Named(whole), Type::Any));
                }
                let error = format!("E1048: Item not found in script: {}", shown(&whole));
                return Ok(self.fails_there(error));
            }
            None if missing => {
                return Ok(self.fails_there(match called {
                    true => format!("E117: Unknown function: <SNR>_{}", shown(&member)),
                    false => format!("E121: Undefined variable: {}", shown(&member)),
                }));
            }
            // Measured: whether the script exports a function is not asked then.
            None if hidden && called => {
                let script = self.editor.nine.scripts.get(&import.script.get());
                let entry = script.and_then(|scope| scope.names.borrow().get(&member).cloned());
                entry.ok_or(crate::functions::WHOLE)?
            }
            _ => entry?,
        };
        Ok(match entry {
            Entry::Var(var) => {
                let kind = self.seen(var.kind.borrow().clone());
                if var.hold.get() != super::scopes::Hold::Free {
                    self.kept_there = Some((var.slot.clone(), member));
                }
                Typed::new(Expr::Shared(var.slot.clone()), kind)
            }
            Entry::Function(def) => {
                let kind = self.seen(def.kind());
                Typed::new(Expr::Function(def), kind)
            }
            Entry::Class(class, _) => return self.of_class(&class, &member),
            Entry::Alias(alias, _) => match &alias.kind {
                Type::Object(Some(class)) => return self.of_class(&class.clone(), &member),
                _ => Typed::new(Expr::Value(Value::Alias(alias.clone())), Type::Alias(alias)),
            },
            Entry::Import(_) => return self.no_expression(),
        })
    }
    /// A parameter this.name of new(), which sets that variable.
    pub(super) fn sets_field(
        &mut self,
        name: &[u8],
        slot: usize,
        usual: bool,
        steps: &mut Vec<Step>,
        signature: &mut Signature,
        at: usize,
    ) -> Result<()> {
        let class = self.class.clone();
        let field = class.as_ref().and_then(|class| class.field(name));
        let (Some(class), Some((place, field))) = (class, field) else {
            let name = shown(name);
            return self.fail(match &self.class {
                Some(class) if self.maker => format!(
                    "E1326: Variable \"{name}\" not found in object \"{}\"",
                    shown(&class.name)
                ),
                _ => format!(
                    "E1390: Cannot use an object variable \"this.{name}\" except with the \"new\" method"
                ),
            });
        };
        let _ = class;
        signature.params[at] = field.kind.clone();
        let Some(super::compile::Found::Variable(this, _)) = self.found(b"this")? else {
            return Ok(());
        };
        let set = What::Set(
            Goal {
                target: Target::Field(Box::new(this), place),
                check: None,
            },
            Expr::Local(slot),
        );
        let row = self.row_of(self.now);
        let set = Step { row, what: set };
        steps.push(match usual {
            // A call that gives nothing for it leaves it as it is.
            true => Step {
                row,
                what: What::If(vec![(
                    Some(Expr::Not(Box::new(Expr::AnyCompare(
                        super::code::Order::Is,
                        false,
                        Box::new((
                            Expr::Local(slot),
                            Expr::Value(Value::Special(Special::None)),
                        )),
                    )))),
                    vec![set],
                )]),
            },
            false => set,
        });
        Ok(())
    }

    /// A type: Vim's reference manual, vim9.txt, vim9-types.
    pub(super) fn kind(&mut self) -> Result<Type> {
        self.depth += 1;
        if self.depth > 100 {
            self.depth -= 1;
            return self.fail_here("E1010: Type not recognized: ");
        }
        let kind = self.kind_here();
        self.depth -= 1;
        kind
    }
    fn kind_here(&mut self) -> Result<Type> {
        let start = self.at;
        let name = self.word().to_vec();
        self.go(name.len());
        Ok(match &name[..] {
            b"any" => Type::Any,
            b"bool" => Type::Bool,
            b"number" => Type::Number,
            b"float" => Type::Float,
            b"string" => Type::Text,
            b"blob" => Type::Blob,
            b"job" => Type::Job,
            b"channel" => Type::Channel,
            b"void" => Type::Void,
            b"list" => Type::list(self.inner_kind("list")?),
            b"dict" => Type::dict(self.inner_kind("dict")?),
            b"object" if self.starts(b"<") => match self.inner_kind("object")? {
                Type::Object(class) => Type::Object(class),
                _ => Type::Object(None),
            },
            b"func" => {
                let mut signature = Signature::open(Type::Unknown);
                if self.reads(b"(") {
                    self.function_kinds(&mut signature)?;
                    signature.returns = Type::Void;
                }
                if self.starts(b":") && self.rest().get(1).is_some_and(is_blank) {
                    self.go(1);
                    self.blanks();
                    signature.returns = self.kind()?;
                }
                Type::Function(Rc::new(signature))
            }
            _ if self.skips => {
                while matches!(self.rest(), [b'.', b, ..] if is_word(b)) {
                    self.go(1);
                    let count = word_length(self.rest());
                    self.go(count);
                }
                if name.is_empty() {
                    return self.fail("E1010: Type not recognized: ");
                }
                Type::Any
            }
            _ => {
                let class = self.class.clone().filter(|class| class.name == name);
                let mut entry = class
                    .map(|class| Entry::Class(class, false))
                    .or_else(|| self.scope.find(&name));
                if let Some(Entry::Import(import)) = &entry {
                    if self.reads(b".") {
                        let count = word_length(self.rest());
                        let member = self.rest()[..count].to_vec();
                        self.go(count);
                        entry = Some(self.editor.exported_by(
                            &import.clone(),
                            &member,
                            self.out,
                        )?);
                    }
                }
                match entry {
                    Some(Entry::Class(class, _)) => Type::Object(Some(class)),
                    Some(Entry::Alias(alias, _)) => alias.kind.clone(),
                    _ => {
                        self.at = start;
                        return self.fail_here("E1010: Type not recognized: ");
                    }
                }
            }
        })
    }
    /// Fail if a comma stands where a type in < and > ends. Measured: a script and what a function
    /// returns look at that before the names of the types.
    pub(super) fn one_kind(&mut self) -> Result<()> {
        let (rest, mut at, mut depth) = (self.rest(), 0, 0);
        loop {
            at += rest[at..].iter().take_while(|b| is_word(b)).count();
            if !rest[at..].starts_with(b"<") {
                break;
            }
            (at, depth) = (at + 1, depth + 1);
        }
        while depth > 0 && rest[at..].starts_with(b">") {
            (at, depth) = (at + 1, depth - 1);
        }
        if depth > 0 && rest[at..].starts_with(b",") {
            self.go(at);
            return self.fail_here("E488: Trailing characters: ");
        }
        Ok(())
    }
    /// The type between < and >.
    fn inner_kind(&mut self, of: &str) -> Result<Type> {
        if !self.starts(b"<") {
            let rest = self.rest();
            if rest[blanks(rest)..].starts_with(b"<") {
                return self.fail_here("E1068: No white space allowed before '<': ");
            }
            return self.fail(format!("E1008: Missing <type> after {of}"));
        }
        self.go(1);
        if self.rest().first().is_some_and(is_blank) {
            let rest = self.shown(self.at);
            return self.fail(format!("E1202: No white space allowed after '<': <{rest}"));
        }
        let kind = self.kind()?;
        if !self.starts(b">") {
            return self.fail_here("E1009: Missing > after type: ");
        }
        self.go(1);
        Ok(kind)
    }
    /// The types of the parameters of a function.
    fn function_kinds(&mut self, signature: &mut Signature) -> Result<()> {
        signature.known = true;
        let mut optional = false;
        self.space();
        while !self.reads(b")") {
            if self.starts(b"...") && self.rest()[3..].starts_with(b")") {
                return self.fail("E1010: Type not recognized: ");
            }
            if self.rest().is_empty() || signature.rest {
                return self.fail_here("E110: Missing ')'");
            }
            if self.reads(b"...") {
                signature.rest = true;
            } else if self.reads(b"?") {
                optional = true;
            } else if optional {
                return self.fail("E1007: Mandatory argument after optional argument");
            }
            let kind = self.kind()?;
            signature.params.push(kind);
            if !optional && !signature.rest {
                signature.least += 1;
            }
            self.space();
            if self.reads(b",") {
                self.blank_after(",")?;
                self.space();
            } else if !self.starts(b")") {
                return self.fail_here("E110: Missing ')'");
            }
        }
        Ok(())
    }
}

/// Whether a function belongs to a class and has an object.
pub(super) fn has_object(def: &Def) -> bool {
    def.class.is_some() && !def.fixed
}
