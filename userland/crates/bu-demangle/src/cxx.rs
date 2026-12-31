//! The parser for the names of the Itanium C++ ABI, section 5.1. It builds a tree, because a
//! template parameter stands for an argument that can come later in the name, and because a
//! pack expansion repeats its pattern.

use std::cell::Cell;

/// The place of a node in the tree.
pub type Id = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reference {
    Left,
    Right,
}

/// What a literal of a built-in type looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Value {
    /// The value, with this behind it.
    Suffix(&'static str),
    Bool,
    Float,
    Cast,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Head {
    Type,
    Value(Id),
    Template,
}

/// How a new object gets its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Init {
    None,
    Call(Vec<Id>),
    Braces(Vec<Id>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Throws {
    None,
    Never,
    If(Id),
    Types(Vec<Id>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node<'a> {
    // Names.
    Word(&'a [u8]),
    Fixed(&'static str),
    /// `Sa`, `Ss`, and the others.
    Standard(u8),
    Scope(Id, Id),
    Template(Id, Vec<Id>),
    Tagged(Id, &'a [u8]),
    Constructor(Id),
    Destructor(Id),
    Operator(&'static str),
    LiteralOperator(&'a [u8]),
    VendorOperator(&'a [u8]),
    Conversion(Id),
    Lambda {
        heads: Vec<(Head, bool, Vec<Head>)>,
        params: Vec<Id>,
        number: usize,
    },
    Unnamed(usize),
    Binding(Vec<Id>),
    Friend(Id),
    /// A name in a module.
    Attached(Id, Id),
    Module(Option<Id>, bool, &'a [u8]),
    /// What a function declares.
    Local(Id, Id),
    DefaultArgument(Id, usize, Id),
    /// Words in front of a name or a type.
    Special(&'static str, Id),
    Construction(Id, Id),
    Temporary(Id, usize),
    Function {
        name: Id,
        result: Option<Id>,
        params: Vec<Id>,
        cv: Cv,
        reference: Option<Reference>,
        object: bool,
        requires: Option<Id>,
    },

    // Types.
    Builtin(&'static str, Value),
    Param(usize),
    Qualified(Id, Cv),
    Pointer(Id),
    Referred(Id, Reference),
    Member(Id, Id),
    /// A word behind a type.
    Behind(Id, &'static str),
    Vendor(Id, Id),
    Vector(usize, Id),
    Array(Option<Id>, Id),
    Signature {
        result: Id,
        params: Vec<Id>,
        cv: Cv,
        reference: Option<Reference>,
        throws: Throws,
        transaction: bool,
    },
    Decltype(Id),
    Pack(Vec<Id>),
    Expansion(Id),

    // Expressions.
    Number(usize),
    Literal(Id, bool, &'a [u8]),
    Argument(usize),
    Global(Id),
    Prefix(&'static str, Id),
    Suffix(&'static str, Id),
    Binary(&'static str, Id, Id),
    Choice(Id, Id, Id),
    Index(Id, Id),
    Call(Id, Vec<Id>),
    VendorCall(&'a [u8], Vec<Id>),
    Convert(Id, Vec<Id>),
    ConvertOne(Id, Id),
    Cast(&'static str, Id, Id),
    Braces(Option<Id>, Vec<Id>),
    Field(Id, Id),
    Element(Id, Option<Id>, Id),
    New {
        global: bool,
        place: Vec<Id>,
        kind: Id,
        init: Init,
    },
    Noexcept(Id),
    Count(Id),
    CountArguments(Vec<Id>),
    Fold {
        operator: &'static str,
        first: Option<Id>,
        last: Option<Id>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cv {
    pub constant: bool,
    pub volatile: bool,
    pub restrict: bool,
}

/// A symbol: what it names, and the marks that a compiler put behind it.
pub struct Symbol<'a> {
    pub nodes: Vec<Node<'a>>,
    pub root: Id,
    pub clones: Vec<&'a [u8]>,
}

thread_local! {
    /// The room of the last tree, for the next one: a program that decodes names has many.
    static ROOM: Cell<Vec<Node<'static>>> = const { Cell::new(Vec::new()) };
}
/// The room of a vector, for nodes of another name.
fn emptied<'a>(mut nodes: Vec<Node>) -> Vec<Node<'a>> {
    nodes.clear();
    nodes.into_iter().map(|_| Node::Fixed("")).collect()
}
impl Symbol<'_> {
    /// Give up the tree, and keep its room unless that is large.
    pub fn done(self) {
        if self.nodes.capacity() <= 4096 {
            ROOM.set(emptied(self.nodes))
        }
    }
}

pub fn symbol(input: &[u8], depth: usize) -> Option<Symbol<'_>> {
    read(input, depth, true).or_else(|| {
        let scope = input
            .windows(3)
            .any(|w| w.starts_with(b"sr") && w[2].is_ascii_digit());
        scope.then(|| read(input, depth, false))?
    })
}
fn read(input: &[u8], depth: usize, words: bool) -> Option<Symbol<'_>> {
    let mut p = Parser::new(input, depth);
    p.words = words;
    let root = p.encoding()?;
    let mut clones = vec![];
    while p.input.first() == Some(&b'.') {
        clones.push(p.clone_mark()?);
    }
    p.input.is_empty().then_some(Symbol {
        nodes: p.nodes,
        root,
        clones,
    })
}
pub fn only_type(input: &[u8], depth: usize) -> Option<Symbol<'_>> {
    let mut p = Parser::new(input, depth);
    let root = p.ty()?;
    p.input.is_empty().then_some(Symbol {
        nodes: p.nodes,
        root,
        clones: vec![],
    })
}

struct Parser<'a> {
    input: &'a [u8],
    nodes: Vec<Node<'a>>,
    /// What `S_`, `S0_`, and the others stand for.
    seen: Vec<Id>,
    depth: usize,
    /// In the type of a conversion operator, where `I` starts the operator's own arguments.
    conversion: bool,
    /// How many more parts can be read a second time.
    tries: usize,
    /// Whether the words of a scope can end in an `E`, which can also end what is around them.
    words: bool,
}

type Got<T> = Option<T>;

const BUILTIN: &[(&[u8], &str, Value)] = &[
    (b"v", "void", Value::Cast),
    (b"w", "wchar_t", Value::Cast),
    (b"b", "bool", Value::Bool),
    (b"c", "char", Value::Cast),
    (b"a", "signed char", Value::Cast),
    (b"h", "unsigned char", Value::Cast),
    (b"s", "short", Value::Cast),
    (b"t", "unsigned short", Value::Cast),
    (b"i", "int", Value::Suffix("")),
    (b"j", "unsigned int", Value::Suffix("u")),
    (b"l", "long", Value::Suffix("l")),
    (b"m", "unsigned long", Value::Suffix("ul")),
    (b"x", "long long", Value::Suffix("ll")),
    (b"y", "unsigned long long", Value::Suffix("ull")),
    (b"n", "__int128", Value::Cast),
    (b"o", "unsigned __int128", Value::Cast),
    (b"f", "float", Value::Float),
    (b"d", "double", Value::Float),
    (b"e", "long double", Value::Float),
    (b"g", "__float128", Value::Float),
    (b"z", "...", Value::Cast),
    (b"Dn", "decltype(nullptr)", Value::Cast),
    (b"Ds", "char16_t", Value::Cast),
    (b"Di", "char32_t", Value::Cast),
    (b"Du", "char8_t", Value::Cast),
    (b"Da", "auto", Value::Cast),
    (b"Dc", "decltype(auto)", Value::Cast),
    (b"Dh", "half", Value::Float),
    (b"Df", "decimal32", Value::Float),
    (b"Dd", "decimal64", Value::Float),
    (b"De", "decimal128", Value::Float),
    (b"DF16b", "std::bfloat16_t", Value::Float),
    (b"DF16_", "_Float16", Value::Float),
    (b"DF32_", "_Float32", Value::Float),
    (b"DF64_", "_Float64", Value::Float),
    (b"DF128_", "_Float128", Value::Float),
    (b"DF32x", "_Float32x", Value::Float),
    (b"DF64x", "_Float64x", Value::Float),
    (b"DF128x", "_Float128x", Value::Float),
];

/// The code of an operator, its spelling, and how many operands it has in an expression: a
/// zero marks the ones that expressions write in another way.
const OPERATORS: &[(&[u8; 2], &str, u8)] = &[
    (b"nw", " new", 0),
    (b"na", " new[]", 0),
    (b"dl", " delete", 0),
    (b"da", " delete[]", 0),
    (b"aw", " co_await", 0),
    (b"ps", "+", 1),
    (b"ng", "-", 1),
    (b"ad", "&", 1),
    (b"de", "*", 1),
    (b"co", "~", 1),
    (b"nt", "!", 1),
    (b"pl", "+", 2),
    (b"mi", "-", 2),
    (b"ml", "*", 2),
    (b"dv", "/", 2),
    (b"rm", "%", 2),
    (b"an", "&", 2),
    (b"or", "|", 2),
    (b"eo", "^", 2),
    (b"aS", "=", 2),
    (b"pL", "+=", 2),
    (b"mI", "-=", 2),
    (b"mL", "*=", 2),
    (b"dV", "/=", 2),
    (b"rM", "%=", 2),
    (b"aN", "&=", 2),
    (b"oR", "|=", 2),
    (b"eO", "^=", 2),
    (b"ls", "<<", 2),
    (b"rs", ">>", 2),
    (b"lS", "<<=", 2),
    (b"rS", ">>=", 2),
    (b"eq", "==", 2),
    (b"ne", "!=", 2),
    (b"lt", "<", 2),
    (b"gt", ">", 2),
    (b"le", "<=", 2),
    (b"ge", ">=", 2),
    (b"ss", "<=>", 2),
    (b"aa", "&&", 2),
    (b"oo", "||", 2),
    (b"cm", ",", 2),
    (b"pm", "->*", 2),
    (b"ds", ".*", 2),
    (b"pp", "++", 0),
    (b"mm", "--", 0),
    (b"pt", "->", 0),
    (b"cl", "()", 0),
    (b"ix", "[]", 0),
    (b"qu", "?", 0),
];
fn operator(code: &[u8]) -> Option<(&'static str, u8)> {
    let found = OPERATORS.iter().find(|o| o.0 == code)?;
    Some((found.1, found.2))
}

const SPECIAL: &[(&[u8], &str)] = &[
    (b"TV", "vtable for "),
    (b"TT", "VTT for "),
    (b"TI", "typeinfo for "),
    (b"TS", "typeinfo name for "),
    (b"TF", "typeinfo fn for "),
    (b"TJ", "java Class for "),
];
const SPECIAL_NAMES: &[(&[u8], &str)] = &[
    (b"TH", "TLS init function for "),
    (b"TW", "TLS wrapper function for "),
    (b"GV", "guard variable for "),
];

impl<'a> Parser<'a> {
    fn new(input: &'a [u8], depth: usize) -> Self {
        Self {
            input,
            nodes: emptied(ROOM.take()),
            seen: Vec::with_capacity(32),
            depth,
            conversion: false,
            tries: 64,
            words: true,
        }
    }
    fn add(&mut self, node: Node<'a>) -> Id {
        self.nodes.push(node);
        self.nodes.len() - 1
    }
    fn see(&mut self, id: Id) -> Id {
        self.seen.push(id);
        id
    }
    fn peek(&self) -> u8 {
        self.input.first().copied().unwrap_or(0)
    }
    fn next(&mut self) -> Got<u8> {
        let (byte, rest) = self.input.split_first()?;
        self.input = rest;
        Some(*byte)
    }
    fn eat(&mut self, text: &[u8]) -> bool {
        let rest = self.input.strip_prefix(text);
        self.input = rest.unwrap_or(self.input);
        rest.is_some()
    }
    fn want(&mut self, text: &[u8]) -> Got<()> {
        self.eat(text).then_some(())
    }
    fn deeper<T>(&mut self, parse: impl FnOnce(&mut Self) -> Got<T>) -> Got<T> {
        self.depth = self.depth.checked_sub(1)?;
        let out = parse(self)?;
        self.depth += 1;
        Some(out)
    }
    fn number(&mut self) -> Got<usize> {
        let digits = self.input.iter().take_while(|b| b.is_ascii_digit()).count();
        let (number, rest) = self.input.split_at(digits);
        self.input = rest;
        std::str::from_utf8(number).ok()?.parse().ok()
    }
    /// `_` is 0, `0_` is 1, and so on.
    fn index(&mut self) -> Got<usize> {
        if self.eat(b"_") {
            return Some(0);
        }
        let n = self.number()?.checked_add(1)?;
        self.want(b"_")?;
        Some(n)
    }
    fn word(&mut self) -> Got<&'a [u8]> {
        let n = self.number().filter(|n| *n > 0)?;
        let (word, rest) = self.input.split_at_checked(n)?;
        self.input = rest;
        Some(word)
    }
    fn clone_mark(&mut self) -> Got<&'a [u8]> {
        let whole = self.input;
        let mut at = 1;
        let word = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_';
        let numbers = |mut at: usize| {
            while whole.get(at) == Some(&b'.') && whole.get(at + 1).is_some_and(u8::is_ascii_digit)
            {
                at += 1 + whole[at + 1..]
                    .iter()
                    .take_while(|b| b.is_ascii_digit())
                    .count()
            }
            at
        };
        if whole.get(1).is_some_and(u8::is_ascii_digit) {
            at = numbers(0)
        } else {
            at += whole[1..].iter().take_while(|b| word(b)).count();
            if at == 1 {
                return None;
            }
            at = numbers(at)
        }
        let (mark, rest) = whole.split_at(at);
        self.input = rest;
        Some(mark)
    }

    // Names.

    fn encoding(&mut self) -> Got<Id> {
        self.deeper(Self::encoding_here)
    }
    fn encoding_here(&mut self) -> Got<Id> {
        if matches!(self.peek(), b'T' | b'G') {
            return self.special();
        }
        let (name, cv, reference, object) = self.name()?;
        let ends = |p: &Self| matches!(p.peek(), 0 | b'E' | b'.' | b'Q');
        if ends(self) {
            return Some(name);
        }
        let result = if self.returns(name) {
            Some(self.ty()?)
        } else {
            None
        };
        let mut params = vec![];
        while !ends(self) {
            params.push(self.ty()?)
        }
        if params.is_empty() {
            return None;
        }
        self.nothing(&mut params);
        let requires = if self.eat(b"Q") {
            Some(self.expression()?)
        } else {
            None
        };
        Some(self.add(Node::Function {
            name,
            result,
            params,
            cv,
            reference,
            object,
            requires,
        }))
    }
    /// One parameter of the type `void` is none.
    fn nothing(&self, params: &mut Vec<Id>) {
        if let [only] = params[..] {
            if matches!(self.nodes[only], Node::Builtin("void", _)) {
                params.clear()
            }
        }
    }
    /// Whether the type of the result is a part of the name: it is for a template.
    fn returns(&self, name: Id) -> bool {
        match &self.nodes[name] {
            Node::Local(_, inner) | Node::DefaultArgument(_, _, inner) => self.returns(*inner),
            Node::Attached(inner, _) => self.returns(*inner),
            Node::Template(name, _) => {
                let mut name = *name;
                loop {
                    match &self.nodes[name] {
                        Node::Scope(_, inner)
                        | Node::Tagged(inner, _)
                        | Node::Friend(inner)
                        | Node::Attached(inner, _)
                        | Node::Local(_, inner) => name = *inner,
                        Node::Constructor(_) | Node::Destructor(_) | Node::Conversion(_) => {
                            return false
                        }
                        _ => return true,
                    }
                }
            }
            _ => false,
        }
    }
    fn special(&mut self) -> Got<Id> {
        for (code, text) in SPECIAL {
            if self.eat(code) {
                let ty = self.ty()?;
                return Some(self.add(Node::Special(text, ty)));
            }
        }
        for (code, text) in SPECIAL_NAMES {
            if self.eat(code) {
                let name = self.name()?.0;
                return Some(self.add(Node::Special(text, name)));
            }
        }
        if self.eat(b"TC") {
            let whole = self.ty()?;
            self.number()?;
            self.want(b"_")?;
            let part = self.ty()?;
            return Some(self.add(Node::Construction(whole, part)));
        }
        if self.eat(b"TA") {
            let value = self.template_argument()?;
            return Some(self.add(Node::Special("template parameter object for ", value)));
        }
        if self.eat(b"GR") {
            let name = self.name()?.0;
            let number = if self.input.is_empty() {
                0
            } else {
                self.number()?
            };
            return Some(self.add(Node::Temporary(name, number)));
        }
        if self.eat(b"GI") {
            let module = self.module()?;
            return Some(self.add(Node::Special("initializer for module ", module)));
        }
        let text = if self.eat(b"GA") {
            "hidden alias for "
        } else if self.eat(b"GTt") {
            "transaction clone for "
        } else if self.eat(b"GTn") {
            "non-transaction clone for "
        } else if self.eat(b"Tc") {
            self.offset()?;
            self.offset()?;
            "covariant return thunk to "
        } else if self.input.starts_with(b"Tv") {
            self.next()?;
            self.offset()?;
            "virtual thunk to "
        } else {
            self.want(b"T")?;
            self.offset()?;
            "non-virtual thunk to "
        };
        let of = self.encoding()?;
        Some(self.add(Node::Special(text, of)))
    }
    fn offset(&mut self) -> Got<()> {
        let two = match self.next()? {
            b'h' => false,
            b'v' => true,
            _ => return None,
        };
        for _ in 0..=usize::from(two) {
            self.eat(b"n");
            self.number()?;
            self.want(b"_")?;
        }
        Some(())
    }
    fn cv(&mut self) -> Cv {
        Cv {
            restrict: self.eat(b"r"),
            volatile: self.eat(b"V"),
            constant: self.eat(b"K"),
        }
    }
    fn reference(&mut self) -> Option<Reference> {
        if self.eat(b"R") {
            Some(Reference::Left)
        } else if self.eat(b"O") {
            Some(Reference::Right)
        } else {
            None
        }
    }

    /// A name, with the qualifiers of the member function that it is.
    fn name(&mut self) -> Got<(Id, Cv, Option<Reference>, bool)> {
        let plain = |id| (id, Cv::default(), None, false);
        match self.peek() {
            b'N' => {
                self.next();
                let object = self.eat(b"H");
                let (cv, reference) = if object {
                    (Cv::default(), None)
                } else {
                    (self.cv(), self.reference())
                };
                let id = self.deeper(Self::nested)?;
                Some((id, cv, reference, object))
            }
            b'Z' => self.deeper(Self::local),
            _ => {
                let known = self.peek() == b'S' && !self.input.starts_with(b"St");
                let mut id = self.unscoped()?;
                if self.peek() == b'I' {
                    if !known {
                        self.see(id);
                    }
                    id = self.template(id)?
                }
                Some(plain(id))
            }
        }
    }
    /// A name without a scope, or one in `std`.
    fn unscoped(&mut self) -> Got<Id> {
        if self.input.starts_with(b"S") && !self.input.starts_with(b"St") {
            return self.substitution();
        }
        let std = self.eat(b"St");
        let name = self.unqualified(None)?;
        if !std {
            return Some(name);
        }
        let scope = self.add(Node::Fixed("std"));
        Some(self.add(Node::Scope(scope, name)))
    }
    /// The parts of a nested name, after `N` and the qualifiers.
    fn nested(&mut self) -> Got<Id> {
        let outside = std::mem::take(&mut self.conversion);
        let mut current: Option<Id> = None;
        loop {
            if self.eat(b"E") {
                self.conversion = outside;
                return current;
            }
            // A lambda in the first value of a member.
            if current.is_some() && self.eat(b"M") {
                continue;
            }
            let fresh = match (self.peek(), current) {
                (b'I', Some(name)) => self.template(name)?,
                (b'S', None) => {
                    if self.eat(b"St") {
                        current = Some(self.add(Node::Fixed("std")));
                    } else {
                        current = Some(self.substitution()?);
                    }
                    continue;
                }
                (b'T', None) => self.param()?,
                (b'D', None) if matches!(self.input.get(1), Some(b't' | b'T')) => {
                    self.decltype()?
                }
                (_, scope) => {
                    let name = self.unqualified(scope)?;
                    match scope {
                        Some(scope) => self.add(Node::Scope(scope, name)),
                        None => name,
                    }
                }
            };
            if self.peek() != b'E' {
                self.see(fresh);
            }
            current = Some(fresh);
        }
    }
    fn local(&mut self) -> Got<(Id, Cv, Option<Reference>, bool)> {
        self.want(b"Z")?;
        let function = self.encoding()?;
        self.want(b"E")?;
        if self.eat(b"s") {
            self.discriminator()?;
            let text = self.add(Node::Fixed("string literal"));
            let id = self.add(Node::Local(function, text));
            return Some((id, Cv::default(), None, false));
        }
        if self.eat(b"d") {
            let number = self.index()?;
            let (inner, cv, reference, object) = self.name()?;
            let id = self.add(Node::DefaultArgument(function, number, inner));
            return Some((id, cv, reference, object));
        }
        let (inner, cv, reference, object) = self.name()?;
        self.discriminator()?;
        let id = self.add(Node::Local(function, inner));
        Some((id, cv, reference, object))
    }
    fn discriminator(&mut self) -> Got<()> {
        if self.eat(b"__") {
            self.number()?;
            self.want(b"_")?;
        } else if self.eat(b"_") {
            self.number()?;
        }
        Some(())
    }
    /// One part of a name. A constructor is called like the scope that it is in.
    fn unqualified(&mut self, scope: Option<Id>) -> Got<Id> {
        if self.peek() == b'W' {
            let module = self.module()?;
            let name = self.unqualified(scope)?;
            return Some(self.add(Node::Attached(name, module)));
        }
        if scope.is_some() && self.eat(b"F") {
            let name = self.unqualified(scope)?;
            return Some(self.add(Node::Friend(name)));
        }
        let mut id = self.simple(scope)?;
        while self.eat(b"B") {
            let tag = self.word()?;
            id = self.add(Node::Tagged(id, tag))
        }
        Some(id)
    }
    fn module(&mut self) -> Got<Id> {
        let mut module = None;
        while self.eat(b"W") {
            let part = self.eat(b"P");
            let word = self.word()?;
            module = Some(self.add(Node::Module(module, part, word)));
        }
        module
    }
    fn simple(&mut self, scope: Option<Id>) -> Got<Id> {
        let internal = self.peek() == b'L';
        if internal {
            self.next();
        }
        if self.peek().is_ascii_digit() {
            let word = self.word()?;
            let hidden = word
                .strip_prefix(b"_GLOBAL_")
                .is_some_and(|w| matches!(w, [b'_' | b'.' | b'$', b'N', ..]));
            return Some(self.add(if hidden {
                Node::Fixed("(anonymous namespace)")
            } else {
                Node::Word(word)
            }));
        }
        let code = self.input.get(..2)?;
        match (code, scope) {
            (b"Ul", _) => return self.deeper(Self::lambda),
            (b"Ut", _) => {
                self.input = &self.input[2..];
                let number = self.index()? + 1;
                return Some(self.add(Node::Unnamed(number)));
            }
            (b"DC", _) => {
                self.input = &self.input[2..];
                let mut words = vec![];
                while !self.eat(b"E") {
                    let word = self.word()?;
                    words.push(self.add(Node::Word(word)))
                }
                return Some(self.add(Node::Binding(words)));
            }
            ([b'C', b'1'..=b'5'], Some(scope)) => {
                self.input = &self.input[2..];
                let base = self.base(scope);
                return Some(self.add(Node::Constructor(base)));
            }
            ([b'D', b'0'..=b'5'], Some(scope)) if code[1] != b'3' => {
                self.input = &self.input[2..];
                let base = self.base(scope);
                return Some(self.add(Node::Destructor(base)));
            }
            (b"CI", Some(_)) => {
                self.input = &self.input[2..];
                if !matches!(self.next()?, b'1'..=b'5') {
                    return None;
                }
                let ty = self.ty()?;
                let base = self.base(ty);
                return Some(self.add(Node::Constructor(base)));
            }
            _ => (),
        }
        self.operator()
    }
    /// The last part of a name, without the arguments of a template.
    fn base(&self, mut id: Id) -> Id {
        loop {
            id = match self.nodes[id] {
                Node::Scope(_, inner) | Node::Local(_, inner) => inner,
                Node::Template(inner, _)
                | Node::Tagged(inner, _)
                | Node::Friend(inner)
                | Node::Attached(inner, _) => inner,
                _ => return id,
            }
        }
    }
    fn operator(&mut self) -> Got<Id> {
        let (code, rest) = self.input.split_at_checked(2)?;
        self.input = rest;
        if code == b"cv" {
            let outside = std::mem::replace(&mut self.conversion, true);
            let ty = self.ty()?;
            self.conversion = outside;
            return Some(self.add(Node::Conversion(ty)));
        }
        if code == b"li" {
            let word = self.word()?;
            return Some(self.add(Node::LiteralOperator(word)));
        }
        if let [b'v', b'0'..=b'9'] = code {
            let word = self.word()?;
            return Some(self.add(Node::VendorOperator(word)));
        }
        let text = operator(code)?.0;
        Some(self.add(Node::Operator(text)))
    }
    fn lambda(&mut self) -> Got<Id> {
        self.want(b"Ul")?;
        let mut heads = vec![];
        while self.input.starts_with(b"T")
            && matches!(self.input.get(1), Some(b'y' | b'n' | b't' | b'p'))
        {
            let pack = self.eat(b"Tp");
            let mut inner = vec![];
            let head = if self.eat(b"Ty") {
                Head::Type
            } else if self.eat(b"Tn") {
                Head::Value(self.ty()?)
            } else {
                self.want(b"Tt")?;
                while !self.eat(b"E") {
                    if self.eat(b"Tn") {
                        inner.push(Head::Value(self.ty()?))
                    } else {
                        self.want(b"Ty")?;
                        inner.push(Head::Type)
                    }
                }
                Head::Template
            };
            heads.push((head, pack, inner))
        }
        let mut params = self.types(b"E")?;
        self.nothing(&mut params);
        let number = self.index()? + 1;
        Some(self.add(Node::Lambda {
            heads,
            params,
            number,
        }))
    }
    /// Types up to the text that ends them.
    fn types(&mut self, end: &[u8]) -> Got<Vec<Id>> {
        let outside = std::mem::take(&mut self.conversion);
        let mut out = vec![];
        while !self.eat(end) {
            out.push(self.ty()?)
        }
        self.conversion = outside;
        Some(out)
    }
    fn substitution(&mut self) -> Got<Id> {
        self.want(b"S")?;
        let first = self.peek();
        if matches!(first, b'a' | b'b' | b's' | b'i' | b'o' | b'd') {
            self.next();
            return Some(self.add(Node::Standard(first)));
        }
        let mut n = 0usize;
        if !self.eat(b"_") {
            while !self.eat(b"_") {
                let digit = match self.next()? {
                    b @ b'0'..=b'9' => b - b'0',
                    b @ b'A'..=b'Z' => b - b'A' + 10,
                    _ => return None,
                };
                n = n.checked_mul(36)?.checked_add(usize::from(digit))?
            }
            n = n.checked_add(1)?
        }
        self.seen.get(n).copied()
    }
    fn param(&mut self) -> Got<Id> {
        self.want(b"T")?;
        let n = self.index()?;
        Some(self.add(Node::Param(n)))
    }

    // The arguments of templates.

    fn template(&mut self, name: Id) -> Got<Id> {
        self.want(b"I")?;
        let args = self.template_arguments()?;
        Some(self.add(Node::Template(name, args)))
    }
    fn template_arguments(&mut self) -> Got<Vec<Id>> {
        let outside = std::mem::take(&mut self.conversion);
        let args = self.deeper(|p| {
            let mut args = vec![];
            while !p.eat(b"E") {
                if p.eat(b"Q") {
                    let requires = p.expression()?;
                    args.push(p.add(Node::Special(" requires ", requires)));
                    continue;
                }
                args.push(p.template_argument()?)
            }
            Some(args)
        })?;
        self.conversion = outside;
        Some(args)
    }
    fn template_argument(&mut self) -> Got<Id> {
        match self.peek() {
            b'L' => self.literal(),
            b'X' => {
                self.next();
                let expression = self.expression()?;
                self.want(b"E")?;
                Some(expression)
            }
            b'J' | b'I' => {
                self.next();
                let args = self.template_arguments()?;
                Some(self.add(Node::Pack(args)))
            }
            _ => self.ty(),
        }
    }
    fn literal(&mut self) -> Got<Id> {
        self.want(b"L")?;
        if self.eat(b"_Z") || self.input.starts_with(b"Z") && self.eat(b"Z") {
            let id = self.encoding()?;
            self.want(b"E")?;
            return Some(id);
        }
        let ty = self.ty()?;
        let negative = self.eat(b"n");
        let word = |b: &u8| b.is_ascii_digit() || matches!(b, b'a'..=b'f' | b'_');
        let size = self.input.iter().take_while(|b| word(b)).count();
        let (value, rest) = self.input.split_at(size);
        self.input = rest;
        self.want(b"E")?;
        if value.is_empty() && !matches!(self.nodes[ty], Node::Builtin("decltype(nullptr)", _)) {
            return None;
        }
        Some(self.add(Node::Literal(ty, negative, value)))
    }

    // Types.

    fn ty(&mut self) -> Got<Id> {
        self.deeper(Self::type_here)
    }
    fn type_here(&mut self) -> Got<Id> {
        let first = self.peek();
        let letter = first.is_ascii_lowercase() || first == b'D';
        let mut all = BUILTIN.iter().filter(|_| letter);
        let found = all.find(|b| self.input.starts_with(b.0));
        if let Some((code, name, value)) = found {
            self.input = &self.input[code.len()..];
            return Some(self.add(Node::Builtin(name, *value)));
        }
        let id = match first {
            b'r' | b'V' | b'K' => {
                let cv = self.cv();
                if self.function_starts() {
                    self.signature(cv)?
                } else {
                    let ty = self.ty()?;
                    self.add(Node::Qualified(ty, cv))
                }
            }
            b'F' => self.signature(Cv::default())?,
            b'D' if self.function_starts() => self.signature(Cv::default())?,
            b'D' => self.other()?,
            b'P' => {
                self.next();
                let ty = self.ty()?;
                self.add(Node::Pointer(ty))
            }
            b'R' | b'O' => {
                let reference = self.reference()?;
                let ty = self.ty()?;
                self.add(Node::Referred(ty, reference))
            }
            b'C' | b'G' => {
                self.next();
                let ty = self.ty()?;
                let text = if first == b'C' {
                    " _Complex"
                } else {
                    " _Imaginary"
                };
                self.add(Node::Behind(ty, text))
            }
            b'U' if !matches!(self.input.get(1), Some(b'l' | b't')) => {
                self.next();
                let word = self.word()?;
                let mut name = self.add(Node::Word(word));
                if self.peek() == b'I' {
                    name = self.template(name)?
                }
                let ty = self.ty()?;
                self.add(Node::Vendor(name, ty))
            }
            b'u' => {
                self.next();
                let word = self.word()?;
                self.add(Node::Word(word))
            }
            b'M' => {
                self.next();
                let class = self.ty()?;
                let member = self.ty()?;
                self.add(Node::Member(class, member))
            }
            b'A' => {
                self.next();
                let size = if self.eat(b"_") {
                    None
                } else {
                    let size = if self.peek().is_ascii_digit() {
                        let n = self.number()?;
                        self.add(Node::Number(n))
                    } else {
                        self.expression()?
                    };
                    self.want(b"_")?;
                    Some(size)
                };
                let ty = self.ty()?;
                self.add(Node::Array(size, ty))
            }
            b'T' if !matches!(self.input.get(1), Some(b's' | b'u' | b'e')) => {
                let param = self.param()?;
                if self.peek() != b'I' || self.conversion {
                    param
                } else {
                    self.see(param);
                    self.template(param)?
                }
            }
            b'S' if !self.input.starts_with(b"St") => {
                let id = self.substitution()?;
                if self.peek() != b'I' {
                    return Some(id);
                }
                self.template(id)?
            }
            b'S' | b'N' | b'Z' | b'0'..=b'9' | b'U' | b'L' | b'W' => self.name()?.0,
            _ => return None,
        };
        Some(self.see(id))
    }
    fn function_starts(&self) -> bool {
        let rest = self.input;
        let words = [&b"F"[..], b"Do", b"DO", b"Dw", b"Dx"];
        words.iter().any(|w| rest.starts_with(w))
    }
    fn signature(&mut self, cv: Cv) -> Got<Id> {
        let outside = std::mem::take(&mut self.conversion);
        let throws = if self.eat(b"Do") {
            Throws::Never
        } else if self.eat(b"DO") {
            let when = self.expression()?;
            self.want(b"E")?;
            Throws::If(when)
        } else if self.eat(b"Dw") {
            Throws::Types(self.types(b"E")?)
        } else {
            Throws::None
        };
        let transaction = self.eat(b"Dx");
        self.want(b"F")?;
        self.eat(b"Y");
        let result = self.ty()?;
        let mut params = vec![];
        let mut reference = None;
        while !self.eat(b"E") {
            if self.input.starts_with(b"RE") || self.input.starts_with(b"OE") {
                reference = self.reference();
                continue;
            }
            params.push(self.ty()?)
        }
        self.nothing(&mut params);
        self.conversion = outside;
        Some(self.add(Node::Signature {
            result,
            params,
            cv,
            reference,
            throws,
            transaction,
        }))
    }
    fn decltype(&mut self) -> Got<Id> {
        self.input = self.input.get(2..)?;
        let value = self.expression()?;
        self.want(b"E")?;
        Some(self.add(Node::Decltype(value)))
    }
    fn other(&mut self) -> Got<Id> {
        match self.input.get(1)? {
            b't' | b'T' => self.decltype(),
            b'p' => {
                self.input = &self.input[2..];
                let ty = self.ty()?;
                Some(self.add(Node::Expansion(ty)))
            }
            b'v' => {
                self.input = &self.input[2..];
                let size = self.number()?;
                self.want(b"_")?;
                let ty = self.ty()?;
                Some(self.add(Node::Vector(size, ty)))
            }
            _ => None,
        }
    }

    // Expressions.

    fn expression(&mut self) -> Got<Id> {
        self.deeper(Self::expression_here)
    }
    fn expressions(&mut self, end: &[u8]) -> Got<Vec<Id>> {
        let mut out = vec![];
        while !self.eat(end) {
            out.push(self.expression()?)
        }
        Some(out)
    }
    fn expression_here(&mut self) -> Got<Id> {
        match self.peek() {
            b'L' => return self.literal(),
            b'T' => return self.param(),
            b'0'..=b'9' => return self.unresolved_word(),
            b'u' => {
                self.next();
                let word = self.word()?;
                let mut args = vec![];
                while !self.eat(b"E") {
                    args.push(self.template_argument()?)
                }
                return Some(self.add(Node::VendorCall(word, args)));
            }
            b'v' => {
                self.next();
                let many = self.next()?.wrapping_sub(b'0');
                let word = self.word()?;
                if many > 9 {
                    return None;
                }
                let mut args = vec![];
                for _ in 0..many {
                    args.push(self.expression()?)
                }
                let name = self.add(Node::VendorOperator(word));
                return Some(self.add(Node::Call(name, args)));
            }
            _ => (),
        }
        let global = self.eat(b"gs");
        if global && self.peek().is_ascii_digit() {
            let name = self.unresolved_word()?;
            return Some(self.add(Node::Global(name)));
        }
        let (code, rest) = self.input.split_at_checked(2)?;
        if code == b"on" {
            return self.unresolved_word();
        }
        self.input = rest;
        if global && !matches!(code, b"nw" | b"na" | b"dl" | b"da" | b"sr") {
            return None;
        }
        let node = match code {
            b"sr" => {
                let id = self.unresolved()?;
                if !global {
                    return Some(id);
                }
                Node::Global(id)
            }
            b"fp" => self.argument()?,
            b"fl" | b"fr" | b"fL" | b"fR" => {
                let (code_of, rest) = self.input.split_at_checked(2)?;
                self.input = rest;
                let (operator, _) = operator(code_of).filter(|o| o.1 == 2)?;
                let one = self.expression()?;
                let (first, last) = match code {
                    b"fl" => (None, Some(one)),
                    b"fr" => (Some(one), None),
                    _ => (Some(one), Some(self.expression()?)),
                };
                Node::Fold {
                    operator,
                    first,
                    last,
                }
            }
            b"pp" | b"mm" => {
                let text = if code == b"pp" { "++" } else { "--" };
                let before = self.eat(b"_");
                let value = self.expression()?;
                if before {
                    Node::Prefix(text, value)
                } else {
                    Node::Suffix(text, value)
                }
            }
            b"dl" | b"da" => {
                let value = self.expression()?;
                Node::Prefix(
                    match (global, code == b"da") {
                        (false, false) => "delete ",
                        (false, true) => "delete[] ",
                        (true, false) => "::delete ",
                        (true, true) => "::delete[] ",
                    },
                    value,
                )
            }
            b"tw" => Node::Prefix("throw ", self.expression()?),
            b"aw" => Node::Prefix("co_await ", self.expression()?),
            b"tr" => Node::Fixed("throw"),
            b"st" => Node::Prefix("sizeof ", self.ty()?),
            b"sz" => Node::Prefix("sizeof ", self.expression()?),
            b"at" => Node::Prefix("alignof ", self.ty()?),
            b"az" => Node::Prefix("alignof ", self.expression()?),
            b"nx" => Node::Noexcept(self.expression()?),
            b"qu" => {
                let test = self.expression()?;
                let yes = self.expression()?;
                Node::Choice(test, yes, self.expression()?)
            }
            b"ix" => {
                let array = self.expression()?;
                Node::Index(array, self.expression()?)
            }
            b"cl" => {
                let callee = self.expression()?;
                Node::Call(callee, self.expressions(b"E")?)
            }
            b"cv" => {
                let ty = self.ty()?;
                if self.eat(b"_") {
                    Node::Convert(ty, self.expressions(b"E")?)
                } else {
                    Node::ConvertOne(ty, self.expression()?)
                }
            }
            b"dc" | b"sc" | b"cc" | b"rc" => {
                let ty = self.ty()?;
                let word = match code {
                    b"dc" => "dynamic_cast",
                    b"sc" => "static_cast",
                    b"cc" => "const_cast",
                    _ => "reinterpret_cast",
                };
                Node::Cast(word, ty, self.expression()?)
            }
            b"tl" => {
                let ty = self.ty()?;
                Node::Braces(Some(ty), self.braces()?)
            }
            b"il" => Node::Braces(None, self.braces()?),
            b"nw" | b"na" => {
                let place = self.expressions(b"_")?;
                let kind = self.ty()?;
                let init = if self.eat(b"pi") {
                    Init::Call(self.expressions(b"E")?)
                } else if self.eat(b"il") {
                    Init::Braces(self.braces()?)
                } else {
                    self.want(b"E")?;
                    Init::None
                };
                Node::New {
                    global,
                    place,
                    kind,
                    init,
                }
            }
            b"dt" | b"pt" => {
                let object = self.expression()?;
                let member = if self.eat(b"sr") {
                    self.unresolved()?
                } else {
                    self.unresolved_word()?
                };
                Node::Binary(if code == b"dt" { "." } else { "->" }, object, member)
            }
            b"sZ" => {
                if self.eat(b"fp") {
                    let argument = self.argument()?;
                    Node::Count(self.add(argument))
                } else {
                    Node::Count(self.param()?)
                }
            }
            b"sP" => {
                let mut args = vec![];
                while !self.eat(b"E") {
                    args.push(self.template_argument()?)
                }
                Node::CountArguments(args)
            }
            b"sp" => Node::Expansion(self.expression()?),
            _ => {
                let (text, many) = operator(code)?;
                let first = match many {
                    1 | 2 => self.expression()?,
                    _ => return None,
                };
                if many == 1 {
                    Node::Prefix(text, first)
                } else {
                    Node::Binary(text, first, self.expression()?)
                }
            }
        };
        Some(self.add(node))
    }
    /// A parameter of the function, after `fp`.
    fn argument(&mut self) -> Got<Node<'a>> {
        if self.eat(b"T") {
            return Some(Node::Argument(0));
        }
        Some(Node::Argument(self.index()? + 1))
    }
    fn braces(&mut self) -> Got<Vec<Id>> {
        let mut out = vec![];
        while !self.eat(b"E") {
            out.push(self.braced()?)
        }
        Some(out)
    }
    fn braced(&mut self) -> Got<Id> {
        self.deeper(|p| {
            let node = if p.eat(b"di") {
                let word = p.word()?;
                let field = p.add(Node::Word(word));
                Node::Field(field, p.braced()?)
            } else if p.eat(b"dx") {
                let at = p.expression()?;
                Node::Element(at, None, p.braced()?)
            } else if p.eat(b"dX") {
                let from = p.expression()?;
                let to = p.expression()?;
                Node::Element(from, Some(to), p.braced()?)
            } else {
                return p.expression();
            };
            Some(p.add(node))
        })
    }
    /// A name that depends on a template parameter: a word or an operator, and its arguments.
    fn unresolved_word(&mut self) -> Got<Id> {
        let name = if self.eat(b"on") {
            self.operator()?
        } else {
            let word = self.word()?;
            self.add(Node::Word(word))
        };
        if self.peek() == b'I' {
            self.template(name)
        } else {
            Some(name)
        }
    }
    /// The same in a scope, after `sr`. A scope that starts with a word has an `E` behind it
    /// when it is one of several words, and none when it is a type.
    fn unresolved(&mut self) -> Got<Id> {
        if !self.peek().is_ascii_digit() {
            let ty = self.ty()?;
            let name = self.unresolved_word()?;
            return Some(self.join(ty, name));
        }
        if self.words {
            let (start, seen) = (self.input, self.seen.len());
            if let Some(id) = self.unresolved_words() {
                return Some(id);
            }
            self.tries = self.tries.checked_sub(1)?;
            self.input = start;
            self.seen.truncate(seen);
        }
        let ty = self.ty()?;
        let name = self.unresolved_word()?;
        Some(self.join(ty, name))
    }
    /// Words up to an `E`, and one after it. Such a scope is no type, so nothing refers back
    /// to it.
    fn unresolved_words(&mut self) -> Got<Id> {
        let mut scope = self.unresolved_word()?;
        while self.peek().is_ascii_digit() {
            let name = self.unresolved_word()?;
            scope = self.join(scope, name)
        }
        if !self.eat(b"E") || !(self.peek().is_ascii_digit() || self.input.starts_with(b"on")) {
            return None;
        }
        let name = self.unresolved_word()?;
        Some(self.join(scope, name))
    }
    /// `A` and `b<int>` are the template `A::b` with an argument.
    fn join(&mut self, scope: Id, name: Id) -> Id {
        if let Node::Template(inner, args) = &self.nodes[name] {
            let (inner, args) = (*inner, args.clone());
            let name = self.add(Node::Scope(scope, inner));
            return self.add(Node::Template(name, args));
        }
        self.add(Node::Scope(scope, name))
    }
}
