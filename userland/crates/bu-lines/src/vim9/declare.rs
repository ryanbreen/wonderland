//! :class, :interface, :enum, and :type: Vim's reference manual, vim9class.txt.
use super::{
    classes::{Access, Class, Field, First, Method, Shape, Static},
    code::{Code, Def, Expr, Place, State, Step, What},
    commands::command_named,
    compile::{Compiler, Home, Local, Making},
    run::Machine,
    scopes::{Entry, Hold},
    text::{is_blank, starts_word, word_length},
    types::{Fit, Signature, Type},
};
use crate::{functions::WHOLE, script::THROWN, value::Value, Result};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

fn shown(text: &[u8]) -> String {
    String::from_utf8_lossy(text).into_owned()
}

/// A variable that a class declares, before its first value is known.
struct Declared {
    name: Vec<u8>,
    kind: Option<Type>,
    access: Access,
    word: &'static str,
    shared: bool,
    first: Option<Place>,
    row: usize,
}
/// A value of an enum: its name, and where its arguments are.
struct Named {
    name: Vec<u8>,
    given: Option<Place>,
    row: usize,
}

impl Compiler<'_> {
    /// The command of one of these, whose word was read.
    pub(super) fn class_now(&mut self, word: &'static str) -> Result<()> {
        self.blanks();
        if word == "type" {
            return self.type_now();
        }
        let shape = match word {
            "abstract" => {
                if !starts_word(self.rest(), b"class") {
                    return self.fail_here("E475: Invalid argument: ");
                }
                self.go(5);
                self.blanks();
                Shape::Abstract
            }
            "interface" => Shape::Interface,
            "enum" => Shape::Enum,
            _ => Shape::Class,
        };
        let count = word_length(self.rest());
        if !self.rest().first().is_some_and(u8::is_ascii_uppercase) {
            return self.fail_here(match shape {
                Shape::Class | Shape::Abstract => {
                    "E1314: Class name must start with an uppercase letter: "
                }
                Shape::Interface => "E1343: Interface name must start with an uppercase letter: ",
                Shape::Enum => "E1415: Enum name must start with an uppercase letter: ",
            });
        }
        let name = self.rest()[..count].to_vec();
        self.go(count);
        if self.rest().first().is_some_and(|b| !is_blank(b)) {
            return self.fail_here("E1315: White space required after name: ");
        }
        if self.is_taken(&name) {
            return self.fail(format!(
                "E1041: Redefining script item: \"{}\"",
                shown(&name)
            ));
        }
        let class = Class::new(&name, shape);
        let mut implements: Vec<Vec<u8>> = Vec::new();
        let mut extends = None;
        loop {
            self.blanks();
            if starts_word(self.rest(), b"extends") {
                match shape {
                    Shape::Enum => return self.fail("E1416: Enum cannot extend a class or enum"),
                    _ if extends.is_some() => return self.fail("E1352: Duplicate \"extends\""),
                    _ => {}
                }
                self.go(7);
                self.blanks();
                extends = Some(self.path_name());
            } else if starts_word(self.rest(), b"implements") {
                if !implements.is_empty() {
                    return self.fail("E1350: Duplicate \"implements\"");
                }
                if shape == Shape::Interface {
                    return self.fail("E1381: Interface cannot use \"implements\"");
                }
                self.go(10);
                loop {
                    self.blanks();
                    let name = self.path_name();
                    if name.is_empty() {
                        return self.fail("E1389: Missing name after implements");
                    }
                    if implements.contains(&name) {
                        let name = shown(&name);
                        return self.fail(format!(
                            "E1351: Duplicate interface after \"implements\": {name}"
                        ));
                    }
                    implements.push(name);
                    if !self.reads(b",") {
                        break;
                    }
                }
            } else {
                break;
            }
        }
        self.ends()?;
        let around = self.class.replace(class.clone());
        let result = self.body(&class, extends, implements);
        self.class = around;
        self.own_names.clear();
        result?;
        self.scope.add(&name, Entry::Class(class, false));
        Ok(())
    }
    /// A name with dots in it.
    fn path_name(&mut self) -> Vec<u8> {
        let count = super::compile::dotted(self.rest());
        let name = self.rest()[..count].to_vec();
        self.go(count);
        name
    }
    /// The class that a name stands for.
    fn class_named(&mut self, name: &[u8]) -> Result<Option<Entry>> {
        let mut parts = name.split(|b| *b == b'.');
        let first = parts.next().unwrap_or_default();
        let entry = self.scope.find(first);
        Ok(match (entry, parts.next()) {
            (Some(Entry::Import(import)), Some(member)) => {
                Some(self.editor.exported_by(&import, member, self.out)?)
            }
            (Some(Entry::Alias(alias, _)), None) => match &alias.kind {
                Type::Object(Some(class)) => Some(Entry::Class(class.clone(), false)),
                _ => Some(Entry::Alias(alias, false)),
            },
            (entry, None) => entry,
            _ => None,
        })
    }
    /// Say two things that are wrong, or make an exception of the first one.
    fn both<T>(&mut self, first: String, second: String) -> Result<T> {
        self.editor.detail = first.into_bytes();
        match self.wrong(WHOLE, b"") {
            THROWN => Err(THROWN),
            _ => self.fail(second),
        }
    }

    /// The commands of a class up to its end, and then all that they say of it.
    fn body(
        &mut self,
        class: &Rc<Class>,
        extends: Option<Vec<u8>>,
        implements: Vec<Vec<u8>>,
    ) -> Result<()> {
        let shape = class.shape.get();
        let end = match shape {
            Shape::Interface => "endinterface",
            Shape::Enum => "endenum",
            _ => "endclass",
        };
        // What it extends is only wrong where the class ends.
        let mut parent = None;
        if let Some(name) = &extends {
            parent = match self.class_named(name)? {
                Some(Entry::Class(parent, _)) => Some(parent),
                _ => None,
            };
            let fits = |parent: &Rc<Class>| match shape {
                Shape::Interface => parent.shape.get() == Shape::Interface,
                _ => matches!(parent.shape.get(), Shape::Class | Shape::Abstract),
            };
            if let Some(parent) = parent.as_ref().filter(|parent| fits(parent)) {
                Rc::make_mut(&mut class.fields.borrow_mut())
                    .extend(parent.fields.borrow().iter().cloned());
                class
                    .methods
                    .borrow_mut()
                    .extend(parent.methods.borrow().iter().cloned());
                let _ = class.parent.set(parent.clone());
            }
        }
        let mut values = Vec::new();
        if shape == Shape::Enum {
            for (name, kind) in [(&b"name"[..], Type::Text), (b"ordinal", Type::Number)] {
                Rc::make_mut(&mut class.fields.borrow_mut()).push(Field {
                    name: name.to_vec(),
                    kind,
                    access: Access::Read,
                    fixed: false,
                    first: None,
                });
            }
            values = self.enum_values()?;
        }
        let inherited = class.fields.borrow().len();
        let above = class.methods.borrow().len();
        let mut declared: Vec<Declared> = Vec::new();
        let mut own: Vec<Vec<u8>> = Vec::new();
        // What does not go with the class above is said at the end.
        let mut late: Option<String> = None;
        loop {
            if !self.next_command() {
                self.now = self.lines.len();
                return self.fail(match shape {
                    Shape::Interface => "E1057: Missing :endinterface",
                    Shape::Enum => "E1420: Missing :endenum",
                    _ => "E1057: Missing :endclass",
                });
            }
            self.now = self.at.row;
            let start = self.at;
            let word = &self.rest()[..word_length(self.rest())];
            if command_named(word) == Some(end) {
                self.go(word_length(self.rest()));
                self.ends()?;
                if let Some(text) = late {
                    return self.fail(text);
                }
                break;
            }
            let (mut public, mut fixed, mut open) = (false, false, false);
            loop {
                let count = word_length(self.rest());
                let on = match &self.rest()[..count] {
                    b"public" if !fixed => &mut public,
                    b"static" if !(open && shape == Shape::Abstract) => &mut fixed,
                    b"abstract" if !fixed => &mut open,
                    _ => break,
                };
                *on = true;
                self.go(count);
                self.blanks();
            }
            if open && self.word() != b"def" {
                match shape {
                    Shape::Abstract => {
                        return self.fail("E1371: Abstract must be followed by \"def\"");
                    }
                    Shape::Class => {
                        let text = self.shown(start);
                        return self.fail(format!(
                            "E1372: Abstract method \"{text}\" cannot be defined in a concrete class"
                        ));
                    }
                    _ => {}
                }
            }
            let count = word_length(self.rest());
            match &self.rest()[..count] {
                word @ (b"var" | b"final" | b"const") => {
                    let word = match word {
                        b"var" => "var",
                        b"final" => "final",
                        _ => "const",
                    };
                    self.go(count);
                    let one = self.declared(start, word, shape, public, fixed)?;
                    let plain = |name: &[u8]| name.strip_prefix(b"_").unwrap_or(name).to_vec();
                    let same = |other: &[u8]| plain(other) == plain(&one.name);
                    let double = declared.iter().any(|other| same(&other.name))
                        || !one.shared
                            && class.fields.borrow()[..inherited]
                                .iter()
                                .any(|other| same(&other.name));
                    let known = declared.iter().any(|other| same(&other.name));
                    let double = double || shape == Shape::Enum && one.name == b"values";
                    if one.shared {
                        self.own_names.push(one.name.clone());
                    }
                    if double {
                        let text = format!("E1369: Duplicate variable: {}", shown(&one.name));
                        if known {
                            return self.fail(text);
                        }
                        late.get_or_insert(text);
                    }
                    if !one.shared {
                        Rc::make_mut(&mut class.fields.borrow_mut()).push(Field {
                            name: one.name.clone(),
                            kind: one.kind.clone().unwrap_or(Type::Any),
                            access: one.access,
                            fixed: word != "var",
                            first: None,
                        });
                    }
                    declared.push(one);
                }
                b"def" => {
                    if public {
                        return self.fail("E1388: public keyword not supported for a method");
                    }
                    self.go(3);
                    self.blanks();
                    let other = self.method_now(class, start, fixed, open, above, &mut own)?;
                    late = late.or(other);
                }
                word if matches!(
                    command_named(word),
                    Some("endclass" | "endinterface" | "endenum")
                ) =>
                {
                    let word = shown(word);
                    return self.fail(format!("E476: Invalid command: {word}, expected {end}"));
                }
                _ => {
                    self.at = start;
                    let rest = shown(self.rest());
                    return self.fail(match (public, fixed, shape) {
                        (true, ..) => "E1331: public must be followed by \"var\" or \"static\" or \"final\" or \"const\"".into(),
                        (_, true, _) => "E1368: Static must be followed by \"var\" or \"def\" or \"final\" or \"const\"".into(),
                        (.., Shape::Interface) => format!("E1345: Not a valid command in an interface: {rest}"),
                        (.., Shape::Enum) => format!("E1419: Not a valid command in an Enum: {rest}"),
                        _ => format!("E1318: Not a valid command in a class: {rest}"),
                    });
                }
            }
        }
        let last = self.at;
        let result = self.finished(
            class,
            extends.zip(Some(parent)),
            implements,
            declared,
            values,
        );
        self.at = last;
        result
    }
    /// A variable of a class, up to where its first value starts.
    fn declared(
        &mut self,
        start: Place,
        word: &'static str,
        shape: Shape,
        public: bool,
        shared: bool,
    ) -> Result<Declared> {
        self.blanks();
        let count = word_length(self.rest());
        let name = self.rest()[..count].to_vec();
        if count == 0 || name[0].is_ascii_digit() {
            return self.fail_here("E1317: Invalid object variable declaration: ");
        }
        self.go(count);
        if shape == Shape::Interface {
            let error = match (shared, public, name[0]) {
                _ if word == "final" => "E1408: Final variable not supported in an interface",
                _ if word == "const" => "E1410: Const variable not supported in an interface",
                (true, ..) => "E1378: Static member not supported in an interface",
                (_, true, _) => "E1387: public variable not supported in an interface",
                (.., b'_') => "E1379: Protected variable not supported in an interface",
                _ => "",
            };
            if !error.is_empty() {
                return self.fail(error);
            }
        }
        if public && name[0] == b'_' {
            let text = self.shown(start);
            return self.fail(format!(
                "E1332: public variable name cannot start with underscore: {text}"
            ));
        }
        let mut kind = None;
        if self.rest().trim_ascii_start().starts_with(b":") && !self.starts(b":") {
            let text = [&name, self.rest()].concat();
            let text = shown(&text);
            return self.fail(format!(
                "E1059: No white space allowed before colon: {text}"
            ));
        }
        if self.reads(b":") {
            self.blank_after(":")?;
            self.blanks();
            kind = Some(self.kind()?);
        }
        self.blanks();
        let mut first = None;
        if self.starts(b"=") {
            if shape == Shape::Interface {
                return self.fail("E1344: Cannot initialize a variable in an interface");
            }
            self.blanks_around(self.at, "=")?;
            self.go(1);
            self.operand()?;
            first = Some(self.at);
            let skips = std::mem::replace(&mut self.skips, true);
            let read = self.expression();
            self.skips = skips;
            read?;
        } else if kind.is_none() {
            return self.fail("E1022: Type or initialization required");
        }
        self.ends()?;
        if self.starts(b"|") {
            return self.fail_here("E488: Trailing characters: ");
        }
        let access = match name[0] {
            b'_' => Access::Own,
            _ if public => Access::Public,
            _ => Access::Read,
        };
        Ok(Declared {
            name,
            kind,
            access,
            word,
            shared,
            first,
            row: self.now,
        })
    }
    /// A method of a class, whose word was read.
    fn method_now(
        &mut self,
        class: &Rc<Class>,
        start: Place,
        fixed: bool,
        open: bool,
        above: usize,
        own: &mut Vec<Vec<u8>>,
    ) -> Result<Option<String>> {
        let shape = class.shape.get();
        let count = word_length(self.rest());
        let name = self.rest()[..count].to_vec();
        if name.is_empty() {
            return self.fail_here("E1318: Not a valid command in a class: ");
        }
        if open && !matches!(shape, Shape::Abstract) {
            let text = self.shown(start);
            return self.fail(match shape {
                Shape::Interface => "E1404: Abstract cannot be used in an interface".to_string(),
                _ => format!(
                    "E1372: Abstract method \"{text}\" cannot be defined in a concrete class"
                ),
            });
        }
        if shape == Shape::Interface {
            if fixed {
                return self.fail("E1378: Static member not supported in an interface");
            }
            if name[0] == b'_' {
                return self.fail("E1380: Protected method not supported in an interface");
            }
        }
        let makes = name.starts_with(b"new") || name.starts_with(b"_new");
        let own_text = |word: &[u8]| crate::known::is_known(word);
        let asked = matches!(&name[..], b"len" | b"empty" | b"string");
        if name[0].is_ascii_lowercase() && !makes && !asked {
            if own_text(&name) {
                let name = shown(&name);
                return self.fail(format!(
                    "E1412: Builtin object method \"{name}\" not supported"
                ));
            }
            let rest = shown(self.rest());
            return self.fail(format!(
                "E1267: Function name must start with a capital: {rest}"
            ));
        }
        if asked && fixed {
            let name = shown(&name);
            return self.fail(format!(
                "E1413: Builtin class method \"{name}\" not supported"
            ));
        }
        if name == b"new" && fixed && shape != Shape::Abstract {
            return self.fail("E1370: Cannot define a \"new\" method as static");
        }
        self.go(count);
        let whole = [
            format!("<SNR>{}_", self.scope.script).as_bytes(),
            &class.name,
            b".",
            &name,
        ]
        .concat();
        let bare = open || shape == Shape::Interface;
        let def = self.function_here(&whole, &name, fixed, bare)?;
        self.now = self.at.row;
        self.ends()?;
        if makes && shape == Shape::Abstract {
            return self.fail("E1359: Cannot define a \"new\" method in an abstract class");
        }
        let plain = |name: &[u8]| name.strip_prefix(b"_").unwrap_or(name).to_vec();
        if own.contains(&plain(&name)) {
            return self.fail(format!("E1355: Duplicate function: {}", shown(&name)));
        }
        own.push(plain(&name));
        if asked {
            let want = Rc::new(Signature {
                params: Vec::new(),
                least: 0,
                rest: false,
                known: true,
                returns: match name[0] {
                    b'l' => Type::Number,
                    b'e' => Type::Bool,
                    _ => Type::Text,
                },
            });
            if Self::differs(&want, &def.signature()) {
                return self.fail(Self::other_kind(&name, &want, &def.signature()));
            }
            self.editor.nine.texts |= name[0] == b's';
        }
        let method = Method {
            name: name.clone(),
            def: def.clone(),
            open: bare,
        };
        if fixed {
            class.functions.borrow_mut().push(method);
            return Ok(None);
        }
        if makes && !bare {
            class.makers.borrow_mut().push(method);
            return Ok(None);
        }
        let hidden = class.methods.borrow()[..above]
            .iter()
            .find(|other| other.name != name && plain(&other.name) == plain(&name))
            .and_then(|other| other.def.class.clone());
        if let Some(other) = hidden {
            class.methods.borrow_mut().push(method);
            let (name, whose) = (shown(&name), shown(&other.name));
            return Ok(Some(format!(
                "E1377: Access level of method \"{name}\" is different in class \"{whose}\""
            )));
        }
        let old = class.methods.borrow()[..above]
            .iter()
            .position(|other| other.name == name);
        let Some(old) = old else {
            class.methods.borrow_mut().push(method);
            return Ok(None);
        };
        let (before, now) = (class.methods.borrow()[old].def.signature(), def.signature());
        class.methods.borrow_mut()[old] = method;
        Ok(Self::differs(&before, &now).then(|| Self::other_kind(&name, &before, &now)))
    }
    fn differs(want: &Signature, have: &Signature) -> bool {
        want.params.len() != have.params.len()
            || want.rest != have.rest
            || Type::Function(Rc::new(want.clone())).takes(&Type::Function(Rc::new(have.clone())))
                == Fit::No
            || matches!((&want.returns, &have.returns), (Type::Void, other) | (other, Type::Void) if !matches!(other, Type::Void | Type::Any))
    }

    fn other_kind(name: &[u8], want: &Rc<Signature>, have: &Rc<Signature>) -> String {
        let (want, have) = (Type::Function(want.clone()), Type::Function(have.clone()));
        format!(
            "E1383: Method \"{}\": type mismatch, expected {} but got {}",
            shown(name),
            want.name(),
            have.name()
        )
    }
    /// The class has all its parts. See whether they fit, and give the variables their values.
    fn finished(
        &mut self,
        class: &Rc<Class>,
        extends: Option<(Vec<u8>, Option<Rc<Class>>)>,
        implements: Vec<Vec<u8>>,
        declared: Vec<Declared>,
        values: Vec<Named>,
    ) -> Result<()> {
        if let Some((name, parent)) = extends {
            let there =
                name == class.name || parent.is_some() || self.class_named(&name)?.is_some();
            let name = shown(&name);
            if !there {
                return self.fail(format!("E1353: Class name not found: {name}"));
            }
            if class.parent.get().is_none() {
                return self.fail(format!("E1354: Cannot extend {name}"));
            }
        }
        for name in &implements {
            let entry = self.class_named(name)?;
            let said = shown(name);
            let Some(entry) = entry else {
                return self.fail(format!("E1346: Interface name not found: {said}"));
            };
            let Entry::Class(interface, _) = entry else {
                return self.fail(format!("E1347: Not a valid interface: {said}"));
            };
            if interface.shape.get() != Shape::Interface {
                return self.fail(format!("E1347: Not a valid interface: {said}"));
            }
            class.interfaces.borrow_mut().push(interface);
        }
        // The variables first: what the methods and the interfaces need are their types.
        for one in &declared {
            let Some(place) = one.first else {
                if one.shared {
                    let kind = one.kind.clone().unwrap_or(Type::Any);
                    self.add_static(class, one, kind.clone(), kind.first());
                }
                continue;
            };
            self.now = one.row;
            if one.shared {
                self.at = place;
                let value = self.expression()?;
                let code = match &one.kind {
                    Some(kind) => self.wanted(value, kind, 0)?,
                    None => value.code,
                };
                let value = self.value_now(&code)?;
                let kind = one.kind.clone().unwrap_or_else(|| match Type::of(&value) {
                    Type::Null | Type::Unknown => Type::Any,
                    kind => kind,
                });
                kind.mark(&value);
                if one.word == "const" {
                    value.lock(true, 100)?;
                }
                self.add_static(class, one, kind, value);
                continue;
            }
            let (first, kind) = self.first_of(place, one)?;
            if let Some(field) = Rc::make_mut(&mut class.fields.borrow_mut())
                .iter_mut()
                .find(|field| field.name == one.name)
            {
                (field.first, field.kind) = (Some(first), kind);
            }
        }
        self.implemented(class)?;
        let concrete = matches!(class.shape.get(), Shape::Class | Shape::Enum);
        let open = class
            .methods
            .borrow()
            .iter()
            .find(|method| method.open)
            .cloned();
        if let Some(open) = open.filter(|_| concrete) {
            return self.fail(format!(
                "E1373: Abstract method \"{}\" is not implemented",
                shown(&open.name)
            ));
        }
        self.name_values(class, values)
    }
    fn add_static(&mut self, class: &Rc<Class>, one: &Declared, kind: Type, value: Value) {
        class.statics.borrow_mut().push(Static {
            name: one.name.clone(),
            kind,
            access: one.access,
            fixed: one.word != "var",
            slot: Rc::new(RefCell::new(value)),
        });
    }
    /// Fail unless a class has all that its interfaces say.
    fn implemented(&mut self, class: &Rc<Class>) -> Result<()> {
        let mut all = class.interfaces.borrow().clone();
        while let Some(interface) = all.pop() {
            all.extend(interface.parent.get().cloned());
            let whose = shown(&interface.name);
            let fields = interface.fields.borrow().clone();
            for want in fields.iter() {
                let name = shown(&want.name);
                let missing = format!(
                    "E1348: Variable \"{name}\" of interface \"{whose}\" is not implemented"
                );
                match class.field(&want.name) {
                    None => return self.fail(missing),
                    Some((_, have)) if have.access != want.access => {
                        let first = format!("E1367: Access level of variable \"{name}\" of interface \"{whose}\" is different");
                        return self.both(first, missing);
                    }
                    Some((_, have)) if have.kind != want.kind => {
                        let (want, have) = (want.kind.name(), have.kind.name());
                        let first = format!("E1382: Variable \"{name}\": type mismatch, expected {want} but got {have}");
                        return self.both(first, missing);
                    }
                    _ => {}
                }
            }
            let methods = interface.methods.borrow().clone();
            for want in methods {
                let name = shown(&want.name);
                let missing =
                    format!("E1349: Method \"{name}\" of interface \"{whose}\" is not implemented");
                let Some((_, have)) = class.method(&want.name) else {
                    return self.fail(missing);
                };
                let (want, have) = (want.def.signature(), have.def.signature());
                if Self::differs(&want, &have) {
                    return self.both(Self::other_kind(name.as_bytes(), &want, &have), missing);
                }
            }
        }
        Ok(())
    }
    /// The first value of a variable of an object. It can use those before it as this.name.
    fn first_of(&mut self, place: Place, one: &Declared) -> Result<(First, Type)> {
        let this = Place {
            row: place.row,
            col: 0,
        };
        let class = self.class.clone();
        loop {
            self.at = place;
            let mut code = Code::default();
            let mut making = Making {
                returns: Some(Type::Any),
                ..Making::default()
            };
            let slot = making.slot();
            let home = match self.boxes.contains(&this) {
                true => {
                    making.cells = 1;
                    code.shared.push((slot, 0));
                    Home::Cell(0)
                }
                false => Home::Slot(slot),
            };
            making.locals.push(Local {
                name: b"this".to_vec(),
                kind: Type::Object(class.clone()),
                home,
                hold: Hold::Name,
                place: this,
                argument: false,
            });
            self.makings.push(making);
            let value = self.expression();
            let value = value.map(|value| (value.whole(), value));
            let value = match (value, &one.kind) {
                (Ok((have, value)), Some(kind)) => match kind.takes(&have) {
                    Fit::No => {
                        // Only who makes an object hears of it.
                        let text = format!(
                            "E1382: Variable \"{}\": type mismatch, expected {} but got {}",
                            shown(&one.name),
                            kind.name(),
                            have.name()
                        );
                        Ok((Expr::Fail(WHOLE, text.into_bytes()), kind.clone()))
                    }
                    _ => {
                        let code = self.wanted(value, kind, 0);
                        code.map(|code| (super::expressions::marked(code, kind), kind.clone()))
                    }
                },
                (Ok((have, value)), None) => {
                    let kind = match have {
                        Type::Null | Type::Unknown => Type::Any,
                        kind => kind,
                    };
                    Ok((super::expressions::marked(value.code, &kind), kind))
                }
                (Err(WHOLE), kind) => {
                    // Measured: only who makes an object hears of this too.
                    let text = std::mem::take(&mut self.editor.detail);
                    let kind = kind.clone().unwrap_or(Type::Any);
                    Ok((Expr::Fail(WHOLE, text), kind))
                }
                (Err(error), _) => Err(error),
            };
            let making = self.makings.pop().unwrap_or_default();
            if std::mem::take(&mut self.again) && value.is_ok() {
                continue;
            }
            self.boxes.clear();
            let (value, kind) = value?;
            let value = match one.word {
                "const" => Expr::Kept(Box::new(value)),
                _ => value,
            };
            if let Expr::Value(value) = value {
                kind.mark(&value);
                return Ok((First::Value(value), kind));
            }
            (code.slots, code.cells) = (making.most, making.cells);
            code.steps.push(Step {
                row: self.row_of(place.row),
                what: What::Return(Some(value)),
            });
            let name = class
                .as_ref()
                .map_or(Vec::new(), |class| class.name.clone());
            let name = [
                format!("<SNR>{}_", self.scope.script).as_bytes(),
                &name,
                b".new",
            ]
            .concat();
            let def = Def {
                name: name.into(),
                short: b"new".to_vec(),
                signature: RefCell::new(Rc::new(Signature {
                    params: Vec::new(),
                    least: 0,
                    rest: false,
                    known: true,
                    returns: kind.clone(),
                })),
                lines: self.lines.clone(),
                head: place,
                body: place,
                last: place.row,
                scope: self.scope.clone(),
                class,
                fixed: false,
                boxed: self.boxed,
                state: RefCell::new(State::Made(Rc::new(code))),
                exported: Cell::new(false),
            };
            return Ok((First::Code(Rc::new(def)), kind));
        }
    }

    /// The names at the start of an enum, each with what makes its value.
    fn enum_values(&mut self) -> Result<Vec<Named>> {
        let mut all: Vec<Named> = Vec::new();
        loop {
            let at = self.at;
            if !self.next_command() {
                self.now = self.lines.len();
                return self.fail("E1420: Missing :endenum");
            }
            self.now = self.at.row;
            let count = word_length(self.rest());
            let word = &self.rest()[..count];
            let known = matches!(
                word,
                b"var" | b"final" | b"const" | b"def" | b"static" | b"public" | b"endenum"
            );
            if known {
                self.at = at;
                return Ok(all);
            }
            if !word.first().is_some_and(u8::is_ascii_alphabetic) {
                return self.fail_here("E1418: Invalid enum value declaration: ");
            }
            let name = word.to_vec();
            if all.iter().any(|one| one.name == name) {
                return self.fail(format!("E1428: Duplicate enum value: {}", shown(&name)));
            }
            self.go(count);
            let mut given = None;
            if self.starts(b"(") {
                given = Some(self.at);
                if !self.over_brackets() {
                    return self.fail("E110: Missing ')'");
                }
            }
            all.push(Named {
                name,
                given,
                row: self.now,
            });
            self.blanks();
            if !self.reads(b",") {
                if !self.is_over() && !self.starts(b"|") {
                    return self.fail_here("E1123: Missing comma before argument: ");
                }
                self.ends()?;
                return Ok(all);
            }
        }
    }
    /// Make the values of an enum.
    fn name_values(&mut self, class: &Rc<Class>, values: Vec<Named>) -> Result<()> {
        for (ordinal, one) in values.into_iter().enumerate() {
            self.now = one.row;
            let maker = class.maker(b"new");
            let mut given = Vec::new();
            if let Some(place) = one.given {
                self.at = place;
                for value in self.arguments(&one.name)? {
                    let value = self.value_now(&value.code)?;
                    given.push(value);
                }
            }
            let own = [Value::Text(one.name.clone()), ordinal.into()];
            if maker.is_none() {
                given.splice(..0, own.iter().cloned());
                if given.len() > class.fields.borrow().len() {
                    return self.fail("E118: Too many arguments for function: new");
                }
            }
            let mut machine = Machine::loose(self.editor, self.out, &self.scope);
            let maker = maker.as_ref().map(|maker| &maker.def);
            let made = machine.made_of(class, maker, super::run::Given::Values(given));
            machine.end();
            let value = made?;
            if let Value::Object(Some(object)) = &value {
                let mut fields = object.fields.borrow_mut();
                for (place, own) in own.into_iter().enumerate() {
                    fields[place] = own;
                }
            }
            let slot = Rc::new(RefCell::new(value));
            class.values.borrow_mut().push((one.name, slot));
        }
        Ok(())
    }

    /// :type Name = type
    fn type_now(&mut self) -> Result<()> {
        let count = word_length(self.rest());
        let name = self.rest()[..count].to_vec();
        if name.is_empty() {
            return self.fail("E1397: Missing type alias name");
        }
        if !name[0].is_ascii_uppercase() {
            return self.fail_here("E1394: Type name must start with an uppercase letter: ");
        }
        self.go(count);
        self.blanks();
        if !self.starts(b"=") {
            return self.fail_here("E398: Missing '=': ");
        }
        self.blanks_around(self.at, "=")?;
        self.go(1);
        self.blanks();
        if self.is_over() {
            return self.fail("E1398: Missing type alias type");
        }
        let kind = self.kind()?;
        self.ends()?;
        let there = self.scope.names.borrow().get(&name).cloned();
        match there {
            Some(Entry::Alias(..)) => {
                return self.fail(format!(
                    "E1396: Type alias \"{}\" already exists",
                    shown(&name)
                ));
            }
            Some(_) => {
                return self.fail(format!(
                    "E1041: Redefining script item: \"{}\"",
                    shown(&name)
                ))
            }
            None if self.is_taken(&name) => {
                return self.fail(format!(
                    "E1041: Redefining script item: \"{}\"",
                    shown(&name)
                ))
            }
            None => {}
        }
        let alias = super::types::Alias {
            name: name.clone(),
            kind,
        };
        self.scope.add(&name, Entry::Alias(Rc::new(alias), false));
        Ok(())
    }
}
