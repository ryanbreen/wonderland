//! A document on its way through a style sheet. What is still to do is in a list of frames, so
//! that templates that call each other, however deep, take memory that the limits count, and not
//! the stack of the process.
use crate::{
    compile::XSLT, names::*, number, order::merge, sheet::*, tree::*, xml, xpath::*, Fault,
    Library, Meter,
};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

/// The mark of the number of a tree that stays until the end.
pub const KEPT: u32 = 1 << 31;

/// The values of parameters, for all who see them.
type Params<'a> = Option<Rc<Held<'a>>>;
/// Values, and the memory that was counted for them, which goes with them.
struct Held<'a> {
    values: Vec<(Name, Value)>,
    size: usize,
    meter: &'a Meter,
}
impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.meter.give(self.size);
    }
}
/// What to do once a frame has nothing left to do.
enum Then<'a> {
    Nothing,
    CloseElement,
    /// The next node of xsl:for-each.
    Each(Rc<Vec<Node>>, usize),
    /// The rule for the next node of xsl:apply-templates.
    Rules(Rc<Vec<Node>>, usize, Params<'a>),
    /// The tree that was built is the value of a variable.
    Bind,
    /// It is that of a parameter.
    Pass(Box<Passing<'a>>),
    Attribute(Name, Word),
    Comment,
    Instruction(Name),
    Message(bool),
    /// Whoever has started this run takes the tree.
    Stop,
}
/// Parameters on their way to templates.
struct Passing<'a> {
    with: &'a [With],
    values: Vec<(Name, Value)>,
    call: Call,
}
enum Call {
    Template(usize),
    Rules(Rc<Vec<Node>>, Option<Name>),
}
struct Frame<'a> {
    body: &'a [Op],
    next: usize,
    here: Here,
    /// The rule that has brought it here, and its mode.
    rule: Option<usize>,
    mode: Option<Name>,
    base: usize,
    locals: usize,
    trees: usize,
    params: Params<'a>,
    is_call: bool,
    then: Then<'a>,
}
enum Known {
    Not,
    Now,
    Is(Value),
}
type Index = Rc<HashMap<Rc<str>, Rc<Vec<Node>>>>;
pub struct Runner<'a> {
    pub sheet: &'a Sheet,
    pub names: Names,
    pub meter: &'a Meter,
    library: &'a dyn Library,
    /// The trees of variables, which go with the frame that has them, and how large they are.
    pub trees: Vec<Rc<Tree>>,
    sizes: Vec<usize>,
    pub kept: Vec<Rc<Tree>>,
    pub locals: Vec<Value>,
    /// How much memory was counted for each of them.
    weights: Vec<usize>,
    pub base: usize,
    globals: Vec<Known>,
    out: Vec<Builder>,
    frames: Vec<Frame<'a>>,
    calls: usize,
    /// How many runs are inside each other, for the values of global variables.
    runs: usize,
    keys: HashMap<(Name, u32), Option<Index>>,
    documents: HashMap<String, Option<u32>>,
    modules: Vec<Option<u32>>,
    /// The siblings that a step of a pattern with places holds for.
    siblings: Quick<usize, (Node, QuickSet<u32>)>,
    /// What xsl:number has counted last, by its place, the name that it goes by, and the
    /// parent: up to which node, and how many.
    counted: Quick<(usize, Name, Node), (Node, f64)>,
}

/// Give a document to a style sheet. The names of the result are those of the run.
pub fn run(
    sheet: &Sheet,
    source: Rc<Tree>,
    names: Rc<Names>,
    params: &[(&str, Given<'_>)],
    library: &dyn Library,
    meter: &Meter,
) -> Result<(Tree, Names), Fault> {
    let renamed = |names: &Names| {
        let mut own = Names::behind(Some(sheet.names.clone()));
        let source = adopt(&source, Some(names), &mut own, &sheet.stripping, meter)?;
        Ok::<_, Fault>((own, Rc::new(source)))
    };
    let (own, source) = match Rc::try_unwrap(names) {
        Ok(names) if names.is_behind(&sheet.names) => match sheet.stripping.is_empty() {
            true => (names, source.clone()),
            false => {
                let mut own = names;
                let source = adopt(&source, None, &mut own, &sheet.stripping, meter)?;
                (own, source.into())
            }
        },
        // Those of another style sheet, which made this document.
        Ok(names) => renamed(&names)?,
        Err(names) => renamed(&names)?,
    };
    let mut runner = Runner {
        sheet,
        names: own,
        meter,
        library,
        trees: Vec::new(),
        sizes: Vec::new(),
        kept: vec![source],
        locals: Vec::new(),
        weights: Vec::new(),
        base: 0,
        globals: sheet.globals.iter().map(|_| Known::Not).collect(),
        out: vec![Builder::new("".into())],
        frames: Vec::new(),
        calls: 0,
        runs: 0,
        keys: HashMap::new(),
        documents: HashMap::new(),
        modules: sheet.modules.iter().map(|_| None).collect(),
        siblings: Quick::default(),
        counted: Quick::default(),
    };
    let root = Node::new(KEPT, 0);
    runner.given(params, root)?;
    for at in 0..sheet.globals.len() {
        runner.global(at)?;
    }
    runner.rules(Rc::new(vec![root]), None, None);
    runner.go(0)?;
    let tree = runner.out.pop().map(|out| out.finish().0);
    match tree {
        Some(tree) => Ok((tree, runner.names)),
        None => Err(Fault::new("there is no result")),
    }
}

/// Which names a style sheet takes space from.
fn strips(rules: &[Stripping], item: &Item, names: &Names) -> bool {
    let rule = rules
        .iter()
        .find(|rule| rule.test.holds(item, Kind::Element, names));
    rule.is_some_and(|rule| rule.strips)
}
/// A copy of a tree with the names of a run, and without the space that the style sheet does not
/// want. NAMES are those of the tree, if it has others.
fn adopt(
    tree: &Tree,
    names: Option<&Names>,
    own: &mut Names,
    rules: &[Stripping],
    meter: &Meter,
) -> Result<Tree, Fault> {
    let mut out = Builder::new(tree.from.clone());
    let mut known: Quick<Name, Name> = Quick::default();
    let mut words: Quick<Word, Word> = Quick::default();
    let mut places: Quick<u32, u32> = Quick::default();
    let space = {
        let names = names.unwrap_or(own);
        let space = names.known_word("space");
        space.and_then(|space| names.known_name(XML_SPACE, space))
    };
    let has_space = space.is_some_and(|space| tree.items.iter().any(|item| item.name == space));
    // The elements that are open, whether what is only space goes, and whether xml:space keeps it.
    let mut open: Vec<(u32, bool, bool)> = Vec::new();
    let mut at = 1;
    let before = own.size;
    while at < tree.items.len() as u32 {
        meter.step()?;
        while open
            .last()
            .is_some_and(|(element, ..)| at >= tree.end(*element))
        {
            out.end();
            open.pop();
        }
        let item = tree.item(at);
        let mut word = |own: &mut Names, word: Word| match names {
            Some(names) => *words
                .entry(word)
                .or_insert_with(|| own.word(names.text(word))),
            None => word,
        };
        let name = match (known.get(&item.name), names) {
            (_, None) => item.name,
            (Some(name), _) => *name,
            (None, Some(names)) => {
                let (space, local) = names.parts(item.name);
                let (space, local) = (word(own, space), word(own, local));
                let name = own.name(space, local);
                known.insert(item.name, name);
                name
            }
        };
        let prefix = word(own, item.prefix);
        match item.kind {
            Kind::Element => {
                let parent = tree.item(item.parent).scope;
                out.start(name, prefix, meter)?;
                let mut scope = item.scope;
                let mut new = Vec::new();
                while scope != parent && scope != NONE {
                    let declared = &tree.scopes[scope as usize];
                    new.push((word(own, declared.prefix), word(own, declared.uri)));
                    scope = declared.outer;
                }
                for (prefix, uri) in new.into_iter().rev() {
                    out.declare(prefix, uri);
                }
                places.insert(at, out.open);
                let mut strips = !rules.is_empty() && {
                    let item = Item { name, ..*item };
                    strips(rules, &item, own)
                };
                let mut keeps = open.last().is_some_and(|(.., keeps)| *keeps);
                if let Some(space) = space.filter(|_| has_space) {
                    match tree.attribute(at, space) {
                        Some("preserve") => keeps = true,
                        Some("default") => keeps = false,
                        _ => (),
                    }
                }
                strips &= !keeps;
                open.push((at, strips, keeps));
            }
            Kind::Attribute => {
                out.new_attribute(name, prefix, tree.text(at));
            }
            Kind::Text => {
                let text = tree.text(at);
                let is_stripped = open.last().is_some_and(|(_, strips, _)| *strips)
                    && text
                        .bytes()
                        .all(|byte| matches!(byte, b' ' | b'\n' | b'\t' | b'\r'));
                if !is_stripped {
                    out.text(text, false, meter)?;
                }
            }
            kind => out.other(kind, name, tree.text(at), meter)?,
        }
        at += 1;
    }
    while open.pop().is_some() {
        out.end();
    }
    meter.take(own.size - before)?;
    let (mut own, _) = out.finish();
    let ids = tree
        .ids
        .iter()
        .filter_map(|(id, at)| Some((id.clone(), *places.get(at)?)));
    own.ids = ids.collect();
    own.unparsed = tree.unparsed.clone();
    Ok(own)
}

/// The names in an expression that comes from outside.
struct Outside<'a> {
    names: &'a mut Names,
}
impl Around for Outside<'_> {
    fn space(&mut self, prefix: &str) -> Option<Word> {
        (prefix == "xml").then_some(XML_SPACE)
    }
    fn names(&mut self) -> &mut Names {
        self.names
    }
    fn variable(&mut self, _: Name) -> Option<Variable> {
        None
    }
    fn place(&self) -> Place {
        Place { module: 0, at: 0 }
    }
    fn doubt(&mut self, _: &str) {}
}

impl<'a> Runner<'a> {
    /// The values of parameters from outside. One that the style sheet does not have counts for
    /// nothing.
    fn given(&mut self, params: &[(&str, Given<'_>)], root: Node) -> Result<(), Fault> {
        let mut seen = HashSet::new();
        for (name, given) in params {
            if !seen.insert(*name) {
                return Err(Fault(format!("the parameter \"{name}\" is there twice")));
            }
            let value = match given {
                Given::Text(text) => Value::Text((*text).into()),
                Given::Expr(text) => {
                    let names = &mut self.names;
                    let expr = parse(text, &mut Outside { names });
                    let expr =
                        expr.map_err(|fault| Fault(format!("the parameter \"{name}\": {fault}")))?;
                    self.value(&expr, &Here::at(root))?
                }
            };
            // {address}name is one with a namespace.
            let parts = name.strip_prefix('{').and_then(|rest| rest.split_once('}'));
            let (space, local) = parts.unwrap_or(("", name));
            let known = |word: &str| self.names.known_word(word);
            let own = known(space).zip(known(local));
            let own = own.and_then(|(space, local)| self.names.known_name(space, local));
            let is_own = |global: &Global| global.is_param && Some(global.name) == own;
            if let Some(at) = self.sheet.globals.iter().position(is_own) {
                self.globals[at] = Known::Is(value);
            }
        }
        Ok(())
    }
    pub fn global(&mut self, at: usize) -> Result<Value, Fault> {
        let sheet = self.sheet;
        let own = &sheet.globals[at];
        match &self.globals[at] {
            Known::Is(value) => return Ok(value.clone()),
            Known::Now => {
                let name = self.names.local(own.name);
                return Err(Fault(format!("the variable \"{name}\" needs itself")));
            }
            Known::Not => (),
        }
        if self.runs > 20 {
            return Err(Fault::new("too many variables need each other"));
        }
        self.runs += 1;
        self.globals[at] = Known::Now;
        let here = Here::at(Node::new(KEPT, 0));
        // Its value sees no variables of the template that asks.
        let base = std::mem::replace(&mut self.base, self.locals.len());
        let value = match &own.value {
            Source::Empty => Value::Text("".into()),
            Source::Expr(expr) => self.value(expr, &here)?,
            Source::Body(body) => {
                let first = self.frames.len();
                self.out.push(Builder::new("".into()));
                let mut frame = self.frame(body, here, Then::Stop);
                frame.base = self.locals.len();
                frame.rule = None;
                self.frames.push(frame);
                self.go(first)?;
                let tree = self.taken().0;
                self.kept.push(tree.into());
                Value::Tree(Node::new(KEPT | (self.kept.len() as u32 - 1), 0))
            }
        };
        self.weigh(&value)?;
        self.base = base;
        self.runs -= 1;
        self.globals[at] = Known::Is(value.clone());
        Ok(value)
    }
    /// Count the memory that a value holds, unless somebody else has it too, for whom it was
    /// counted. Whoever keeps the value gives it back.
    fn weigh(&self, value: &Value) -> Result<usize, Fault> {
        let size = match value {
            Value::Text(text) if Rc::strong_count(text) == 1 => text.len(),
            Value::Nodes(nodes) if Rc::strong_count(nodes) == 1 => nodes.len() * size_of::<Node>(),
            _ => 0,
        };
        self.meter.take(size)?;
        Ok(size)
    }
    fn local(&mut self, value: Value) -> Result<(), Fault> {
        self.weights.push(self.weigh(&value)?);
        self.locals.push(value);
        Ok(())
    }
    /// The last tree that was built, and its size.
    fn taken(&mut self) -> (Tree, usize) {
        let own = self.out.pop();
        own.unwrap_or_else(|| Builder::new("".into())).finish()
    }

    // The frames.

    /// A frame that goes on where the last one is.
    fn frame(&self, body: &'a [Op], here: Here, then: Then<'a>) -> Frame<'a> {
        let last = self.frames.last();
        Frame {
            body,
            next: 0,
            here,
            rule: last.and_then(|last| last.rule),
            mode: last.and_then(|last| last.mode),
            base: last.map_or(0, |last| last.base),
            locals: self.locals.len(),
            trees: self.trees.len(),
            params: None,
            is_call: false,
            then,
        }
    }
    fn push(&mut self, body: &'a [Op], here: Here, then: Then<'a>) {
        let frame = self.frame(body, here, then);
        self.frames.push(frame);
    }
    fn call(&mut self, template: usize, here: Here, params: Params<'a>) -> Result<(), Fault> {
        self.calls += 1;
        if self.calls > self.meter.depth {
            return Err(Fault::new("too many templates call each other"));
        }
        let sheet = self.sheet;
        let mut frame = self.frame(&sheet.templates[template].body, here, Then::Nothing);
        frame.base = self.locals.len();
        frame.is_call = true;
        frame.params = params;
        self.frames.push(frame);
        Ok(())
    }
    /// Take the rule for each of some nodes in turn.
    fn rules(&mut self, nodes: Rc<Vec<Node>>, mode: Option<Name>, params: Params<'a>) {
        let Some(first) = nodes.first() else { return };
        let here = Here::at(*first);
        let mut frame = self.frame(&[], here, Then::Rules(nodes, 0, params));
        frame.mode = mode;
        self.frames.push(frame);
    }
    /// Let go of the variables of a frame, and of the trees that came with it.
    fn cut(&mut self, locals: usize, trees: usize) {
        while self.locals.len() > locals {
            self.locals.pop();
            self.meter.give(self.weights.pop().unwrap_or(0));
        }
        while self.trees.len() > trees {
            self.trees.pop();
            self.meter.give(self.sizes.pop().unwrap_or(0));
        }
    }
    /// A tree becomes the value of something in the last frame.
    fn keep(&mut self, tree: Tree, size: usize) -> Value {
        let own = tree.size();
        // The rest that was too little to count is counted now, or let go with the tree.
        let size = match self.meter.take(own - size.min(own)) {
            Ok(()) => own,
            Err(_) => size,
        };
        self.trees.push(tree.into());
        self.sizes.push(size);
        Value::Tree(Node::new(self.trees.len() as u32 - 1, 0))
    }
    /// Go on until the frames from FIRST on are done.
    fn go(&mut self, first: usize) -> Result<(), Fault> {
        while self.frames.len() > first {
            self.meter.step()?;
            let last = self.frames.len() - 1;
            let frame = &mut self.frames[last];
            if let Some(op) = frame.body.get(frame.next) {
                frame.next += 1;
                self.base = frame.base;
                let here = frame.here;
                self.op(op, here)?;
                continue;
            }
            let (locals, trees) = (frame.locals, frame.trees);
            match &mut frame.then {
                Then::Each(nodes, at) => {
                    *at += 1;
                    if let Some(node) = nodes.get(*at) {
                        frame.here = Here {
                            node: *node,
                            position: *at + 1,
                            size: nodes.len(),
                            current: *node,
                        };
                        frame.next = 0;
                        self.cut(locals, trees);
                        continue;
                    }
                }
                Then::Rules(nodes, at, params) => {
                    if let Some(node) = nodes.get(*at) {
                        let here = Here {
                            node: *node,
                            position: *at + 1,
                            size: nodes.len(),
                            current: *node,
                        };
                        let params = params.clone();
                        *at += 1;
                        let mode = frame.mode;
                        self.rule(here, mode, params)?;
                        continue;
                    }
                }
                _ => (),
            }
            let Some(frame) = self.frames.pop() else {
                break;
            };
            self.calls -= usize::from(frame.is_call);
            self.cut(frame.locals, frame.trees);
            self.base = self.frames.last().map_or(0, |frame| frame.base);
            self.finish(frame.then, frame.here)?;
        }
        Ok(())
    }
    fn finish(&mut self, then: Then<'a>, here: Here) -> Result<(), Fault> {
        match then {
            Then::Nothing | Then::Each(..) | Then::Rules(..) | Then::Stop => (),
            Then::CloseElement => self.builder().end(),
            Then::Bind => {
                let (tree, size) = self.taken();
                let value = self.keep(tree, size);
                self.local(value)?;
            }
            Then::Pass(mut passing) => {
                let (tree, size) = self.taken();
                let value = self.keep(tree, size);
                let name = passing.with[passing.values.len()].name;
                passing.values.push((name, value));
                self.pass(passing, here)?;
            }
            Then::Attribute(name, prefix) => {
                let (tree, size) = self.taken();
                self.meter.give(size);
                self.put_attribute(name, prefix, tree.text(0))?;
            }
            Then::Comment => {
                let (tree, size) = self.taken();
                self.meter.give(size);
                self.comment(tree.text(0))?;
            }
            Then::Instruction(name) => {
                let (tree, size) = self.taken();
                self.meter.give(size);
                self.instruction(name, tree.text(0))?;
            }
            Then::Message(stops) => {
                let (tree, size) = self.taken();
                self.meter.give(size);
                self.message(tree.text(0), stops)?;
            }
        }
        Ok(())
    }
    fn builder(&mut self) -> &mut Builder {
        if self.out.is_empty() {
            self.out.push(Builder::new("".into()));
        }
        let last = self.out.len() - 1;
        &mut self.out[last]
    }
    /// The best rule for a node, or what is done without one.
    fn rule(&mut self, here: Here, mode: Option<Name>, params: Params<'a>) -> Result<(), Fault> {
        match self.find(here.node, mode, 0..u32::MAX)? {
            Some(template) => {
                self.call(template, here, params)?;
                if let Some(frame) = self.frames.last_mut() {
                    (frame.rule, frame.mode) = (Some(template), mode);
                }
                Ok(())
            }
            None => self.usual(here.node, mode),
        }
    }
    /// The rules that every style sheet has.
    fn usual(&mut self, node: Node, mode: Option<Name>) -> Result<(), Fault> {
        let tree = self.tree(node).clone();
        match tree.item(node.at).kind {
            _ if node.space > 0 => (),
            Kind::Root | Kind::Element => {
                let children: Rc<Vec<Node>> = Rc::new(self.children(node)?);
                self.calls += 1;
                if self.calls > self.meter.depth {
                    return Err(Fault::new("too many templates call each other"));
                }
                match children.is_empty() {
                    true => self.calls -= 1,
                    false => {
                        self.rules(children, mode, None);
                        if let Some(frame) = self.frames.last_mut() {
                            frame.is_call = true;
                        }
                    }
                }
            }
            Kind::Text | Kind::Attribute => {
                let meter = self.meter;
                self.builder().text(tree.text(node.at), false, meter)?;
            }
            _ => (),
        }
        Ok(())
    }
    /// The template of the best rule, from style sheets of these ranks.
    fn find(
        &mut self,
        node: Node,
        mode: Option<Name>,
        ranks: std::ops::Range<u32>,
    ) -> Result<Option<usize>, Fault> {
        let sheet = self.sheet;
        let Some(rules) = sheet.rules.get(&mode).filter(|_| node.space == 0) else {
            return Ok(None);
        };
        let tree = self.tree(node).clone();
        let item = tree.item(node.at);
        let named = rules.named.get(&(item.kind, item.name));
        let Some(list) = named.or_else(|| rules.other.get(&item.kind)) else {
            return Ok(None);
        };
        for rule in list {
            if ranks.contains(&rule.rank) && self.holds(&rule.pattern, node)? {
                return Ok(Some(rule.template));
            }
        }
        Ok(None)
    }

    // Patterns.

    pub fn matches(&mut self, pattern: &Pattern, node: Node) -> Result<bool, Fault> {
        for one in &pattern.0 {
            if self.holds(one, node)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn holds(&mut self, one: &Alternative, node: Node) -> Result<bool, Fault> {
        let tree = self.tree(node).clone();
        self.holds_from(one, one.steps.len(), node, &tree)
    }
    /// Whether the first COUNT steps of a pattern hold for a node.
    fn holds_from(
        &mut self,
        one: &Alternative,
        count: usize,
        node: Node,
        tree: &Rc<Tree>,
    ) -> Result<bool, Fault> {
        self.meter.step()?;
        let Some(last) = count.checked_sub(1) else {
            return match &one.begin {
                Begin::Anywhere => Ok(true),
                Begin::Root => Ok(node.at == 0),
                Begin::Set(expr) => {
                    let nodes = self.nodes(expr, &Here::at(node))?;
                    Ok(nodes.binary_search(&node).is_ok())
                }
            };
        };
        let own = &one.steps[last];
        let item = tree.item(node.at);
        let main = match own.step.axis {
            Axis::Attribute => Kind::Attribute,
            _ => Kind::Element,
        };
        let is_attribute = item.kind == Kind::Attribute;
        let is_right = own.step.test.holds(item, main, &self.names)
            && is_attribute == (main == Kind::Attribute)
            && item.parent != NONE;
        if !is_right || !own.step.predicates.is_empty() && !self.is_chosen(own, node, tree)? {
            return Ok(false);
        }
        if last == 0 && matches!(one.begin, Begin::Anywhere) {
            return Ok(true);
        }
        let mut up = item.parent;
        while up != NONE {
            if self.holds_from(one, last, node.beside(up), tree)? {
                return Ok(true);
            }
            if !own.is_deep {
                return Ok(false);
            }
            up = tree.item(up).parent;
        }
        Ok(false)
    }
    /// Whether the predicates of a step hold for a node among its siblings.
    fn is_chosen(&mut self, own: &PatternStep, node: Node, tree: &Rc<Tree>) -> Result<bool, Fault> {
        let is_plain = |own: &Predicate| matches!(own, Predicate::Plain(_));
        if own.step.predicates.iter().all(is_plain) {
            for predicate in &own.step.predicates {
                if let Predicate::Plain(expr) = predicate {
                    if !self.truth(expr, &Here::at(node))? {
                        return Ok(false);
                    }
                }
            }
            return Ok(true);
        }
        let parent = node.beside(tree.item(node.at).parent);
        if let Some((known, nodes)) = self.siblings.get(&own.id) {
            if *known == parent {
                return Ok(nodes.contains(&node.at));
            }
        }
        let nodes = self.step(&[parent], &own.step, &Here::at(node))?;
        let nodes: QuickSet<u32> = nodes.iter().map(|node| node.at).collect();
        let is_right = nodes.contains(&node.at);
        // A tree of a variable can go, and another one take its number.
        if node.tree & KEPT != 0 && own.id != 0 {
            self.siblings.insert(own.id, (parent, nodes));
        }
        Ok(is_right)
    }

    // The instructions.

    fn op(&mut self, op: &'a Op, here: Here) -> Result<(), Fault> {
        let meter = self.meter;
        match op {
            Op::Text(text, is_raw) => self.builder().text(text, *is_raw, meter)?,
            Op::ValueOf(expr, is_raw) => {
                let mut text = String::new();
                self.write(expr, &here, &mut text)?;
                self.builder().text(&text, *is_raw, meter)?;
            }
            Op::CopyOf(expr) => match self.value(expr, &here)? {
                Value::Nodes(nodes) => {
                    for node in nodes.iter() {
                        self.copy_all(*node)?;
                    }
                }
                Value::Tree(root) => self.copy_all(root)?,
                value => {
                    let text = self.as_text(&value)?;
                    self.builder().text(&text, false, meter)?;
                }
            },
            Op::Literal(own, body) => {
                self.builder().start(own.name, own.prefix, meter)?;
                for (prefix, uri) in &own.spaces {
                    self.declare(*prefix, *uri)?;
                }
                let space = self.names.parts(own.name).0;
                self.declare(own.prefix, space)?;
                for (name, prefix, value) in &own.attributes {
                    self.put_pieces(*name, *prefix, value, &here)?;
                }
                self.inside(body, here);
            }
            Op::Put(name, prefix, value) => self.put_pieces(*name, *prefix, value, &here)?,
            Op::Element(own, body) => match self.name_by_run(own, &here, true)? {
                Some((name, prefix)) => {
                    self.builder().start(name, prefix, meter)?;
                    let space = self.names.parts(name).0;
                    self.declare(prefix, space)?;
                    self.inside(body, here);
                }
                None => return Err(Fault::new("the name of an element is wrong")),
            },
            Op::Attribute(own, content) => {
                let Some((name, prefix)) = self.name_by_run(own, &here, false)? else {
                    return Err(Fault::new("the name of an attribute is wrong"));
                };
                match content {
                    Content::Pieces(pieces) => {
                        let text = self.joined(pieces, &here)?;
                        self.put_attribute(name, prefix, &text)?;
                    }
                    Content::Body(body) => self.build(body, here, Then::Attribute(name, prefix)),
                }
            }
            Op::Comment(content) => match content {
                Content::Pieces(pieces) => {
                    let text = self.joined(pieces, &here)?;
                    self.comment(&text)?;
                }
                Content::Body(body) => self.build(body, here, Then::Comment),
            },
            Op::Instruction(name, content) => {
                let name = self.joined(name, &here)?;
                if !is_simple(&name) || name.eq_ignore_ascii_case("xml") {
                    return Err(Fault::new("the name of a processing instruction is wrong"));
                }
                let before = self.names.size;
                let name = self.names.of("", &name);
                meter.take(self.names.size - before)?;
                match content {
                    Content::Pieces(pieces) => {
                        let text = self.joined(pieces, &here)?;
                        self.instruction(name, &text)?;
                    }
                    Content::Body(body) => self.build(body, here, Then::Instruction(name)),
                }
            }
            Op::Copy(sets, body) => self.copy_one(here, sets, body)?,
            Op::Sets(sets) => {
                for set in sets.iter().rev() {
                    self.set(*set, here)?;
                }
            }
            Op::If(test, body) => {
                if self.truth(test, &here)? {
                    self.push(body, here, Then::Nothing);
                }
            }
            Op::Choose(all) => {
                for (test, body) in all {
                    let is_right = match test {
                        Some(test) => self.truth(test, &here)?,
                        None => true,
                    };
                    if is_right {
                        self.push(body, here, Then::Nothing);
                        break;
                    }
                }
            }
            Op::ForEach(select, sorts, body) => {
                let nodes = self.nodes(select, &here)?;
                let nodes = self.sorted(nodes, sorts, &here)?;
                if let Some(first) = nodes.first() {
                    let inner = Here {
                        node: *first,
                        position: 1,
                        size: nodes.len(),
                        current: *first,
                    };
                    let mut frame = self.frame(body, inner, Then::Each(nodes, 0));
                    // Nobody overrides a rule from in here.
                    frame.rule = None;
                    self.frames.push(frame);
                }
            }
            Op::Apply(select, mode, sorts, with) => {
                let nodes = match select {
                    Some(select) => self.nodes(select, &here)?,
                    None => Rc::new(self.children(here.node)?),
                };
                let nodes = self.sorted(nodes, sorts, &here)?;
                self.start_pass(with, Call::Rules(nodes, *mode), here)?;
            }
            Op::ApplyImports => {
                let frame = self.frames.last();
                let (rule, mode) = frame.map_or((None, None), |frame| (frame.rule, frame.mode));
                let Some(rule) = rule else {
                    return Err(Fault::new("xsl:apply-imports has no rule to go on from"));
                };
                let own = &self.sheet.templates[rule];
                match self.find(here.node, mode, own.first..own.rank)? {
                    Some(template) => {
                        self.call(template, here, None)?;
                        if let Some(frame) = self.frames.last_mut() {
                            (frame.rule, frame.mode) = (Some(template), mode);
                        }
                    }
                    None => self.usual(here.node, mode)?,
                }
            }
            Op::Call(template, with) => self.start_pass(with, Call::Template(*template), here)?,
            Op::Variable(source) => self.bind(source, here)?,
            Op::Param(name, source) => {
                let params = self.frames.last().and_then(|frame| frame.params.clone());
                let mut given = params.iter().flat_map(|held| held.values.iter());
                match given.find(|(own, _)| own == name) {
                    Some((_, value)) => self.local(value.clone())?,
                    None => self.bind(source, here)?,
                }
            }
            Op::Number(own) => {
                let text = self.numbered(own, here)?;
                self.builder().text(&text, false, meter)?;
            }
            Op::Message(content, stops) => match content {
                Content::Pieces(pieces) => {
                    let text = self.joined(pieces, &here)?;
                    self.message(&text, *stops)?;
                }
                Content::Body(body) => self.build(body, here, Then::Message(*stops)),
            },
            Op::Unknown(why, body) => match body {
                Some(body) => self.push(body, here, Then::Nothing),
                None => return Err(Fault::new(&**why)),
            },
        }
        Ok(())
    }
    /// What is in an element that was just started.
    fn inside(&mut self, body: &'a [Op], here: Here) {
        match body {
            [] => self.builder().end(),
            body => self.push(body, here, Then::CloseElement),
        }
    }
    /// Build a tree of its own.
    fn build(&mut self, body: &'a [Op], here: Here, then: Then<'a>) {
        self.out.push(Builder::new("".into()));
        self.push(body, here, then);
    }
    fn bind(&mut self, source: &'a Source, here: Here) -> Result<(), Fault> {
        let value = match source {
            Source::Empty => Value::Text("".into()),
            Source::Expr(expr) => self.value(expr, &here)?,
            Source::Body(body) => {
                self.build(body, here, Then::Bind);
                return Ok(());
            }
        };
        self.local(value)
    }
    fn start_pass(&mut self, with: &'a [With], call: Call, here: Here) -> Result<(), Fault> {
        let passing = Passing {
            with,
            values: Vec::with_capacity(with.len()),
            call,
        };
        self.pass(passing.into(), here)
    }
    /// Get the values of the parameters that are left, and call.
    fn pass(&mut self, mut passing: Box<Passing<'a>>, here: Here) -> Result<(), Fault> {
        while let Some(with) = passing.with.get(passing.values.len()) {
            let value = match &with.value {
                Source::Empty => Value::Text("".into()),
                Source::Expr(expr) => self.value(expr, &here)?,
                Source::Body(body) => {
                    self.build(body, here, Then::Pass(passing));
                    return Ok(());
                }
            };
            passing.values.push((with.name, value));
        }
        let mut held = Held {
            values: passing.values,
            size: 0,
            meter: self.meter,
        };
        for (_, value) in &held.values {
            held.size += self.weigh(value)?;
        }
        let params = (!held.values.is_empty()).then(|| Rc::new(held));
        match passing.call {
            Call::Template(template) => {
                self.call(template, here, params)?;
                // The rule stays the same in a template that has a name.
            }
            Call::Rules(nodes, mode) => self.rules(nodes, mode, params),
        }
        Ok(())
    }
    fn set(&mut self, set: usize, here: Here) -> Result<(), Fault> {
        self.calls += 1;
        if self.calls > self.meter.depth {
            return Err(Fault::new("an attribute set uses itself"));
        }
        let sheet = self.sheet;
        let mut frame = self.frame(&sheet.sets[set], here, Then::Nothing);
        frame.base = self.locals.len();
        frame.is_call = true;
        self.frames.push(frame);
        Ok(())
    }
    pub fn joined(&mut self, pieces: &[Piece], here: &Here) -> Result<String, Fault> {
        let mut out = String::new();
        for piece in pieces {
            match piece {
                Piece::Text(text) => out.push_str(text),
                Piece::Expr(expr) => self.write(expr, here, &mut out)?,
            }
        }
        self.room(out.len())?;
        Ok(out)
    }

    // What goes into the result.

    /// The namespace of a prefix for the element that is open, if it is another one so far.
    fn declare(&mut self, prefix: Word, uri: Word) -> Result<(), Fault> {
        let meter = self.meter;
        let out = self.builder();
        let scope = out.tree.item(out.open).scope;
        meter.work(out.tree.count_of_spaces(scope) / 8)?;
        if prefix == XML || out.tree.uri(scope, prefix) == Some(uri) {
            return Ok(());
        }
        match out.declare(prefix, uri) {
            true => Ok(()),
            false => Err(Fault::new("there are too many namespaces")),
        }
    }
    /// The name that a run has made, with its prefix.
    fn name_by_run(
        &mut self,
        own: &Named,
        here: &Here,
        is_element: bool,
    ) -> Result<Option<(Name, Word)>, Fault> {
        let text = self.joined(&own.name, here)?;
        let Some((prefix, local)) = split(&text) else {
            return Ok(None);
        };
        if !is_element && own.space.is_none() && text == "xmlns" {
            return Ok(None);
        }
        let before = self.names.size;
        let space = match &own.space {
            Some(space) => {
                let space = self.joined(space, here)?;
                self.names.word(&space)
            }
            None if prefix.is_empty() && !is_element => EMPTY,
            None => {
                let tree = &self.sheet.modules[own.place.module as usize].tree;
                let known = self.names.known_word(prefix);
                let scope = tree.item(own.place.at).scope;
                match known.and_then(|prefix| tree.uri(scope, prefix)) {
                    Some(space) => space,
                    None => return Ok(None),
                }
            }
        };
        let local = self.names.word(local);
        let is_plain = space == EMPTY || prefix == "xmlns";
        let prefix = self.names.word(if is_plain { "" } else { prefix });
        let name = self.names.name(space, local);
        self.meter.take(self.names.size - before)?;
        Ok(Some((name, prefix)))
    }
    fn put_pieces(
        &mut self,
        name: Name,
        prefix: Word,
        value: &[Piece],
        here: &Here,
    ) -> Result<(), Fault> {
        match value {
            [] => self.put_attribute(name, prefix, ""),
            [Piece::Text(text)] => self.put_attribute(name, prefix, text),
            pieces => {
                let text = self.joined(pieces, here)?;
                self.put_attribute(name, prefix, &text)
            }
        }
    }
    fn put_attribute(&mut self, name: Name, prefix: Word, value: &str) -> Result<(), Fault> {
        // One behind other things in an element, or without an element, is left out.
        if !self.builder().is_fresh() {
            return Ok(());
        }
        let space = self.names.parts(name).0;
        let prefix = match space {
            EMPTY => EMPTY,
            XML_SPACE => XML,
            space => self.prefix_for(prefix, space)?,
        };
        let meter = self.meter;
        self.builder().attribute(name, prefix, value, meter)
    }
    /// A prefix for the namespace of an attribute at the element that is open.
    fn prefix_for(&mut self, wanted: Word, space: Word) -> Result<Word, Fault> {
        let meter = self.meter;
        let out = self.builder();
        let item = *out.tree.item(out.open);
        let outer = out.tree.item(item.parent).scope;
        meter.work(out.tree.count_of_spaces(item.scope))?;
        // Those that are declared here have a use already.
        let mut own = Vec::new();
        let mut scope = item.scope;
        while scope != outer && scope != NONE {
            let declared = &out.tree.scopes[scope as usize];
            own.push((declared.prefix, declared.uri));
            scope = declared.outer;
        }
        if wanted != EMPTY && out.tree.uri(item.scope, wanted) == Some(space) {
            return Ok(wanted);
        }
        if let Some((prefix, _)) = own.iter().find(|(p, uri)| *uri == space && *p != EMPTY) {
            return Ok(*prefix);
        }
        // And so have those of the element and of its attributes, wherever they are declared.
        let attributes = out.tree.attributes_so_far(out.open);
        meter.work(attributes.len())?;
        let mut used: QuickSet<Word> = attributes.map(|at| out.tree.item(at).prefix).collect();
        used.extend(own.iter().map(|(prefix, _)| *prefix));
        used.extend([EMPTY, item.prefix]);
        let mut prefix = wanted;
        let mut count = 1;
        while used.contains(&prefix) {
            meter.work(8)?;
            let start = match wanted {
                EMPTY => "ns",
                wanted => self.names.text(wanted),
            };
            let text = format!("{start}_{count}");
            prefix = self.names.word(&text);
            count += 1;
        }
        self.declare(prefix, space)?;
        Ok(prefix)
    }
    fn comment(&mut self, text: &str) -> Result<(), Fault> {
        self.meter.work(text.len() / 8)?;
        let mut out = String::with_capacity(text.len());
        for c in text.chars() {
            if c == '-' && out.ends_with('-') {
                out.push(' ');
            }
            out.push(c);
        }
        if out.ends_with('-') {
            out.push(' ');
        }
        let meter = self.meter;
        self.builder().other(Kind::Comment, 0, &out, meter)
    }
    fn instruction(&mut self, name: Name, text: &str) -> Result<(), Fault> {
        self.meter.work(text.len() / 8)?;
        let text = text
            .trim_start_matches([' ', '\n', '\t', '\r'])
            .replace("?>", "? >");
        let meter = self.meter;
        self.builder().other(Kind::Instruction, name, &text, meter)
    }
    fn message(&mut self, text: &str, stops: bool) -> Result<(), Fault> {
        match stops {
            true => Err(Fault(format!("the style sheet stops: {text}"))),
            false => {
                self.library.say(text);
                Ok(())
            }
        }
    }
    /// xsl:copy: the node itself, and for an element its namespaces.
    fn copy_one(&mut self, here: Here, sets: &'a [usize], body: &'a [Op]) -> Result<(), Fault> {
        let tree = self.tree(here.node).clone();
        let item = tree.item(here.node.at);
        match item.kind {
            _ if here.node.space > 0 => self.copy_all(here.node)?,
            Kind::Root => self.push(body, here, Then::Nothing),
            Kind::Element => {
                self.start_copy(&tree, here.node.at)?;
                match (sets, body) {
                    ([], []) => self.builder().end(),
                    _ => self.push(body, here, Then::CloseElement),
                }
                for set in sets.iter().rev() {
                    self.set(*set, here)?;
                }
            }
            _ => self.copy_all(here.node)?,
        }
        Ok(())
    }
    /// The start of an element of another tree, with all namespaces that count there.
    fn start_copy(&mut self, tree: &Tree, at: u32) -> Result<(), Fault> {
        let meter = self.meter;
        let item = tree.item(at);
        self.builder().start(item.name, item.prefix, meter)?;
        // One without a namespace must not get that of the elements around it.
        let has_default = tree.uri(item.scope, EMPTY).unwrap_or(EMPTY);
        self.declare(EMPTY, has_default)?;
        if item.scope != NONE {
            for (prefix, uri) in self.spaces(tree, at)? {
                self.declare(prefix, uri)?;
            }
        }
        Ok(())
    }
    /// A copy of a node with all that is in it.
    fn copy_all(&mut self, node: Node) -> Result<(), Fault> {
        let meter = self.meter;
        let tree = self.tree(node).clone();
        if node.space > 0 {
            let (prefix, uri) = self.spaces(&tree, node.at)?[node.space as usize - 1];
            // What the element or an attribute of it has already means what it means.
            let out = self.builder();
            let attributes = out.tree.attributes_so_far(out.open);
            meter.work(attributes.len())?;
            let mut used = attributes.chain([out.open]);
            let is_used = used.any(|at| out.tree.item(at).prefix == prefix);
            return match out.is_fresh() && prefix != EMPTY && !is_used {
                true => self.declare(prefix, uri),
                false => Ok(()),
            };
        }
        if tree.item(node.at).kind == Kind::Attribute {
            let item = tree.item(node.at);
            return self.put_attribute(item.name, item.prefix, tree.text(node.at));
        }
        let (mut at, end) = match tree.item(node.at).kind {
            Kind::Root => (1, tree.end(0)),
            _ => (node.at, tree.end(node.at)),
        };
        let mut open: Vec<u32> = Vec::new();
        while at < end {
            meter.step()?;
            while open.last().is_some_and(|element| at >= tree.end(*element)) {
                self.builder().end();
                open.pop();
            }
            let item = tree.item(at);
            match item.kind {
                Kind::Element if open.is_empty() => {
                    self.start_copy(&tree, at)?;
                    open.push(at);
                }
                Kind::Element => {
                    self.builder().start(item.name, item.prefix, meter)?;
                    let outer = tree.item(item.parent).scope;
                    if item.scope != outer {
                        let mut new = Vec::new();
                        let mut scope = item.scope;
                        while scope != outer && scope != NONE {
                            let declared = &tree.scopes[scope as usize];
                            new.push((declared.prefix, declared.uri));
                            scope = declared.outer;
                        }
                        for (prefix, uri) in new.into_iter().rev() {
                            self.declare(prefix, uri)?;
                        }
                    }
                    open.push(at);
                }
                Kind::Attribute => {
                    self.builder()
                        .new_attribute(item.name, item.prefix, tree.text(at));
                }
                Kind::Text => self.builder().text(tree.text(at), item.is_raw, meter)?,
                kind => self
                    .builder()
                    .other(kind, item.name, tree.text(at), meter)?,
            }
            at += 1;
        }
        while open.pop().is_some() {
            self.builder().end();
        }
        Ok(())
    }

    // Order and numbers.

    fn sorted(
        &mut self,
        nodes: Rc<Vec<Node>>,
        sorts: &[SortKey],
        here: &Here,
    ) -> Result<Rc<Vec<Node>>, Fault> {
        if sorts.is_empty() || nodes.len() < 2 {
            return Ok(nodes);
        }
        enum Keys {
            Numbers(Vec<f64>),
            Texts(Vec<(Rc<str>, String)>, bool, bool),
        }
        let mut all = Vec::new();
        let mut size = 0;
        for sort in sorts {
            let is_down = match &*self.joined(&sort.order, here)? {
                "" | "ascending" => false,
                "descending" => true,
                _ => return Err(Fault::new("the order of xsl:sort is wrong")),
            };
            let case = self.joined(&sort.case, here)?;
            let is_number = match &*self.joined(&sort.data, here)? {
                "" | "text" => false,
                "number" => true,
                other if other.contains(':') => false,
                _ => return Err(Fault::new("the data-type of xsl:sort is wrong")),
            };
            let place = |at: usize, node: Node| Here {
                node,
                position: at + 1,
                size: nodes.len(),
                current: node,
            };
            let keys = if is_number {
                let mut keys = Vec::with_capacity(nodes.len());
                for (at, node) in nodes.iter().enumerate() {
                    keys.push(self.number(&sort.select, &place(at, *node))?);
                }
                Keys::Numbers(keys)
            } else {
                let mut keys = Vec::with_capacity(nodes.len());
                let has_case = !case.is_empty();
                for (at, node) in nodes.iter().enumerate() {
                    let text = self.text(&sort.select, &place(at, *node))?;
                    self.meter.work(usize::from(has_case) * text.len() / 8)?;
                    let small = if has_case {
                        text.to_lowercase()
                    } else {
                        String::new()
                    };
                    self.meter.take(text.len() + small.len() + 40)?;
                    size += text.len() + small.len() + 40;
                    keys.push((text, small));
                }
                Keys::Texts(keys, has_case, case == "lower-first")
            };
            all.push((keys, is_down));
        }
        let meter = self.meter;
        let shared = |one: &str, other: &str| meter.work(one.len().min(other.len()) / 64);
        let order: Vec<usize> = (0..nodes.len()).collect();
        let order = merge(order, 1, |one, other| {
            for (keys, is_down) in &all {
                meter.step()?;
                let by = match keys {
                    Keys::Numbers(keys) => {
                        let (one, other) = (keys[*one], keys[*other]);
                        // What is no number comes first.
                        let by = other.is_nan().cmp(&one.is_nan());
                        by.then(one.partial_cmp(&other).unwrap_or(std::cmp::Ordering::Equal))
                    }
                    Keys::Texts(keys, false, _) => {
                        shared(&keys[*one].0, &keys[*other].0)?;
                        keys[*one].0.cmp(&keys[*other].0)
                    }
                    Keys::Texts(keys, _, is_small_first) => {
                        let (one, other) = (&keys[*one], &keys[*other]);
                        shared(&one.0, &other.0)?;
                        shared(&one.1, &other.1)?;
                        let by_case = one.0.cmp(&other.0);
                        let by_case = if *is_small_first {
                            by_case.reverse()
                        } else {
                            by_case
                        };
                        one.1.cmp(&other.1).then(by_case)
                    }
                };
                let by = if *is_down { by.reverse() } else { by };
                if by.is_ne() {
                    return Ok(by.is_gt());
                }
            }
            Ok(false)
        })?;
        self.meter.give(size);
        Ok(Rc::new(order.into_iter().map(|at| nodes[at]).collect()))
    }
    fn numbered(&mut self, own: &Numbering, here: Here) -> Result<String, Fault> {
        let format = self.joined(&own.format, &here)?;
        let separator = self.joined(&own.separator, &here)?;
        let size = number_of(&self.joined(&own.size, &here)?);
        let has_group = !separator.is_empty() && size >= 1.0 && size < 1000.0;
        let group = has_group.then_some((&*separator, size as usize));
        let numbers = match &own.value {
            Some(value) => vec![round(self.number(value, &here)?)],
            None => self.places(own, here.node)?,
        };
        // Each number can have 1000 digits, a mark between any two of them, and one of the format.
        let marks = group.map_or(0, |(mark, size)| mark.len() * (1000 / size));
        self.room(numbers.len() * (format.len() + marks))?;
        self.meter.work((1 + numbers.len()) * format.len() / 4)?;
        Ok(match numbers.is_empty() {
            true => String::new(),
            false => number::list(&numbers, &format, group),
        })
    }
    /// Whether xsl:number counts a node: by its pattern, or as one like the node itself.
    fn counts(&mut self, own: &Numbering, node: Node, like: Node) -> Result<bool, Fault> {
        match &own.count {
            Some(count) => self.matches(count, node),
            None => {
                self.meter.step()?;
                let (item, other) = (self.tree(node).item(node.at), self.tree(like).item(like.at));
                Ok(item.kind == other.kind && item.name == other.name)
            }
        }
    }
    fn places(&mut self, own: &Numbering, node: Node) -> Result<Vec<f64>, Fault> {
        let node = Node { space: 0, ..node };
        let tree = self.tree(node).clone();
        let like = match own.count {
            Some(_) => 0,
            None => tree.item(node.at).name,
        };
        // A tree that goes with a variable can leave its number to another one.
        let is_steady = own.is_steady
            && node.tree & KEPT != 0
            && matches!(tree.item(node.at).kind, Kind::Element);
        let known_as = |parent: u32| (std::ptr::from_ref(own) as usize, like, node.beside(parent));
        if own.level == Level::Any {
            let known = self
                .counted
                .get(&known_as(0))
                .copied()
                .filter(|_| is_steady);
            // Backward from the node, over what is before it and around it.
            let mut count = 0.0;
            let mut at = node.at;
            loop {
                self.meter.step()?;
                let here = node.beside(at);
                let kind = tree.item(at).kind;
                if kind != Kind::Attribute || at == node.at {
                    if let Some(from) = own.from.as_ref().filter(|_| at != node.at) {
                        if self.matches(from, here)? {
                            break;
                        }
                    }
                    if let Some((_, known)) = known.filter(|(known, _)| *known == here) {
                        count += known;
                        break;
                    }
                    if self.counts(own, here, node)? {
                        count += 1.0;
                    }
                }
                if at == 0 {
                    break;
                }
                at -= 1;
            }
            if is_steady {
                self.counted.insert(known_as(0), (node, count));
            }
            return Ok(vec![count]);
        }
        let mut found = Vec::new();
        let mut next = Some(node);
        while let Some(here) = next {
            if let Some(from) = own.from.as_ref().filter(|_| here != node) {
                if self.matches(from, here)? {
                    break;
                }
            }
            if self.counts(own, here, node)? {
                found.push(here);
                if own.level == Level::Single {
                    break;
                }
            }
            next = parent(&tree, here);
        }
        let mut numbers = Vec::new();
        for here in found.into_iter().rev() {
            let mut count = 1.0;
            let parent = tree.item(here.at).parent;
            let known = self
                .counted
                .get(&known_as(parent))
                .copied()
                .filter(|_| is_steady);
            let mut before = tree.item(here.at).before;
            while before != NONE {
                if let Some((_, known)) = known.filter(|(known, _)| known.at == before) {
                    count += known;
                    break;
                }
                if self.counts(own, here.beside(before), node)? {
                    count += 1.0;
                }
                before = tree.item(before).before;
            }
            if is_steady {
                self.meter.take(size_of::<(usize, Node, Node, f64)>())?;
                self.counted.insert(known_as(parent), (here, count));
            }
            numbers.push(count);
        }
        Ok(numbers)
    }

    // What the functions of XSLT need.

    /// A name in a text that a function has got.
    pub fn name_at(&self, text: &str, place: Place) -> Result<Name, Fault> {
        let known = split(text).and_then(|(prefix, local)| {
            let local = self.names.known_word(local)?;
            let space = match prefix {
                "" => EMPTY,
                _ => {
                    let tree = &self.sheet.modules.get(place.module as usize)?.tree;
                    let scope = tree.item(place.at).scope;
                    tree.uri(scope, self.names.known_word(prefix)?)?
                }
            };
            self.names.known_name(space, local)
        });
        known.ok_or_else(|| Fault(format!("nothing here has the name \"{text}\"")))
    }
    fn space_at(&self, prefix: &str, place: Place) -> &str {
        let word = self.names.known_word(prefix);
        let tree = self
            .sheet
            .modules
            .get(place.module as usize)
            .map(|own| &own.tree);
        let uri = word
            .zip(tree)
            .and_then(|(word, tree)| tree.uri(tree.item(place.at).scope, word));
        uri.map_or("", |uri| self.names.text(uri))
    }
    pub fn property(&self, text: &str, place: Place) -> Value {
        let (prefix, local) = split(text).unwrap_or(("", text));
        if prefix.is_empty() || self.space_at(prefix, place) != XSLT {
            return Value::Text("".into());
        }
        match local {
            // It is equal to the number 1, and shows as people write it.
            "version" => Value::Text("1.0".into()),
            "vendor" => Value::Text("Wonderland".into()),
            "vendor-url" => Value::Text("https://github.com/ryanbreen/wonderland".into()),
            _ => Value::Text("".into()),
        }
    }
    pub fn is_available(&self, function: Function, text: &str, place: Place) -> bool {
        const ELEMENTS: [&str; 18] = [
            "apply-imports",
            "apply-templates",
            "attribute",
            "call-template",
            "choose",
            "comment",
            "copy",
            "copy-of",
            "element",
            "fallback",
            "for-each",
            "if",
            "message",
            "number",
            "processing-instruction",
            "text",
            "value-of",
            "variable",
        ];
        let Some((prefix, local)) = split(text) else {
            return false;
        };
        let space = self.space_at(prefix, place);
        match function {
            Function::ElementAvailable => space == XSLT && ELEMENTS.contains(&local),
            _ if prefix.is_empty() => Function::of("", local).is_some(),
            _ => !space.is_empty() && Function::of(space, local).is_some(),
        }
    }
    pub fn by_key(
        &mut self,
        words: &[Expr],
        place: Place,
        here: &Here,
    ) -> Result<Rc<Vec<Node>>, Fault> {
        let text = self.text(&words[0], here)?;
        let name = self.name_at(&text, place)?;
        let value = self.value(&words[1], here)?;
        let index = self.index(name, here.node.tree, &text)?;
        let Value::Nodes(nodes) = value else {
            let text = self.as_text(&value)?;
            self.meter.work(text.len() / 16)?;
            return Ok(index.get(&*text).cloned().unwrap_or_default());
        };
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for node in nodes.iter() {
            let text = self.text_at(*node)?;
            self.meter.work(1 + text.len() / 16)?;
            if seen.insert(text) {
                out.extend(index.get(text).into_iter().flat_map(|found| found.iter()));
            }
        }
        self.in_order(&mut out)?;
        Ok(Rc::new(out))
    }
    /// The nodes of a tree by the values of a key.
    fn index(&mut self, name: Name, tree: u32, shown: &str) -> Result<Index, Fault> {
        match self.keys.get(&(name, tree)) {
            Some(Some(index)) => return Ok(index.clone()),
            Some(None) => return Err(Fault(format!("the key \"{shown}\" needs itself"))),
            None => (),
        }
        self.keys.insert((name, tree), None);
        let sheet = self.sheet;
        let mut out: HashMap<Rc<str>, Vec<Node>> = HashMap::new();
        let mut is_known = false;
        let whole = self.tree(Node::new(tree, 0)).clone();
        let mut size = 0;
        for key in sheet.keys.iter().filter(|key| key.name == name) {
            is_known = true;
            for at in 0..whole.items.len() as u32 {
                let node = Node::new(tree, at);
                if !self.matches(&key.pattern, node)? {
                    continue;
                }
                let value = self.value(&key.value, &Here::at(node))?;
                let count = match &value {
                    Value::Nodes(nodes) => nodes.len(),
                    _ => 1,
                };
                for at in 0..count {
                    let text = match &value {
                        Value::Nodes(nodes) => self.copied(nodes[at])?,
                        value => self.as_text(value)?,
                    };
                    let own = text.len() + 64;
                    self.meter.take(own)?;
                    self.meter.work(1 + text.len() / 16)?;
                    size += own;
                    let list = out.entry(text).or_default();
                    if list.last() != Some(&node) {
                        list.push(node);
                    }
                }
            }
        }
        if !is_known {
            return Err(Fault(format!("there is no xsl:key \"{shown}\"")));
        }
        let mut index = HashMap::with_capacity(out.len());
        for (text, mut nodes) in out {
            self.in_order(&mut nodes)?;
            index.insert(text, Rc::new(nodes));
        }
        let index: Index = Rc::new(index);
        if tree & KEPT != 0 {
            self.keys.insert((name, tree), Some(index.clone()));
        } else {
            // The tree of a variable goes, and another one can take its number.
            self.keys.remove(&(name, tree));
            self.meter.give(size);
        }
        Ok(index)
    }
    pub fn documents_of(
        &mut self,
        words: &[Expr],
        place: Place,
        here: &Here,
    ) -> Result<Vec<Node>, Fault> {
        let value = self.value(&words[0], here)?;
        let base = match words.get(1) {
            Some(word) => match self.nodes(word, here)?.first() {
                Some(node) => Some(self.origin(*node)),
                None => return Ok(Vec::new()),
            },
            None => None,
        };
        let mut out = Vec::new();
        let mut found = |tree: Option<u32>| out.extend(tree.map(|tree| Node::new(tree, 0)));
        match &value {
            Value::Nodes(nodes) => {
                for node in nodes.iter() {
                    self.meter.work(self.modules.len() + 1)?;
                    let base = base.clone().unwrap_or_else(|| self.origin(*node));
                    let address = self.copied(*node)?;
                    found(self.document(&address, &base)?);
                }
            }
            value => {
                let base = base.unwrap_or(Origin::Module(place.module));
                let address = self.as_text(value)?;
                found(self.document(&address, &base)?);
            }
        }
        self.in_order(&mut out)?;
        Ok(out)
    }
    /// Where a node comes from.
    fn origin(&self, node: Node) -> Origin {
        let module = self.modules.iter().position(|own| *own == Some(node.tree));
        match module {
            Some(module) => Origin::Module(module as u32),
            None => Origin::Tree(node.tree),
        }
    }
    fn document(&mut self, address: &str, base: &Origin) -> Result<Option<u32>, Fault> {
        let sheet = self.sheet;
        let address = address.split('#').next().unwrap_or("");
        let from = match base {
            Origin::Module(at) => match sheet.modules.get(*at as usize) {
                Some(own) => own.tree.from.clone(),
                None => "".into(),
            },
            Origin::Tree(tree) => self.tree(Node::new(*tree, 0)).from.clone(),
        };
        if address.is_empty() {
            return Ok(Some(match base {
                Origin::Tree(tree) => *tree,
                Origin::Module(at) => match self.modules.get(*at as usize) {
                    Some(Some(tree)) => *tree,
                    Some(None) => {
                        let tree = &sheet.modules[*at as usize].tree;
                        let names = &sheet.names;
                        let own = adopt(
                            tree,
                            Some(names),
                            &mut self.names,
                            &sheet.stripping,
                            self.meter,
                        )?;
                        let number = self.hold(own);
                        self.modules[*at as usize] = Some(number);
                        number
                    }
                    None => return Ok(None),
                },
            }));
        }
        let key = format!("{from}\n{address}");
        if let Some(known) = self.documents.get(&key) {
            return Ok(*known);
        }
        let mut found = None;
        if let Some((bytes, name)) = self.library.read(address, &from) {
            // The same file by another way is the same document.
            let own = self
                .kept
                .iter()
                .position(|tree| !name.is_empty() && *tree.from == *name);
            found = match own {
                Some(at) => Some(KEPT | at as u32),
                None => {
                    let mut names = Names::new();
                    let (tree, _) = xml::read(&bytes, &mut names, self.meter, None, &name)
                        .map_err(|fault| Fault(format!("{name}: {fault}")))?;
                    let stripping = &sheet.stripping;
                    let tree = adopt(&tree, Some(&names), &mut self.names, stripping, self.meter)?;
                    Some(self.hold(tree))
                }
            };
        }
        self.meter.take(key.len() + 64)?;
        self.documents.insert(key, found);
        Ok(found)
    }
    fn hold(&mut self, tree: Tree) -> u32 {
        self.kept.push(tree.into());
        KEPT | (self.kept.len() as u32 - 1)
    }
}
#[derive(Clone)]
enum Origin {
    Module(u32),
    Tree(u32),
}
