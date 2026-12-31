//! From the document of a style sheet to what a run needs.
use crate::{names::*, number::Signs, sheet::*, tree::*, xml, xpath::*, Fault, Library, Meter};
use std::{collections::HashMap, rc::Rc};

pub const XSLT: &str = "http://www.w3.org/1999/XSL/Transform";

/// The elements at the top of a style sheet and of those that it includes, without those that
/// it imports.
struct Unit {
    first: u32,
    rank: u32,
    elements: Vec<Place>,
}
struct Compiler<'a> {
    names: Names,
    library: &'a dyn Library,
    meter: &'a Meter,
    modules: Vec<Module>,
    units: Vec<Unit>,
    /// The addresses of the style sheets that are being read.
    open: Vec<String>,
    /// The variables that can be seen, in the order of their places.
    scope: Vec<Name>,
    globals: HashMap<Name, usize>,
    named: HashMap<Name, usize>,
    sets: HashMap<Name, usize>,
    /// What comes in place of a namespace in the result.
    aliases: HashMap<Word, (Word, Word)>,
    place: Place,
    steps: usize,
    xslt: Word,
}
impl Around for Compiler<'_> {
    fn space(&mut self, prefix: &str) -> Option<Word> {
        let prefix = self.names.known_word(prefix)?;
        let tree = &self.modules[self.place.module as usize].tree;
        tree.uri(tree.item(self.place.at).scope, prefix)
    }
    fn names(&mut self) -> &mut Names {
        &mut self.names
    }
    fn variable(&mut self, name: Name) -> Option<Variable> {
        let local = self.scope.iter().rposition(|own| *own == name);
        let local = local.map(Variable::Local);
        local.or_else(|| self.globals.get(&name).map(|at| Variable::Global(*at)))
    }
    fn place(&self) -> Place {
        self.place
    }
    fn doubt(&mut self, why: &str) {
        let fault = located(&self.tree(), self.place.at, why);
        self.library.say(&fault.0);
    }
}

pub fn compile(
    bytes: &[u8],
    name: &str,
    library: &dyn Library,
    meter: &Meter,
) -> Result<Sheet, Fault> {
    let mut names = Names::new();
    let xslt = names.word(XSLT);
    let mut own = Compiler {
        names,
        library,
        meter,
        modules: Vec::new(),
        units: Vec::new(),
        open: Vec::new(),
        scope: Vec::new(),
        globals: HashMap::new(),
        named: HashMap::new(),
        sets: HashMap::new(),
        aliases: HashMap::new(),
        place: Place { module: 0, at: 0 },
        steps: 0,
        xslt,
    };
    own.unit(bytes, name)?;
    own.sheet()
}

type Result2<T> = Result<T, Fault>;

/// What is wrong, with the file and the line of the element.
fn located(tree: &Tree, at: u32, why: &str) -> Fault {
    Fault(format!("{}:{}: {why}", tree.from, tree.line(at)))
}
fn is_space(text: &str) -> bool {
    text.bytes()
        .all(|byte| matches!(byte, b' ' | b'\n' | b'\t' | b'\r'))
}
fn tokens(text: &str) -> impl Iterator<Item = &str> {
    text.split([' ', '\n', '\t', '\r'])
        .filter(|word| !word.is_empty())
}

impl Compiler<'_> {
    fn tree(&self) -> Rc<Tree> {
        self.modules[self.place.module as usize].tree.clone()
    }
    fn bad<T>(&self, why: impl AsRef<str>) -> Result2<T> {
        Err(located(&self.tree(), self.place.at, why.as_ref()))
    }
    /// The name of an element of XSLT.
    fn word_of(&self, tree: &Tree, at: u32) -> Option<String> {
        let item = tree.item(at);
        let (space, local) = self.names.parts(item.name);
        let is_right = item.kind == Kind::Element && space == self.xslt;
        is_right.then(|| self.names.text(local).to_string())
    }
    /// The value of an attribute without a namespace.
    fn attribute(&self, name: &str) -> Option<Rc<str>> {
        let name = self.names.known_name(EMPTY, self.names.known_word(name)?)?;
        self.tree().attribute(self.place.at, name).map(Into::into)
    }
    fn needed(&self, name: &str) -> Result2<Rc<str>> {
        match self.attribute(name) {
            Some(value) => Ok(value),
            None => self.bad(format!("the attribute {name} is missing")),
        }
    }
    fn yes(&self, name: &str) -> Result2<Option<bool>> {
        match self.attribute(name).as_deref() {
            None => Ok(None),
            Some("yes") => Ok(Some(true)),
            Some("no") => Ok(Some(false)),
            Some(_) if self.is_forward() => Ok(None),
            Some(value) => self.bad(format!("{name} is \"{value}\", and not yes or no")),
        }
    }

    // What there is.

    /// Read a style sheet, after those that it imports.
    fn unit(&mut self, bytes: &[u8], name: &str) -> Result2<()> {
        let first = self.units.len() as u32;
        let mut elements = Vec::new();
        self.gather(bytes, name, &mut elements)?;
        let rank = self.units.len() as u32;
        self.units.push(Unit {
            first,
            rank,
            elements,
        });
        Ok(())
    }
    fn gather(&mut self, bytes: &[u8], name: &str, out: &mut Vec<Place>) -> Result2<()> {
        if self.open.iter().any(|open| open == name) {
            return self.bad(format!("the style sheet {name} includes itself"));
        }
        if self.open.len() > 50 || self.modules.len() > 1000 {
            return self.bad("there are too many style sheets");
        }
        self.open.push(name.into());
        let read = xml::read_with_lines(bytes, &mut self.names, self.meter, name);
        let (tree, _) = read.map_err(|fault| Fault(format!("{name}: {fault}")))?;
        let tree = Rc::new(tree);
        let module = self.modules.len() as u32;
        self.modules.push(Module { tree: tree.clone() });
        let root = tree.document_element().unwrap_or(0);
        self.place = Place { module, at: root };
        let is_sheet = matches!(
            self.word_of(&tree, root).as_deref(),
            Some("stylesheet" | "transform")
        );
        if !is_sheet {
            let version = self.names.of(XSLT, "version");
            if tree.attribute(root, version).is_none() {
                return self.bad("this is no style sheet");
            }
            out.push(self.place);
            self.open.pop();
            return Ok(());
        }
        if self.attribute("version").is_none() {
            return self.bad("the attribute version is missing");
        }
        let children: Vec<u32> = tree.children(root).collect();
        let is_text = |at: &u32| tree.item(*at).kind == Kind::Text && !is_space(tree.text(*at));
        if children.iter().any(is_text) {
            return self.bad("there is text at the top");
        }
        for word in ["import", "include"] {
            for at in &children {
                if self.word_of(&tree, *at).as_deref() != Some(word) {
                    continue;
                }
                self.place = Place { module, at: *at };
                let address = self.needed("href")?;
                let Some((bytes, name)) = self.library.read(&address, &tree.from) else {
                    return self.bad(format!("the style sheet \"{address}\" is not there"));
                };
                if word == "import" {
                    self.unit(&bytes, &name)?;
                } else {
                    // Its elements stand where the include does, which marks their end.
                    let mut inner = Vec::new();
                    self.gather(&bytes, &name, &mut inner)?;
                    out.append(&mut inner);
                    out.push(Place { module, at: *at });
                }
            }
        }
        // In the order of the document, with what came from others in the place of its element.
        let mut ordered = Vec::new();
        let mut included = std::mem::take(out).into_iter().peekable();
        for at in children {
            match self.word_of(&tree, at).as_deref() {
                Some("include") => {
                    let end = Place { module, at };
                    ordered.extend(included.by_ref().take_while(|place| *place != end));
                }
                Some("import") => (),
                _ if tree.item(at).kind == Kind::Element => ordered.push(Place { module, at }),
                _ => (),
            }
        }
        *out = ordered;
        self.open.pop();
        Ok(())
    }

    fn sheet(mut self) -> Result2<Sheet> {
        let units = std::mem::take(&mut self.units);
        let mut sheet = Sheet {
            names: Rc::new(Names::new()),
            modules: Vec::new(),
            templates: Vec::new(),
            rules: Quick::default(),
            globals: Vec::new(),
            keys: Vec::new(),
            decimals: HashMap::from([(None, Signs::default())]),
            sets: Vec::new(),
            stripping: Vec::new(),
            output: Output::default(),
        };
        // Names first, since a body can use what comes behind it.
        let mut templates = Vec::new();
        let mut globals: Vec<(Place, Name, bool)> = Vec::new();
        let mut keys = Vec::new();
        let mut sets: Vec<Vec<Place>> = Vec::new();
        let mut decimals: HashMap<Option<Name>, Place> = HashMap::new();
        for unit in &units {
            let (mut templates_here, mut globals_here) = (HashMap::new(), HashMap::new());
            for place in &unit.elements {
                self.place = *place;
                self.meter.step()?;
                let tree = self.tree();
                let Some(word) = self.word_of(&tree, place.at) else {
                    let root = tree.document_element().unwrap_or(0);
                    if place.at == root {
                        templates.push((*place, unit.first, unit.rank));
                    } else if self.names.parts(tree.item(place.at).name).0 == EMPTY {
                        return self.bad("an element at the top has no namespace");
                    }
                    continue;
                };
                match &*word {
                    "template" => {
                        if let Some(name) = self.attribute("name") {
                            let name = self.name(&name)?;
                            if templates_here.insert(name, ()).is_some() {
                                return self.bad("there is another template with this name");
                            }
                            self.named.insert(name, templates.len());
                        } else if self.attribute("match").is_none() {
                            return self.bad("a template needs the attribute match or name");
                        }
                        templates.push((*place, unit.first, unit.rank));
                    }
                    "variable" | "param" => {
                        let name = self.needed("name")?;
                        let name = self.name(&name)?;
                        if globals_here.insert(name, ()).is_some() {
                            return self.bad("there is another variable with this name");
                        }
                        let own = (*place, name, word == "param");
                        match self.globals.get(&name) {
                            Some(at) => globals[*at] = own,
                            None => {
                                self.globals.insert(name, globals.len());
                                globals.push(own);
                            }
                        }
                    }
                    "key" => keys.push(*place),
                    "attribute-set" => {
                        let name = self.needed("name")?;
                        let name = self.name(&name)?;
                        let at = *self.sets.entry(name).or_insert(sets.len());
                        if at == sets.len() {
                            sets.push(Vec::new());
                        }
                        sets[at].push(*place);
                    }
                    "decimal-format" => {
                        let name = match self.attribute("name") {
                            Some(name) => Some(self.name(&name)?),
                            None => None,
                        };
                        decimals.insert(name, *place);
                    }
                    "namespace-alias" => self.alias()?,
                    "strip-space" | "preserve-space" => {
                        let strips = word == "strip-space";
                        self.stripping(strips, unit.rank, &mut sheet.stripping)?;
                    }
                    "output" => self.output(&mut sheet.output)?,
                    "import" => return self.bad("xsl:import has to come first"),
                    _ if self.is_forward() => (),
                    _ => return self.bad(format!("xsl:{word} cannot be here")),
                }
            }
        }
        // In one style sheet a full name counts more than a namespace, and that more than any
        // name. The last one of the same kind comes first.
        sheet.stripping.reverse();
        sheet.stripping.sort_by_key(|own| {
            let kind = match own.test {
                Test::Name(_) => 0,
                Test::Space(_) => 1,
                _ => 2,
            };
            (std::cmp::Reverse(own.rank), kind)
        });
        for (name, place) in decimals {
            self.place = place;
            let signs = self.signs()?;
            sheet.decimals.insert(name, signs);
        }
        for list in sets {
            let mut ops = Vec::new();
            for place in list {
                self.place = place;
                let tree = self.tree();
                if let Some(names) = self.attribute("use-attribute-sets") {
                    ops.push(Op::Sets(self.set_names(&names)?));
                }
                for at in tree.children(place.at) {
                    let is_text = tree.item(at).kind == Kind::Text && !is_space(tree.text(at));
                    let is_right = self.word_of(&tree, at).as_deref() == Some("attribute");
                    if is_right {
                        self.op(Place { at, ..place }, &mut ops)?;
                    } else if tree.item(at).kind == Kind::Element || is_text {
                        return self.bad("an attribute set has only attributes in it");
                    }
                }
            }
            sheet.sets.push(ops);
        }
        for (place, name, is_param) in globals {
            self.place = place;
            let value = self.source()?;
            sheet.globals.push(Global {
                name,
                value,
                is_param,
            });
        }
        for place in keys {
            self.place = place;
            let name = self.needed("name")?;
            let (pattern, value) = (self.needed("match")?, self.needed("use")?);
            sheet.keys.push(Key {
                name: self.name(&name)?,
                pattern: self.pattern(&pattern)?,
                value: self.expr(&value)?,
            });
        }
        let mut rules: Vec<(Option<Name>, Rule)> = Vec::new();
        for (at, (place, first, rank)) in templates.into_iter().enumerate() {
            self.place = place;
            let body = self.template(place, at, rank, &mut rules)?;
            sheet.templates.push(Template { body, first, rank });
        }
        sheet.rules = sorted(rules);
        sheet.names = self.names.into();
        sheet.modules = self.modules;
        Ok(sheet)
    }
    fn template(
        &mut self,
        place: Place,
        number: usize,
        rank: u32,
        rules: &mut Vec<(Option<Name>, Rule)>,
    ) -> Result2<Vec<Op>> {
        let tree = self.tree();
        let is_whole = self.word_of(&tree, place.at).is_none();
        let (pattern, mode) = match is_whole {
            true => (Some("/".into()), None),
            false => (self.attribute("match"), self.attribute("mode")),
        };
        let mode = match mode {
            Some(_) if pattern.is_none() => return self.bad("a mode needs the attribute match"),
            Some(mode) => Some(self.name(&mode)?),
            None => None,
        };
        let own = match self.attribute("priority").filter(|_| !is_whole) {
            Some(text) => match number_of(&text) {
                number if number.is_nan() => return self.bad("the priority is no number"),
                number => Some(number),
            },
            None => None,
        };
        if let Some(pattern) = pattern {
            for pattern in self.pattern(&pattern)?.0 {
                let rule = Rule {
                    template: number,
                    rank,
                    priority: own.unwrap_or_else(|| pattern.priority()),
                    order: rules.len(),
                    pattern,
                };
                rules.push((mode, rule));
            }
        }
        self.scope.clear();
        if is_whole {
            let mut body = Vec::new();
            self.op(place, &mut body)?;
            return Ok(body);
        }
        self.body(place, &["param"])
    }

    // Names and values.

    /// A name whose prefix counts, and which has no namespace without one.
    fn name(&mut self, text: &str) -> Result2<Name> {
        let text = text.trim_matches([' ', '\n', '\t', '\r']);
        let Some((prefix, local)) = split(text) else {
            return self.bad(format!("\"{text}\" is no name"));
        };
        let space = match prefix {
            "" => Some(EMPTY),
            _ => self.space(prefix),
        };
        let Some(space) = space else {
            return self.bad(format!("the prefix \"{prefix}\" is not declared"));
        };
        let local = self.names.word(local);
        Ok(self.names.name(space, local))
    }
    fn set_names(&mut self, text: &str) -> Result2<Vec<usize>> {
        let mut out = Vec::new();
        for word in tokens(text) {
            let name = self.name(word)?;
            match self.sets.get(&name) {
                Some(at) => out.push(*at),
                None => return self.bad(format!("there is no attribute set \"{word}\"")),
            }
        }
        Ok(out)
    }
    /// The version of XSLT that counts for an element is not 1.0, so what is not known here can
    /// be from a later one.
    fn is_forward(&self) -> bool {
        let tree = self.tree();
        let known = |space, word| {
            let word = self.names.known_word(word)?;
            self.names.known_name(space, word)
        };
        let (own, other) = (known(EMPTY, "version"), known(self.xslt, "version"));
        let mut at = self.place.at;
        while at != NONE && tree.item(at).kind == Kind::Element {
            let is_sheet = matches!(
                self.word_of(&tree, at).as_deref(),
                Some("stylesheet" | "transform")
            );
            let name = if is_sheet { own } else { other };
            let is_literal = is_sheet || self.word_of(&tree, at).is_none();
            let version = name
                .filter(|_| is_literal)
                .and_then(|name| tree.attribute(at, name));
            if let Some(version) = version {
                return number_of(version) != 1.0;
            }
            at = tree.item(at).parent;
        }
        false
    }
    fn expr(&mut self, text: &str) -> Result2<Expr> {
        match parse(text, self) {
            Ok(expr) => Ok(expr),
            Err(fault) if self.is_forward() => Ok(Expr::Wrong(fault.0.into())),
            Err(fault) => self.bad(fault.0),
        }
    }
    /// An attribute value template.
    fn pieces(&mut self, text: &str) -> Result2<Vec<Piece>> {
        let mut out = Vec::new();
        let mut plain = String::new();
        let mut rest = text;
        while let Some(at) = rest.find(['{', '}']) {
            plain.push_str(&rest[..at]);
            let mark = &rest[at..=at];
            rest = &rest[at + 1..];
            if rest.starts_with(mark) {
                plain.push_str(mark);
                rest = &rest[1..];
                continue;
            }
            if mark == "}" {
                return self.bad("a } stands alone");
            }
            // A quote can have a bracket in it.
            let mut quote = None;
            let end = rest.find(|c: char| match quote {
                Some(own) => {
                    quote = quote.filter(|_| own != c);
                    false
                }
                None if matches!(c, '"' | '\'') => {
                    quote = Some(c);
                    false
                }
                None => c == '}',
            });
            let Some(end) = end else {
                return self.bad("a { has no end");
            };
            if !plain.is_empty() {
                out.push(Piece::Text(std::mem::take(&mut plain).into()));
            }
            out.push(Piece::Expr(self.expr(&rest[..end])?));
            rest = &rest[end + 1..];
        }
        plain.push_str(rest);
        if !plain.is_empty() {
            out.push(Piece::Text(plain.into()));
        }
        Ok(out)
    }
    fn pieces_of(&mut self, name: &str) -> Result2<Vec<Piece>> {
        match self.attribute(name) {
            Some(text) => self.pieces(&text),
            None => Ok(Vec::new()),
        }
    }
    fn pattern(&mut self, text: &str) -> Result2<Pattern> {
        let expr = parse(text, self).or_else(|fault| self.bad(fault.0))?;
        let is_wrong =
            |own: &Expr| matches!(own, Expr::Variable(_) | Expr::Call(Function::Current, ..));
        if expr.has(&is_wrong) {
            return self.bad(format!(
                "the pattern \"{text}\" has a variable or current()"
            ));
        }
        let all = match expr {
            Expr::Union(all) => all,
            one => vec![one],
        };
        let mut out = Vec::new();
        for one in all {
            match self.alternative(one) {
                Some(one) => out.push(Rc::new(one)),
                None => return self.bad(format!("\"{text}\" is no pattern")),
            }
        }
        Ok(Pattern(out))
    }
    fn alternative(&mut self, expr: Expr) -> Option<Alternative> {
        let is_set = |expr: &Expr| match expr {
            Expr::Call(Function::Id | Function::Key, words, _) => {
                words.iter().all(|word| matches!(word, Expr::Text(_)))
            }
            _ => false,
        };
        let (begin, steps) = match expr {
            Expr::Path(Start::Root, steps) => (Begin::Root, steps),
            Expr::Path(Start::Here, steps) => (Begin::Anywhere, steps),
            Expr::Path(Start::From(set), steps) if is_set(&set) => (Begin::Set(*set), steps),
            set if is_set(&set) => (Begin::Set(set), Vec::new()),
            _ => return None,
        };
        let mut out = Vec::new();
        let mut is_deep = false;
        for mut step in steps {
            match step.axis {
                Axis::DescendantOrSelf if step.test == Test::Node && step.predicates.is_empty() => {
                    is_deep = true;
                    continue;
                }
                Axis::Descendant => {
                    is_deep = true;
                    step.axis = Axis::Child;
                }
                Axis::Child | Axis::Attribute => (),
                _ => return None,
            }
            self.steps += 1;
            let has_variable = step.predicates.iter().any(|own| match own {
                Predicate::Nth(_) => false,
                Predicate::Plain(expr) | Predicate::Any(expr) => {
                    expr.has(&|expr| matches!(expr, Expr::Variable(_)))
                }
            });
            out.push(PatternStep {
                step,
                is_deep: std::mem::take(&mut is_deep),
                id: if has_variable { 0 } else { self.steps },
            });
        }
        (!is_deep).then_some(Alternative { begin, steps: out })
    }

    // What stands at the top.

    fn alias(&mut self) -> Result2<()> {
        let mut found = [(EMPTY, EMPTY); 2];
        for (at, name) in ["stylesheet-prefix", "result-prefix"].iter().enumerate() {
            let prefix = self.needed(name)?;
            let prefix = if &*prefix == "#default" { "" } else { &prefix };
            let Some(space) = self.space(prefix) else {
                return self.bad(format!("the prefix \"{prefix}\" is not declared"));
            };
            found[at] = (self.names.word(prefix), space);
        }
        self.aliases.insert(found[0].1, found[1]);
        Ok(())
    }
    fn stripping(&mut self, strips: bool, rank: u32, out: &mut Vec<Stripping>) -> Result2<()> {
        for word in tokens(&self.needed("elements")?) {
            let test = match word.strip_suffix(":*") {
                _ if word == "*" => Test::Any,
                Some(prefix) => match self.space(prefix) {
                    Some(space) => Test::Space(space),
                    None => return self.bad(format!("the prefix \"{prefix}\" is not declared")),
                },
                None => Test::Name(self.element_name(word)?.0),
            };
            out.push(Stripping { test, strips, rank });
        }
        Ok(())
    }
    /// A name for which the namespace without a prefix counts too.
    fn element_name(&mut self, text: &str) -> Result2<(Name, Word)> {
        let Some((prefix, local)) = split(text) else {
            return self.bad(format!("\"{text}\" is no name"));
        };
        let Some(space) = self.space(prefix) else {
            return self.bad(format!("the prefix \"{prefix}\" is not declared"));
        };
        let local = self.names.word(local);
        Ok((self.names.name(space, local), self.names.word(prefix)))
    }
    fn output(&mut self, out: &mut Output) -> Result2<()> {
        if let Some(way) = self.attribute("method") {
            out.way = Some(match &*way {
                "xml" => Way::Xml,
                "html" => Way::Html,
                "text" => Way::Text,
                _ if self.is_forward() || way.contains(':') => Way::Xml,
                _ => return self.bad(format!("the method \"{way}\" is not known")),
            });
        }
        let set = |own: Option<Rc<str>>, out: &mut Option<Rc<str>>| {
            if own.is_some() {
                *out = own;
            }
        };
        set(self.attribute("version"), &mut out.version);
        set(self.attribute("doctype-public"), &mut out.public);
        set(self.attribute("doctype-system"), &mut out.system);
        set(self.attribute("media-type"), &mut out.media);
        if let Some(name) = self.attribute("encoding") {
            if crate::write::Coding::of(&name).is_none() {
                return self.bad(format!("the encoding \"{name}\" is not known"));
            }
            out.encoding = Some(name);
        }
        for (name, slot) in [
            ("omit-xml-declaration", &mut out.omits),
            ("standalone", &mut out.standalone),
            ("indent", &mut out.indent),
        ] {
            if let Some(yes) = self.yes(name)? {
                *slot = Some(yes);
            }
        }
        if let Some(names) = self.attribute("cdata-section-elements") {
            for word in tokens(&names) {
                let name = self.element_name(word)?.0;
                out.whole.push(name);
            }
        }
        Ok(())
    }
    fn signs(&mut self) -> Result2<Signs> {
        let mut signs = Signs::default();
        for (name, slot) in [
            ("decimal-separator", &mut signs.point),
            ("grouping-separator", &mut signs.group),
            ("minus-sign", &mut signs.minus),
            ("percent", &mut signs.percent),
            ("per-mille", &mut signs.mille),
            ("zero-digit", &mut signs.zero),
            ("digit", &mut signs.digit),
            ("pattern-separator", &mut signs.split),
        ] {
            if let Some(text) = self.attribute(name) {
                let mut all = text.chars();
                match (all.next(), all.next()) {
                    (Some(c), None) => *slot = c,
                    _ => return self.bad(format!("{name} has to be one character")),
                }
            }
        }
        if let Some(text) = self.attribute("infinity") {
            signs.infinity = text;
        }
        if let Some(text) = self.attribute("NaN") {
            signs.nan = text;
        }
        Ok(signs)
    }

    // What is in a template.

    /// The value of a variable or a parameter, for the element that is the place.
    fn source(&mut self) -> Result2<Source> {
        let place = self.place;
        let tree = self.tree();
        let is_empty = !self.has_content(&tree, place.at);
        match self.attribute("select") {
            Some(_) if !is_empty => self.bad("there is a select, and something inside"),
            Some(select) => Ok(Source::Expr(self.expr(&select)?)),
            None if is_empty => Ok(Source::Empty),
            None => Ok(Source::Body(self.body(place, &[])?)),
        }
    }
    fn has_content(&self, tree: &Tree, at: u32) -> bool {
        tree.children(at).any(|at| match tree.item(at).kind {
            Kind::Element => true,
            Kind::Text => self.counts(tree, at),
            _ => false,
        })
    }
    /// Whether a text of the style sheet is more than space between its elements.
    fn counts(&self, tree: &Tree, at: u32) -> bool {
        let parent = tree.item(at).parent;
        let space = self.names.known_word("space");
        let space = space.and_then(|space| self.names.known_name(XML_SPACE, space));
        !is_space(tree.text(at))
            || self.word_of(tree, parent).as_deref() == Some("text")
            || tree.keeps_space(parent, space)
    }
    /// What is in an element. FIRST names elements that can only be at the start, and SKIP those
    /// that somebody else reads.
    fn body(&mut self, place: Place, first: &[&str]) -> Result2<Vec<Op>> {
        self.body_without(place, first, &[])
    }
    fn body_without(&mut self, place: Place, first: &[&str], skip: &[&str]) -> Result2<Vec<Op>> {
        self.meter.step()?;
        let tree = self.modules[place.module as usize].tree.clone();
        let mark = self.scope.len();
        let mut out = Vec::new();
        let mut is_start = true;
        for at in tree.children(place.at) {
            let here = Place { at, ..place };
            match tree.item(at).kind {
                Kind::Text if self.counts(&tree, at) => {
                    out.push(Op::Text(tree.text(at).into(), false));
                    is_start = false;
                }
                Kind::Element => {
                    self.place = here;
                    let word = self.word_of(&tree, at);
                    let word = word.as_deref().unwrap_or("");
                    if word == "param" {
                        if !is_start || !first.contains(&word) {
                            return self.bad("xsl:param has to come first in a template");
                        }
                        let name = self.needed("name")?;
                        let name = self.name(&name)?;
                        let source = self.source()?;
                        out.push(Op::Param(name, source));
                        self.see(here, name)?;
                    } else if !skip.contains(&word) {
                        is_start = false;
                        self.op(here, &mut out)?;
                    } else if !is_start {
                        return self.bad(format!("xsl:{word} has to come first"));
                    }
                }
                _ => (),
            }
        }
        self.place = place;
        self.scope.truncate(mark);
        Ok(out)
    }
    /// A variable can be seen from here on.
    fn see(&mut self, place: Place, name: Name) -> Result2<()> {
        self.place = place;
        if self.scope.contains(&name) {
            return self.bad("a variable of this name is there already");
        }
        self.scope.push(name);
        Ok(())
    }
    /// A text out of what is in an element, without a tree where there is only text.
    fn content(&mut self, place: Place) -> Result2<Content> {
        let ops = self.body(place, &[])?;
        let is_simple = |op: &Op| matches!(op, Op::Text(..) | Op::ValueOf(..));
        if !ops.iter().all(is_simple) {
            return Ok(Content::Body(ops));
        }
        let pieces = ops.into_iter().filter_map(|op| match op {
            Op::Text(text, _) => Some(Piece::Text(text)),
            Op::ValueOf(expr, _) => Some(Piece::Expr(expr)),
            _ => None,
        });
        Ok(Content::Pieces(pieces.collect()))
    }
    fn withs(&mut self, place: Place) -> Result2<Vec<With>> {
        let tree = self.tree();
        let mut out: Vec<With> = Vec::new();
        for at in tree.children(place.at) {
            if tree.item(at).kind != Kind::Element {
                continue;
            }
            self.place = Place { at, ..place };
            match self.word_of(&tree, at).as_deref() {
                Some("with-param") => {
                    let name = self.needed("name")?;
                    let name = self.name(&name)?;
                    if out.iter().any(|with| with.name == name) {
                        return self.bad("a parameter is there twice");
                    }
                    let value = self.source()?;
                    out.push(With { name, value });
                }
                Some("sort") => (),
                _ => return self.bad("this cannot be here"),
            }
        }
        self.place = place;
        Ok(out)
    }
    fn sorts(&mut self, place: Place) -> Result2<Vec<SortKey>> {
        let tree = self.tree();
        let mut out = Vec::new();
        for at in tree.children(place.at) {
            if self.word_of(&tree, at).as_deref() == Some("sort") {
                self.place = Place { at, ..place };
                let select = self.attribute("select").unwrap_or_else(|| ".".into());
                out.push(SortKey {
                    select: self.expr(&select)?,
                    order: self.pieces_of("order")?,
                    data: self.pieces_of("data-type")?,
                    case: self.pieces_of("case-order")?,
                });
            }
        }
        self.place = place;
        Ok(out)
    }
    fn op(&mut self, place: Place, out: &mut Vec<Op>) -> Result2<()> {
        self.place = place;
        let tree = self.tree();
        let Some(word) = self.word_of(&tree, place.at) else {
            return self.literal(place, &tree, out);
        };
        let op = match &*word {
            "text" => {
                let is_raw = self.yes("disable-output-escaping")? == Some(true);
                if tree
                    .children(place.at)
                    .any(|at| tree.item(at).kind == Kind::Element)
                {
                    return self.bad("xsl:text has an element in it");
                }
                match tree.text(place.at) {
                    "" => return Ok(()),
                    text => Op::Text(text.into(), is_raw),
                }
            }
            "value-of" => {
                let is_raw = self.yes("disable-output-escaping")? == Some(true);
                let select = self.needed("select")?;
                Op::ValueOf(self.expr(&select)?, is_raw)
            }
            "copy-of" => {
                let select = self.needed("select")?;
                Op::CopyOf(self.expr(&select)?)
            }
            "element" => {
                let named = self.named_by_run()?;
                let mut ops = self.used_sets()?;
                ops.extend(self.body(place, &[])?);
                Op::Element(named, ops)
            }
            "attribute" => {
                let named = self.named_by_run()?;
                Op::Attribute(named, self.content(place)?)
            }
            "comment" => Op::Comment(self.content(place)?),
            "processing-instruction" => {
                let name = self.needed("name")?;
                Op::Instruction(self.pieces(&name)?, self.content(place)?)
            }
            "copy" => {
                let sets = match self.attribute("use-attribute-sets") {
                    Some(names) => self.set_names(&names)?,
                    None => Vec::new(),
                };
                Op::Copy(sets, self.body(place, &[])?)
            }
            "if" => {
                let test = self.needed("test")?;
                Op::If(self.expr(&test)?, self.body(place, &[])?)
            }
            "choose" => self.choose(place, &tree)?,
            "for-each" => {
                let select = self.needed("select")?;
                let select = self.expr(&select)?;
                let sorts = self.sorts(place)?;
                Op::ForEach(select, sorts, self.body_without(place, &[], &["sort"])?)
            }
            "apply-templates" => {
                let select = match self.attribute("select") {
                    Some(select) => Some(self.expr(&select)?),
                    None => None,
                };
                let mode = match self.attribute("mode") {
                    Some(mode) => Some(self.name(&mode)?),
                    None => None,
                };
                Op::Apply(select, mode, self.sorts(place)?, self.withs(place)?)
            }
            "apply-imports" => Op::ApplyImports,
            "call-template" => {
                let text = self.needed("name")?;
                let name = self.name(&text)?;
                let Some(at) = self.named.get(&name).copied() else {
                    return self.bad(format!("there is no template \"{text}\""));
                };
                Op::Call(at, self.withs(place)?)
            }
            "variable" => {
                let name = self.needed("name")?;
                let name = self.name(&name)?;
                let source = self.source()?;
                out.push(Op::Variable(source));
                return self.see(place, name);
            }
            "number" => self.numbering()?,
            "message" => {
                let stops = self.yes("terminate")? == Some(true);
                Op::Message(self.content(place)?, stops)
            }
            "fallback" => return Ok(()),
            _ if self.is_forward() => self.unknown(place, &tree)?,
            _ => {
                self.doubt(&format!("xsl:{word} cannot be here"));
                self.unknown(place, &tree)?
            }
        };
        out.push(op);
        Ok(())
    }
    fn unknown(&mut self, place: Place, tree: &Tree) -> Result2<Op> {
        let name = self.names.local(tree.item(place.at).name).to_string();
        let mut ops = None;
        for at in tree.children(place.at) {
            if self.word_of(tree, at).as_deref() == Some("fallback") {
                let own = self.body(Place { at, ..place }, &[])?;
                ops.get_or_insert_with(Vec::new).extend(own);
            }
        }
        self.place = place;
        let why = format!("the instruction \"{name}\" is not known");
        Ok(Op::Unknown(located(tree, place.at, &why).0.into(), ops))
    }
    fn named_by_run(&mut self) -> Result2<Box<Named>> {
        let name = self.needed("name")?;
        let space = match self.attribute("namespace") {
            Some(text) => Some(self.pieces(&text)?),
            None => None,
        };
        Ok(Box::new(Named {
            name: self.pieces(&name)?,
            space,
            place: self.place,
        }))
    }
    fn used_sets(&mut self) -> Result2<Vec<Op>> {
        match self.attribute("use-attribute-sets") {
            Some(names) => Ok(vec![Op::Sets(self.set_names(&names)?)]),
            None => Ok(Vec::new()),
        }
    }
    fn choose(&mut self, place: Place, tree: &Tree) -> Result2<Op> {
        let mut out = Vec::new();
        let mut is_over = false;
        for at in tree.children(place.at) {
            if tree.item(at).kind != Kind::Element {
                continue;
            }
            let here = Place { at, ..place };
            self.place = here;
            let test = match self.word_of(tree, at).as_deref() {
                Some("when") if !is_over => {
                    let test = self.needed("test")?;
                    Some(self.expr(&test)?)
                }
                Some("otherwise") if !is_over && !out.is_empty() => {
                    is_over = true;
                    None
                }
                _ => return self.bad("this cannot be here in xsl:choose"),
            };
            out.push((test, self.body(here, &[])?));
        }
        self.place = place;
        match out.is_empty() {
            true => self.bad("xsl:choose has no xsl:when"),
            false => Ok(Op::Choose(out)),
        }
    }
    fn numbering(&mut self) -> Result2<Op> {
        let level = match self.attribute("level").as_deref() {
            None | Some("single") => Level::Single,
            Some("multiple") => Level::Multiple,
            Some("any") => Level::Any,
            Some(_) => return self.bad("the level is wrong"),
        };
        let value = match self.attribute("value") {
            Some(value) => Some(self.expr(&value)?),
            None => None,
        };
        let mut patterns = [None, None];
        for (at, name) in ["count", "from"].iter().enumerate() {
            if let Some(text) = self.attribute(name) {
                patterns[at] = Some(self.pattern(&text)?);
            }
        }
        let [count, from] = patterns;
        let is_steady = [&count, &from]
            .into_iter()
            .flatten()
            .flat_map(|own| &own.0)
            .all(|own| {
                !matches!(own.begin, Begin::Set(_)) && own.steps.iter().all(|step| step.id != 0)
            });
        Ok(Op::Number(Box::new(Numbering {
            value,
            level,
            count,
            from,
            format: self.pieces_of("format")?,
            separator: self.pieces_of("grouping-separator")?,
            size: self.pieces_of("grouping-size")?,
            is_steady,
        })))
    }
    /// The namespaces that an attribute names at an element or around it. An element of a style
    /// sheet has it without a namespace, and any other one with that of XSLT.
    fn listed(&mut self, place: Place, tree: &Tree, name: &str) -> Result2<Vec<Word>> {
        let word = self.names.word(name);
        let (own, other) = (
            self.names.name(EMPTY, word),
            self.names.name(self.xslt, word),
        );
        let mut out = Vec::new();
        let mut at = place.at;
        while at != NONE && tree.item(at).kind == Kind::Element {
            let word = self.word_of(tree, at);
            let name = match word.as_deref() {
                Some("stylesheet" | "transform") => Some(own),
                Some(_) => None,
                None => Some(other),
            };
            if let Some(list) = name.and_then(|name| tree.attribute(at, name)) {
                self.place = Place { at, ..place };
                for prefix in tokens(list) {
                    let known = if prefix == "#default" { "" } else { prefix };
                    match self.space(known) {
                        Some(space) => out.push(space),
                        None => {
                            return self.bad(format!("the prefix \"{prefix}\" is not declared"))
                        }
                    }
                }
            }
            at = tree.item(at).parent;
        }
        self.place = place;
        Ok(out)
    }
    fn literal(&mut self, place: Place, tree: &Rc<Tree>, out: &mut Vec<Op>) -> Result2<()> {
        let item = *tree.item(place.at);
        let extensions = self.listed(place, tree, "extension-element-prefixes")?;
        let (space, local) = self.names.parts(item.name);
        if extensions.contains(&space) {
            out.push(self.unknown(place, tree)?);
            return Ok(());
        }
        let mut excluded = self.listed(place, tree, "exclude-result-prefixes")?;
        excluded.extend(extensions);
        excluded.push(self.xslt);
        // Another namespace can come in the place of the one in the style sheet.
        let changed = |own: &Self, prefix: Word, space: Word| match own.aliases.get(&space) {
            Some((prefix, space)) => (*prefix, *space),
            None => (prefix, space),
        };
        let (prefix, space) = changed(self, item.prefix, space);
        let name = self.names.name(space, local);
        let mut spaces = Vec::new();
        for (prefix, uri) in tree.spaces(place.at) {
            let own = changed(self, prefix, uri);
            let is_alias = self.aliases.contains_key(&uri);
            if prefix != XML && (is_alias || !excluded.contains(&uri)) && !spaces.contains(&own) {
                spaces.push(own);
            }
        }
        let mut attributes = Vec::new();
        let mut ops = Vec::new();
        for at in tree.attributes(place.at) {
            let own = tree.item(at);
            let (space, local) = self.names.parts(own.name);
            if space == self.xslt {
                if self.names.text(local) == "use-attribute-sets" {
                    let sets = self.set_names(tree.text(at))?;
                    ops.push(Op::Sets(sets));
                }
                continue;
            }
            let (prefix, space) = match space {
                EMPTY => (EMPTY, EMPTY),
                _ => changed(self, own.prefix, space),
            };
            let value = self.pieces(tree.text(at))?;
            attributes.push((self.names.name(space, local), prefix, value));
        }
        if !ops.is_empty() {
            let own = attributes.drain(..);
            ops.extend(own.map(|(name, prefix, value)| Op::Put(name, prefix, value)));
        }
        ops.extend(self.body(place, &[])?);
        let literal = Literal {
            name,
            prefix,
            spaces,
            attributes,
        };
        out.push(Op::Literal(literal.into(), ops));
        Ok(())
    }
}

impl Alternative {
    /// How much a rule with it counts, by section 5.5.
    fn priority(&self) -> f64 {
        match (&self.begin, &self.steps[..]) {
            (Begin::Anywhere, [only]) if !only.is_deep && only.step.predicates.is_empty() => {
                match only.step.test {
                    Test::Name(_) | Test::Instruction(Some(_)) => 0.0,
                    Test::Space(_) => -0.25,
                    _ => -0.5,
                }
            }
            _ => 0.5,
        }
    }
    /// The kinds of nodes that it can hold for, and the name if there is only one.
    fn kinds(&self) -> (Vec<Kind>, Option<Name>) {
        const INSIDE: [Kind; 4] = [Kind::Element, Kind::Text, Kind::Comment, Kind::Instruction];
        let Some(last) = self.steps.last() else {
            return match self.begin {
                Begin::Root => (vec![Kind::Root], None),
                _ => {
                    let all = INSIDE.iter().chain(&[Kind::Root, Kind::Attribute]);
                    (all.copied().collect(), None)
                }
            };
        };
        let main = match last.step.axis {
            Axis::Attribute => Kind::Attribute,
            _ => Kind::Element,
        };
        match last.step.test {
            Test::Name(name) => (vec![main], Some(name)),
            Test::Any | Test::Space(_) => (vec![main], None),
            Test::Node if main == Kind::Attribute => (vec![main], None),
            Test::Node => (INSIDE.to_vec(), None),
            _ if main == Kind::Attribute => (Vec::new(), None),
            Test::Text => (vec![Kind::Text], None),
            Test::Comment => (vec![Kind::Comment], None),
            Test::Instruction(_) => (vec![Kind::Instruction], None),
        }
    }
}
/// The rules by mode and kind, the one that counts most first.
fn sorted(rules: Vec<(Option<Name>, Rule)>) -> Quick<Option<Name>, Rules> {
    let mut out: Quick<Option<Name>, Rules> = Quick::default();
    for (mode, rule) in &rules {
        let (kinds, name) = rule.pattern.kinds();
        let own = out.entry(*mode).or_default();
        for kind in kinds {
            match name {
                Some(name) => own
                    .named
                    .entry((kind, name))
                    .or_default()
                    .push(rule.clone()),
                None => own.other.entry(kind).or_default().push(rule.clone()),
            }
        }
    }
    let order = |list: &mut Vec<Rule>| {
        list.sort_by(|one, other| {
            let by_rank = other.rank.cmp(&one.rank);
            let by_priority = || other.priority.total_cmp(&one.priority);
            by_rank
                .then_with(by_priority)
                .then_with(|| other.order.cmp(&one.order))
        });
    };
    for own in out.values_mut() {
        for ((kind, _), list) in &mut own.named {
            list.extend(own.other.get(kind).into_iter().flatten().cloned());
            order(list);
        }
        own.other.values_mut().for_each(order);
    }
    out
}
