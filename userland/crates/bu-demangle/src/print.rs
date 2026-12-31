//! The text of a decoded C++ name.
//!
//! The type of a pointer to a function goes around what is declared, so a type is made of
//! what goes before the name and what goes behind it (`Declared`).
use crate::cxx::{Cv, Head, Id, Init, Node, Reference, Symbol, Throws, Value};

/// A short name can describe a very long one, because each part can be used many times.
const MOST: usize = 1 << 20;

pub struct Printer<'a, 'n> {
    nodes: &'n [Node<'a>],
    out: Vec<u8>,
    /// How many more bytes and nodes the text can have.
    left: usize,
    depth: usize,
    verbose: bool,
    params: bool,
    /// The templates whose arguments the parameters stand for, each with the one around it.
    templates: Vec<(Id, Option<usize>)>,
    template: Option<usize>,
    /// Which argument of a pack an expansion is at.
    at: Option<usize>,
    /// In the parameters of a lambda: the names of its own template parameters.
    lambda: Option<Vec<String>>,
    /// The last list ended in packs without a part.
    cut: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Plain,
    Function,
    Array,
}
struct Declared {
    left: Vec<u8>,
    right: Vec<u8>,
    shape: Shape,
    /// Whether `left` ends in parentheses that `right` closes.
    open: bool,
    reference: Option<Reference>,
}
impl Declared {
    fn plain(left: Vec<u8>) -> Self {
        Self {
            left,
            right: vec![],
            shape: Shape::Plain,
            open: false,
            reference: None,
        }
    }
    /// The space before the parentheses, or before a name.
    fn space(&mut self) {
        if !(self.open && self.left.ends_with(b"*")) {
            self.left.push(b' ')
        }
    }
    fn append(&mut self, word: &[u8]) {
        self.reference = None;
        let qualifier = [&b" const"[..], b" volatile", b" restrict"].contains(&word);
        // An argument can be constant already.
        if qualifier && self.left.ends_with(word) {
            return;
        }
        if self.shape == Shape::Array && qualifier || self.shape == Shape::Plain {
            self.left.extend(word);
            return;
        }
        if self.shape == Shape::Array {
            self.left.push(b' ')
        } else {
            self.space()
        }
        self.left.push(b'(');
        self.left.extend(word);
        self.right.insert(0, b')');
        self.shape = Shape::Plain;
        self.open = true;
    }
    fn whole(mut self) -> Vec<u8> {
        if self.shape == Shape::Function {
            self.space()
        }
        self.left.extend(self.right);
        self.left
    }
}

pub fn print(symbol: &Symbol, verbose: bool, params: bool, depth: usize) -> Option<Vec<u8>> {
    let mut p = Printer {
        nodes: &symbol.nodes,
        out: Vec::with_capacity(4 * symbol.nodes.len()),
        left: MOST,
        depth,
        verbose,
        // Only the symbol's own parameters can be left out.
        params: params || !matches!(symbol.nodes[symbol.root], Node::Function { .. }),
        templates: vec![],
        template: None,
        at: None,
        lambda: None,
        cut: false,
    };
    p.node(symbol.root)?;
    for mark in symbol.clones.iter().filter(|_| params) {
        p.put(b" [clone ")?;
        p.put(mark)?;
        p.put(b"]")?;
    }
    Some(p.out)
}

impl<'n> Printer<'_, 'n> {
    fn spend(&mut self, n: usize) -> Option<()> {
        self.left = self.left.checked_sub(n)?;
        Some(())
    }
    fn put(&mut self, text: &[u8]) -> Option<()> {
        self.spend(text.len())?;
        self.out.extend(text);
        Some(())
    }
    fn number(&mut self, n: usize) -> Option<()> {
        self.put(n.to_string().as_bytes())
    }
    /// The text that `print` writes, apart from the rest.
    fn aside(&mut self, print: impl FnOnce(&mut Self) -> Option<()>) -> Option<Vec<u8>> {
        let before = std::mem::take(&mut self.out);
        print(self)?;
        Some(std::mem::replace(&mut self.out, before))
    }

    // Template parameters.

    /// What a parameter stands for, and the template around the one that has it.
    fn argument(&self, n: usize) -> Option<(Id, Option<usize>)> {
        let (template, around) = self.templates[self.template?];
        let Node::Template(_, args) = &self.nodes[template] else {
            return None;
        };
        let id = *args.get(n)?;
        match (&self.nodes[id], self.at) {
            (Node::Special(" requires ", _), _) => None,
            (Node::Pack(all), Some(at)) => Some((*all.get(at)?, around)),
            _ => Some((id, around)),
        }
    }
    fn within<T>(&mut self, n: usize, print: impl FnOnce(&mut Self, Id) -> Option<T>) -> Option<T> {
        let (id, around) = self.argument(n)?;
        let template = std::mem::replace(&mut self.template, around);
        let at = self.at.take();
        let lambda = self.lambda.take();
        let out = print(self, id)?;
        (self.template, self.at, self.lambda) = (template, at, lambda);
        Some(out)
    }
    /// The template whose arguments the types of a function name.
    fn own_template(&self, name: Id) -> Option<Id> {
        match &self.nodes[name] {
            Node::Template(..) => Some(name),
            Node::Tagged(inner, _) | Node::Friend(inner) | Node::Attached(inner, _) => {
                self.own_template(*inner)
            }
            Node::Local(function, inner) | Node::DefaultArgument(function, _, inner) => self
                .own_template(*inner)
                .or_else(|| match &self.nodes[*function] {
                    Node::Function { name, .. } => self.own_template(*name),
                    _ => None,
                }),
            _ => None,
        }
    }
    /// How many arguments the first pack in a pattern has.
    fn pack(&mut self, id: Id) -> Option<Option<usize>> {
        self.spend(1)?;
        let mut parts = vec![];
        match &self.nodes[id] {
            Node::Param(n) => {
                if self.lambda.is_some() {
                    return Some(None);
                }
                let (template, _) = self.templates[self.template?];
                let Node::Template(_, args) = &self.nodes[template] else {
                    return None;
                };
                return Some(match &self.nodes[*args.get(*n)?] {
                    Node::Pack(all) => Some(all.len()),
                    _ => None,
                });
            }
            Node::Function { name, params, .. } => {
                parts.push(*name);
                parts.extend(params)
            }
            Node::Signature {
                result,
                params,
                throws,
                ..
            } => {
                parts.push(*result);
                parts.extend(params);
                if let Throws::If(when) = throws {
                    parts.push(*when)
                }
            }
            Node::Template(name, args) => {
                parts.push(*name);
                parts.extend(args)
            }
            Node::Scope(a, b)
            | Node::Vendor(a, b)
            | Node::Member(a, b)
            | Node::Binary(_, a, b)
            | Node::ConvertOne(a, b)
            | Node::Cast(_, a, b)
            | Node::Field(a, b)
            | Node::Index(a, b) => parts.extend([*a, *b]),
            Node::Tagged(a, _)
            | Node::Conversion(a)
            | Node::Qualified(a, _)
            | Node::Pointer(a)
            | Node::Referred(a, _)
            | Node::Behind(a, _)
            | Node::Vector(_, a)
            | Node::Decltype(a)
            | Node::Global(a)
            | Node::Prefix(_, a)
            | Node::Suffix(_, a)
            | Node::Noexcept(a)
            | Node::Literal(a, ..) => parts.push(*a),
            Node::Array(size, of) => {
                parts.extend(size);
                parts.push(*of)
            }
            Node::Choice(a, b, c) => parts.extend([*a, *b, *c]),
            Node::Element(a, b, c) => {
                parts.push(*a);
                parts.extend(b);
                parts.push(*c)
            }
            Node::Call(a, all) | Node::Convert(a, all) => {
                parts.push(*a);
                parts.extend(all)
            }
            Node::VendorCall(_, all) | Node::Pack(all) => parts.extend(all),
            Node::Braces(of, all) => {
                parts.extend(of);
                parts.extend(all)
            }
            Node::New {
                place, kind, init, ..
            } => {
                parts.extend(place);
                parts.push(*kind);
                if let Init::Call(all) | Init::Braces(all) = init {
                    parts.extend(all)
                }
            }
            _ => (),
        }
        self.depth = self.depth.checked_sub(1)?;
        for part in parts {
            let found = self.pack(part)?;
            if found.is_some() {
                self.depth += 1;
                return Some(found);
            }
        }
        self.depth += 1;
        Some(None)
    }

    // Lists.

    /// The commas after the last part with a text are left out.
    fn list(&mut self, ids: &[Id]) -> Option<()> {
        self.commas(ids.len(), |p, i| p.node(ids[i]))
    }
    fn commas(
        &mut self,
        many: usize,
        mut print: impl FnMut(&mut Self, usize) -> Option<()>,
    ) -> Option<()> {
        let mut end = self.out.len();
        let mut cut = false;
        for i in 0..many {
            if i > 0 {
                self.put(b", ")?;
            }
            let start = self.out.len();
            self.spend(1)?;
            self.cut = false;
            print(self, i)?;
            if self.out.len() > start {
                end = self.out.len();
                cut = self.cut
            }
        }
        self.cut = cut || self.out.len() > end;
        self.out.truncate(end);
        Some(())
    }
    fn expansion(&mut self, pattern: Id) -> Option<()> {
        let Some(many) = self.pack(pattern)? else {
            self.operand(pattern)?;
            return self.put(b"...");
        };
        let before = self.at;
        self.commas(many, |p, i| {
            p.at = Some(i);
            p.node(pattern)
        })?;
        self.at = before;
        Some(())
    }

    // Every node.

    fn node(&mut self, id: Id) -> Option<()> {
        self.depth = self.depth.checked_sub(1)?;
        self.spend(1)?;
        self.node_here(id)?;
        self.depth += 1;
        Some(())
    }
    fn node_here(&mut self, id: Id) -> Option<()> {
        let nodes = self.nodes;
        match &nodes[id] {
            Node::Function { .. } => self.function(id, true),
            Node::Builtin(name, _) => self.put(name.as_bytes()),
            Node::Param(_)
            | Node::Qualified(..)
            | Node::Pointer(_)
            | Node::Referred(..)
            | Node::Member(..)
            | Node::Behind(..)
            | Node::Vendor(..)
            | Node::Vector(..)
            | Node::Array(..)
            | Node::Signature { .. } => {
                let whole = self.declared(id)?.whole();
                self.out.extend(whole);
                Some(())
            }
            Node::Decltype(value) => {
                self.put(b"decltype (")?;
                self.node(*value)?;
                self.put(b")")
            }
            Node::Pack(all) => self.list(all),
            Node::Expansion(pattern) => self.expansion(*pattern),
            Node::Number(n) => self.number(*n),
            Node::Literal(ty, negative, value) => self.literal(*ty, *negative, value),
            Node::Argument(0) => self.put(b"this"),
            Node::Argument(n) => self.put(format!("{{parm#{n}}}").as_bytes()),
            Node::Global(name) => {
                self.put(b"::")?;
                self.node(*name)
            }
            Node::Prefix(text, value) => {
                self.put(text.as_bytes())?;
                // The address of a member is not one of its results.
                if let ("&", Node::Function { name, cv, .. }) = (*text, &nodes[*value]) {
                    if *cv == Cv::default() && matches!(nodes[*name], Node::Scope(..)) {
                        return self.node(*name);
                    }
                }
                self.operand(*value)
            }
            Node::Suffix(text, value) => {
                self.operand(*value)?;
                self.put(text.as_bytes())
            }
            Node::Binary(text, a, b) => {
                // This one could be read as the end of the arguments.
                let around = *text == ">";
                if around {
                    self.put(b"(")?;
                }
                self.operand(*a)?;
                self.put(text.as_bytes())?;
                self.operand(*b)?;
                if around {
                    self.put(b")")?;
                }
                Some(())
            }
            Node::Choice(test, yes, no) => {
                self.operand(*test)?;
                self.put(b"?")?;
                self.operand(*yes)?;
                self.put(b" : ")?;
                self.operand(*no)
            }
            Node::Index(array, at) => {
                self.operand(*array)?;
                self.put(b"[")?;
                self.node(*at)?;
                self.put(b"]")
            }
            Node::Call(callee, args) => {
                match &nodes[*callee] {
                    Node::Function { name, .. } => self.operand(*name)?,
                    Node::VendorOperator(_) => self.node(*callee)?,
                    _ => self.operand(*callee)?,
                }
                self.arguments(args)
            }
            Node::VendorCall(name, args) => {
                self.put(name)?;
                self.arguments(args)
            }
            Node::Convert(ty, args) => {
                self.put(b"(")?;
                self.node(*ty)?;
                self.put(b")")?;
                self.arguments(args)
            }
            Node::ConvertOne(ty, value) => {
                self.put(b"(")?;
                self.node(*ty)?;
                self.put(b")")?;
                self.operand(*value)
            }
            Node::Cast(word, ty, value) => {
                self.put(word.as_bytes())?;
                self.put(b"<")?;
                self.node(*ty)?;
                self.close()?;
                self.put(b"(")?;
                self.node(*value)?;
                self.put(b")")
            }
            Node::Braces(ty, values) => {
                if let Some(ty) = ty {
                    self.node(*ty)?
                }
                self.put(b"{")?;
                self.list(values)?;
                self.put(b"}")
            }
            Node::Field(name, value) => {
                self.put(b".")?;
                self.node(*name)?;
                self.designated(*value)
            }
            Node::Element(from, to, value) => {
                self.put(b"[")?;
                self.node(*from)?;
                if let Some(to) = to {
                    self.put(b" ... ")?;
                    self.node(*to)?;
                }
                self.put(b"]")?;
                self.designated(*value)
            }
            Node::New {
                global,
                place,
                kind,
                init,
            } => {
                self.put(if *global { b"::new " } else { b"new " })?;
                if !place.is_empty() {
                    self.arguments(place)?;
                    self.put(b" ")?;
                }
                self.node(*kind)?;
                match init {
                    Init::None => Some(()),
                    Init::Call(args) => self.arguments(args),
                    Init::Braces(values) => {
                        self.put(b"{")?;
                        self.list(values)?;
                        self.put(b"}")
                    }
                }
            }
            Node::Noexcept(value) => {
                self.put(b"noexcept(")?;
                self.node(*value)?;
                self.put(b")")
            }
            Node::Count(what) => {
                let many = match &nodes[*what] {
                    Node::Param(_) => self.pack(*what)?.unwrap_or(0),
                    _ => 0,
                };
                self.number(many)
            }
            Node::CountArguments(args) => {
                let mut many = 0usize;
                for arg in args {
                    many += match &nodes[*arg] {
                        Node::Expansion(pattern) => self.pack(*pattern)?.unwrap_or(1),
                        _ => 1,
                    }
                }
                self.number(many)
            }
            Node::Fold {
                operator,
                first,
                last,
            } => {
                self.put(b"(")?;
                if let Some(first) = first {
                    self.operand(*first)?;
                    self.put(operator.as_bytes())?;
                }
                self.put(b"...")?;
                if let Some(last) = last {
                    self.put(operator.as_bytes())?;
                    self.operand(*last)?;
                }
                self.put(b")")
            }
            _ => self.name(id),
        }
    }
    fn arguments(&mut self, args: &[Id]) -> Option<()> {
        self.put(b"(")?;
        self.list(args)?;
        self.put(b")")
    }
    fn designated(&mut self, value: Id) -> Option<()> {
        if matches!(self.nodes[value], Node::Field(..) | Node::Element(..)) {
            return self.node(value);
        }
        self.put(b"=")?;
        self.operand(value)
    }
    /// A part of an expression, in parentheses unless it is a name or a list in braces.
    fn operand(&mut self, id: Id) -> Option<()> {
        let plain = matches!(
            self.nodes[id],
            Node::Word(_)
                | Node::Fixed(_)
                | Node::Standard(_)
                | Node::Scope(..)
                | Node::Global(_)
                | Node::Argument(_)
                | Node::Braces(..)
        );
        if plain {
            return self.node(id);
        }
        self.put(b"(")?;
        self.node(id)?;
        self.put(b")")
    }
    fn literal(&mut self, ty: Id, negative: bool, value: &[u8]) -> Option<()> {
        let kind = match self.nodes[ty] {
            Node::Builtin(_, kind) => kind,
            _ => Value::Cast,
        };
        if value.is_empty() {
            return self.node(ty);
        }
        match (kind, value) {
            (Value::Bool, b"0") if !negative => return self.put(b"false"),
            (Value::Bool, b"1") if !negative => return self.put(b"true"),
            (Value::Suffix(_), _) => (),
            _ => {
                self.put(b"(")?;
                self.node(ty)?;
                self.put(b")")?;
            }
        }
        if negative {
            self.put(b"-")?;
        }
        if kind == Value::Float {
            self.put(b"[")?;
        }
        self.put(value)?;
        match kind {
            Value::Float => self.put(b"]"),
            Value::Suffix(text) => self.put(text.as_bytes()),
            _ => Some(()),
        }
    }
    /// The end of the arguments of a template, which is not to become `>>`.
    fn close(&mut self) -> Option<()> {
        if self.out.ends_with(b">") && !self.cut {
            self.put(b" ")?;
        }
        self.cut = false;
        self.put(b">")
    }

    // Names.

    fn name(&mut self, id: Id) -> Option<()> {
        let nodes = self.nodes;
        match &nodes[id] {
            Node::Word(word) => self.put(word),
            Node::Fixed(word) => self.put(word.as_bytes()),
            Node::Standard(letter) => self.put(match (letter, self.verbose) {
                (b'a', _) => b"std::allocator",
                (b'b', _) => b"std::basic_string",
                (b's', true) => {
                    b"std::basic_string<char, std::char_traits<char>, std::allocator<char> >"
                }
                (b's', false) => b"std::string",
                (b'i', true) => b"std::basic_istream<char, std::char_traits<char> >",
                (b'i', false) => b"std::istream",
                (b'o', true) => b"std::basic_ostream<char, std::char_traits<char> >",
                (b'o', false) => b"std::ostream",
                (_, true) => b"std::basic_iostream<char, std::char_traits<char> >",
                _ => b"std::iostream",
            }),
            Node::Scope(scope, name) => {
                let verbose = self.verbose;
                let mut inner = &nodes[*name];
                while let Node::Tagged(name, _) = inner {
                    inner = &nodes[*name]
                }
                // The constructor of a template goes by the template's name.
                if matches!(inner, Node::Constructor(_) | Node::Destructor(_)) {
                    self.verbose |= matches!(nodes[*scope], Node::Standard(_))
                }
                self.node(*scope)?;
                self.put(b"::")?;
                self.node(*name)?;
                self.verbose = verbose;
                Some(())
            }
            Node::Template(name, args) => {
                self.node(*name)?;
                if self.out.ends_with(b"<") {
                    self.put(b" ")?;
                }
                self.put(b"<")?;
                let args = match args.split_last() {
                    Some((last, rest))
                        if matches!(nodes[*last], Node::Special(" requires ", _)) =>
                    {
                        rest
                    }
                    _ => args,
                };
                self.list(args)?;
                self.close()
            }
            Node::Tagged(name, tag) => {
                self.node(*name)?;
                self.put(b"[abi:")?;
                self.put(tag)?;
                self.put(b"]")
            }
            Node::Constructor(base) => self.base(*base),
            Node::Destructor(base) => {
                self.put(b"~")?;
                self.base(*base)
            }
            Node::Operator(text) => {
                self.put(b"operator")?;
                self.put(text.as_bytes())
            }
            Node::LiteralOperator(word) => {
                self.put(b"operator\"\" ")?;
                self.put(word)
            }
            Node::VendorOperator(word) => {
                self.put(b"operator ")?;
                self.put(word)
            }
            Node::Conversion(ty) => {
                self.put(b"operator ")?;
                self.node(*ty)
            }
            Node::Lambda {
                heads,
                params,
                number,
            } => self.lambda(heads, params, *number),
            Node::Unnamed(n) => self.put(format!("{{unnamed type#{n}}}").as_bytes()),
            Node::Binding(words) => {
                self.put(b"[")?;
                self.list(words)?;
                self.put(b"]")
            }
            Node::Friend(name) => {
                self.node(*name)?;
                self.put(b"[friend]")
            }
            Node::Attached(name, module) => {
                self.node(*name)?;
                self.put(b"@")?;
                self.node(*module)
            }
            Node::Module(before, part, word) => {
                if let Some(before) = before {
                    self.node(*before)?;
                }
                if *part {
                    self.put(b":")?;
                } else if before.is_some() {
                    self.put(b".")?;
                }
                self.put(word)
            }
            Node::Local(function, inner) => {
                self.around(*function)?;
                self.put(b"::")?;
                self.node(*inner)
            }
            Node::DefaultArgument(function, number, inner) => {
                self.around(*function)?;
                self.put(format!("::{{default arg#{}}}::", number + 1).as_bytes())?;
                self.node(*inner)
            }
            Node::Special(text, of) => {
                self.put(text.as_bytes())?;
                self.node(*of)
            }
            Node::Construction(whole, part) => {
                self.put(b"construction vtable for ")?;
                self.node(*part)?;
                self.put(b"-in-")?;
                self.node(*whole)
            }
            Node::Temporary(name, number) => {
                self.put(format!("reference temporary #{number} for ").as_bytes())?;
                self.node(*name)
            }
            _ => None,
        }
    }
    /// The function that something is declared in, without the type of its result.
    fn around(&mut self, id: Id) -> Option<()> {
        if matches!(self.nodes[id], Node::Function { .. }) {
            self.function(id, false)
        } else {
            self.node(id)
        }
    }
    /// The name of a constructor.
    fn base(&mut self, id: Id) -> Option<()> {
        let Node::Standard(letter) = &self.nodes[id] else {
            return self.node(id);
        };
        self.put(match letter {
            b'a' => b"allocator",
            b'b' | b's' if self.verbose || *letter == b'b' => b"basic_string",
            b's' => b"string",
            b'i' if self.verbose => b"basic_istream",
            b'i' => b"istream",
            b'o' if self.verbose => b"basic_ostream",
            b'o' => b"ostream",
            _ if self.verbose => b"basic_iostream",
            _ => b"iostream",
        })
    }
    fn lambda(
        &mut self,
        heads: &[(Head, bool, Vec<Head>)],
        params: &[Id],
        number: usize,
    ) -> Option<()> {
        self.put(b"{lambda")?;
        let mut names = vec![];
        if !heads.is_empty() {
            let mut counts = [0usize; 3];
            for (head, ..) in heads {
                let (kind, letters) = match head {
                    Head::Type => (0, "$T"),
                    Head::Value(_) => (1, "$N"),
                    Head::Template => (2, "$TT"),
                };
                names.push(format!("{letters}{}", counts[kind]));
                counts[kind] += 1;
            }
        }
        let before = self.lambda.replace(names.clone());
        if !heads.is_empty() {
            self.put(b"<")?;
            self.commas(heads.len(), |p, i| {
                let (head, pack, inner) = &heads[i];
                match head {
                    Head::Type => p.put(b"typename")?,
                    Head::Value(ty) => p.node(*ty)?,
                    Head::Template => {
                        p.put(b"template<")?;
                        p.commas(inner.len(), |p, i| match inner[i] {
                            Head::Value(ty) => p.node(ty),
                            _ => p.put(b"typename"),
                        })?;
                        p.put(b"> class")?;
                    }
                }
                p.put(if *pack { b"... " } else { b" " })?;
                p.put(names[i].as_bytes())
            })?;
            self.put(b">")?;
        }
        self.arguments(params)?;
        self.lambda = before;
        self.put(format!("#{number}}}").as_bytes())
    }
    fn function(&mut self, id: Id, with_result: bool) -> Option<()> {
        let nodes = self.nodes;
        let Node::Function {
            name,
            result,
            params,
            cv,
            reference,
            object,
            requires,
        } = &nodes[id]
        else {
            return None;
        };
        let around = self.template;
        let own = self.own_template(*name);
        if let Some(own) = own {
            self.templates.push((own, around));
            self.template = Some(self.templates.len() - 1);
        }
        if !self.params {
            self.params = true;
            self.node(*name)?;
            self.template = around;
            return Some(());
        }
        let mut behind = vec![];
        if let Some(result) = result.filter(|_| with_result) {
            let mut declared = self.declared(result)?;
            if declared.shape == Shape::Function {
                declared = Declared::plain(declared.whole())
            }
            if !(declared.open && declared.left.ends_with(b"&")) {
                declared.space()
            }
            self.out.extend(declared.left);
            behind = declared.right;
        }
        self.node(*name)?;
        self.put(b"(")?;
        if *object {
            self.put(b"this ")?;
        }
        self.list(params)?;
        self.put(b")")?;
        self.qualifiers(*cv)?;
        self.ampersand(*reference)?;
        self.out.extend(behind);
        let in_arguments = own.and_then(|own| match &nodes[own] {
            Node::Template(_, args) => match nodes[*args.last()?] {
                Node::Special(" requires ", value) => Some(value),
                _ => None,
            },
            _ => None,
        });
        for value in in_arguments.iter().chain(requires) {
            self.put(b" requires ")?;
            self.node(*value)?;
        }
        self.template = around;
        Some(())
    }
    fn qualifiers(&mut self, cv: Cv) -> Option<()> {
        for (given, word) in [
            (cv.constant, " const"),
            (cv.volatile, " volatile"),
            (cv.restrict, " restrict"),
        ] {
            if given {
                self.put(word.as_bytes())?;
            }
        }
        Some(())
    }
    fn ampersand(&mut self, reference: Option<Reference>) -> Option<()> {
        self.put(match reference {
            None => b"",
            Some(Reference::Left) => b" &",
            Some(Reference::Right) => b" &&",
        })
    }

    // Types.

    fn declared(&mut self, id: Id) -> Option<Declared> {
        self.depth = self.depth.checked_sub(1)?;
        self.spend(1)?;
        let out = self.declared_here(id)?;
        self.depth += 1;
        Some(out)
    }
    fn declared_here(&mut self, id: Id) -> Option<Declared> {
        let nodes = self.nodes;
        Some(match &nodes[id] {
            Node::Param(n) => {
                if let Some(names) = &self.lambda {
                    let name = match names.get(*n) {
                        Some(name) => name.clone(),
                        None => format!("auto:{}", n - names.len() + 1),
                    };
                    return Some(Declared::plain(name.into_bytes()));
                }
                return self.within(*n, Self::declared);
            }
            Node::Qualified(of, cv) => {
                let mut ty = self.declared(*of)?;
                for (given, word) in [
                    (cv.constant, " const"),
                    (cv.volatile, " volatile"),
                    (cv.restrict, " restrict"),
                ] {
                    if given {
                        ty.append(word.as_bytes())
                    }
                }
                ty
            }
            Node::Pointer(of) => {
                let mut ty = self.declared(*of)?;
                ty.append(b"*");
                ty
            }
            Node::Referred(of, reference) => {
                let mut ty = self.declared(*of)?;
                // A reference to an argument that is one: `&` wins.
                if let (Node::Param(_), Some(first)) = (&nodes[*of], ty.reference) {
                    if first == Reference::Right && *reference == Reference::Left {
                        ty.left.pop();
                        ty.reference = Some(Reference::Left)
                    }
                    return Some(ty);
                }
                ty.append(match reference {
                    Reference::Left => b"&",
                    Reference::Right => b"&&",
                });
                ty.reference = Some(*reference);
                ty
            }
            Node::Member(class, of) => {
                let mut ty = self.declared(*of)?;
                let mut word = self.aside(|p| p.node(*class))?;
                word.extend(b"::*");
                if ty.shape == Shape::Plain {
                    word.insert(0, b' ')
                } else if ty.shape == Shape::Function && ty.open && ty.left.ends_with(b"*") {
                    ty.open = false
                }
                ty.append(&word);
                ty
            }
            Node::Behind(of, word) => {
                let mut ty = self.declared(*of)?;
                ty.append(word.as_bytes());
                ty
            }
            Node::Vendor(name, of) => {
                let mut ty = self.declared(*of)?;
                let mut word = b" ".to_vec();
                word.extend(self.aside(|p| p.node(*name))?);
                ty.append(&word);
                ty
            }
            Node::Vector(size, of) => {
                let mut ty = self.declared(*of)?;
                ty.append(format!(" __vector({size})").as_bytes());
                ty
            }
            Node::Array(size, of) => {
                let mut ty = self.declared(*of)?;
                let size = match size {
                    Some(size) => self.aside(|p| p.node(*size))?,
                    None => vec![],
                };
                let mut right = [b" [".as_slice(), &size, b"]"].concat();
                let more = if ty.shape == Shape::Array {
                    ty.right.strip_prefix(b" ").unwrap_or(&ty.right)
                } else {
                    &ty.right
                };
                self.spend(more.len())?;
                right.extend(more);
                ty.right = right;
                ty.shape = Shape::Array;
                ty.reference = None;
                ty
            }
            Node::Signature {
                result,
                params,
                cv,
                reference,
                throws,
                transaction,
            } => {
                let mut ty = self.declared(*result)?;
                if ty.shape == Shape::Function {
                    ty = Declared::plain(ty.whole())
                }
                let mut right = self.aside(|p| {
                    p.arguments(params)?;
                    match throws {
                        Throws::None => (),
                        Throws::Never => p.put(b" noexcept")?,
                        Throws::If(value) => {
                            p.put(b" noexcept(")?;
                            p.node(*value)?;
                            p.put(b")")?;
                        }
                        Throws::Types(types) => {
                            p.put(b" throw")?;
                            p.arguments(types)?;
                        }
                    }
                    if *transaction {
                        p.put(b" transaction_safe")?;
                    }
                    p.qualifiers(*cv)?;
                    p.ampersand(*reference)
                })?;
                self.spend(ty.right.len())?;
                right.extend(ty.right);
                ty.right = right;
                ty.shape = Shape::Function;
                ty.reference = None;
                ty
            }
            _ => Declared::plain(self.aside(|p| p.node(id))?),
        })
    }
}
