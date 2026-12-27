//! Tokens to a tree (sections 13 to 16), with the early errors that need no scopes.
use crate::{
    ast::*,
    heap::Heap,
    lexer::*,
    names::{self, is_reserved},
    regexp,
    string::{Builder, JsStr},
    value::{Key, StrId},
};

/// What the code around a place allows.
#[derive(Clone, Copy, Default)]
pub struct Ctx {
    pub strict: bool,
    pub yields: bool,
    pub awaits: bool,
    /// `await` is reserved without being an operator.
    pub no_await: bool,
    pub returns: bool,
    /// Inside parameters, where `yield` and `await` do not work.
    pub params: bool,
    pub super_member: bool,
    pub super_call: bool,
    pub new_target: bool,
    /// In a field or a static block, which know no `arguments`.
    pub no_arguments: bool,
    /// `in` is not an operator, as in the head of a `for`.
    pub no_in: bool,
    pub module: bool,
    /// A line of a prompt, in which `import` is a statement that waits for the module.
    pub line: bool,
}

struct Label {
    name: Option<StrId>,
    /// 0 is a statement that is not a loop, 1 a loop, and 2 a switch.
    kind: u8,
}

pub struct Parser<'h> {
    heap: &'h mut Heap,
    lex: Lexer,
    tok: Token,
    /// Where the token before this one ended.
    last: u32,
    ctx: Ctx,
    /// Where `{a = 1}` was seen, which has to become a pattern.
    cover: Option<u32>,
    /// Array literals with a comma after a spread, which are no patterns.
    spread_commas: Vec<u32>,
    /// Object literals with two `__proto__`, which have to become patterns.
    protos: Option<u32>,
    /// Where arrow functions begin, as far as is known.
    arrows: Vec<u32>,
    /// Where the assignment expression begins that is being read. Only there can an arrow
    /// function begin.
    begin: u32,
    vars: Vec<(Name, u32)>,
    labels: Vec<Label>,
    depth: u32,
    pub is_async: bool,
    hidden: u32,
    /// Whether the function calls `eval` by its name.
    pub evals: bool,
}
/// How deep a tree can be, which bounds the stack of Rust that it needs.
const DEEPEST: u32 = 600;
/// How many operators can follow one another.
const LONGEST: u32 = 4000;
/// How many members and calls can, which are values inside values.
const LONGEST_CHAIN: u32 = 1500;

struct Mark {
    lex: usize,
    tok: Token,
    last: u32,
    vars: usize,
}

type Args = Vec<Elem>;

impl<'h> Parser<'h> {
    pub fn new(heap: &'h mut Heap, src: JsStr, ctx: Ctx) -> Parsed<Self> {
        let mut lex = Lexer::new(src, ctx.module);
        let tok = lex.next(heap)?;
        Ok(Self {
            heap,
            lex,
            tok,
            last: 0,
            ctx,
            cover: None,
            spread_commas: vec![],
            protos: None,
            arrows: vec![],
            begin: u32::MAX,
            vars: vec![],
            evals: false,
            labels: vec![],
            depth: 0,
            is_async: false,
            hidden: 0,
        })
    }

    // Tokens.

    fn next(&mut self) -> Parsed<Token> {
        let tok = self.tok;
        self.last = tok.end;
        self.tok = self.lex.next(self.heap)?;
        Ok(tok)
    }
    fn mark(&self) -> Mark {
        Mark {
            lex: self.lex.pos,
            tok: self.tok,
            last: self.last,
            vars: self.vars.len(),
        }
    }
    fn back(&mut self, mark: &Mark) {
        self.lex.pos = mark.lex;
        self.tok = mark.tok;
        self.last = mark.last;
        self.vars.truncate(mark.vars);
    }
    fn peek(&mut self) -> Parsed<Token> {
        let at = self.lex.pos;
        let tok = self.lex.next(self.heap);
        self.lex.pos = at;
        tok
    }
    fn is(&self, p: P) -> bool {
        self.tok.tok == Tok::P(p)
    }
    fn eat(&mut self, p: P) -> Parsed<bool> {
        if self.is(p) {
            self.next()?;
            return Ok(true);
        }
        Ok(false)
    }
    fn expect(&mut self, p: P) -> Parsed<()> {
        if self.eat(p)? {
            return Ok(());
        }
        self.unexpected(&format!("expected '{}'", p.text()))
    }
    fn unexpected<T>(&self, wanted: &str) -> Parsed<T> {
        let what = match self.tok.tok {
            Tok::End => "the end of the text",
            Tok::Name(name) => &format!("'{}'", self.heap.peek(name)),
            Tok::Private(_) => "a private name",
            Tok::Num(_) | Tok::Big(_) => "a number",
            Tok::Str(_) => "a string",
            Tok::Template(..) => "a template",
            Tok::P(p) => &format!("'{}'", p.text()),
        };
        fail(format!("{wanted}, but found {what}"), self.tok.start)
    }
    /// Whether the token is this keyword.
    fn word(&self, name: StrId) -> bool {
        self.tok.tok == Tok::Name(name) && !self.tok.escaped
    }
    fn eat_word(&mut self, name: StrId) -> Parsed<bool> {
        if self.word(name) {
            self.next()?;
            return Ok(true);
        }
        Ok(false)
    }
    fn semicolon(&mut self) -> Parsed<()> {
        if self.eat(P::Semi)? || self.is(P::RBrace) || self.tok.newline || self.tok.tok == Tok::End
        {
            return Ok(());
        }
        self.unexpected("expected ';'")
    }
    fn octal(&self, tok: &Token) -> Parsed<()> {
        match tok.octal {
            Some(pos) if self.ctx.strict => fail(
                "strict code has no octal numbers and escapes of this kind",
                pos,
            ),
            _ => Ok(()),
        }
    }
    fn deeper<T>(&mut self, f: impl FnOnce(&mut Self) -> Parsed<T>) -> Parsed<T> {
        self.depth += 1;
        if self.depth > DEEPEST || self.heap.stack.is_full() {
            return fail("the program is nested too deeply", self.tok.start);
        }
        let out = f(self);
        self.depth -= 1;
        out
    }

    // Names.

    /// A name that can stand for a variable here.
    fn check_name(&self, name: Name, pos: u32, binding: bool) -> Parsed<()> {
        if is_reserved(name)
            || self.ctx.strict && names::is_strict_reserved(name)
            || name == names::r#yield && (self.ctx.yields || self.ctx.strict)
            || name == names::r#await && (self.ctx.awaits || self.ctx.no_await || self.ctx.module)
        {
            return fail("this word is reserved", pos);
        }
        if binding && self.ctx.strict && (name == names::eval || name == names::arguments) {
            return fail("strict code cannot give eval or arguments a new value", pos);
        }
        if name == names::arguments && self.ctx.no_arguments {
            return fail("arguments has no meaning in a field or a static block", pos);
        }
        Ok(())
    }
    fn is_name(&self) -> bool {
        matches!(self.tok.tok, Tok::Name(n) if self.check_name(n, 0, false).is_ok())
    }
    fn binding_name(&mut self) -> Parsed<(Name, u32)> {
        let Tok::Name(name) = self.tok.tok else {
            return self.unexpected("expected a name");
        };
        let pos = self.tok.start;
        self.check_name(name, pos, true)?;
        self.next()?;
        Ok((name, pos))
    }
    fn private_name(&mut self, name: StrId) -> StrId {
        let text = self.heap.str(name);
        let mut out = Builder::new();
        out.text("#");
        out.push(&text);
        self.heap.intern(out.finish())
    }

    // Programs.

    pub fn program(mut self) -> Parsed<Program> {
        let start = self.mark();
        let (body, strict) = match self.directives(false)? {
            true if !self.ctx.strict => {
                self.back(&start);
                self.ctx.strict = true;
                (self.statements_to(Tok::End)?, true)
            }
            _ => {
                self.back(&start);
                (self.statements_to(Tok::End)?, self.ctx.strict)
            }
        };
        Ok(Program {
            body,
            strict,
            vars: self.vars,
            scope: 0,
            is_async: self.is_async,
        })
    }
    fn statements_to(&mut self, end: Tok) -> Parsed<Vec<Stmt>> {
        let mut body = vec![];
        while self.tok.tok != end {
            if self.tok.tok == Tok::End {
                return self.unexpected("expected '}'");
            }
            body.push(self.item()?);
        }
        Ok(body)
    }
    /// Look through the strings at the start of a body for "use strict".
    fn directives(&mut self, complex: bool) -> Parsed<bool> {
        let mut strict = false;
        while let Tok::Str(_) = self.tok.tok {
            let raw = self
                .lex
                .src
                .slice(self.tok.start as usize + 1..self.tok.end as usize - 1);
            let pos = self.tok.start;
            self.next()?;
            let ends = self.is(P::Semi)
                || self.is(P::RBrace)
                || self.tok.tok == Tok::End
                || self.tok.newline && !self.continues();
            if !ends {
                break;
            }
            if raw.is("use strict") {
                if complex {
                    return fail(
                        "a function with such parameters cannot turn strict by itself",
                        pos,
                    );
                }
                strict = true;
            }
            self.eat(P::Semi)?;
        }
        Ok(strict)
    }
    /// Whether the token goes on with an expression that a line end stands in.
    fn continues(&self) -> bool {
        match self.tok.tok {
            Tok::P(p) => !matches!(
                p,
                P::Semi | P::RBrace | P::LBrace | P::Inc | P::Dec | P::Not | P::Tilde
            ),
            Tok::Template(..) => true,
            Tok::Name(n) => n == names::r#in || n == names::instanceof,
            _ => false,
        }
    }

    // Statements.

    /// A statement or a declaration.
    fn item(&mut self) -> Parsed<Stmt> {
        let pos = self.tok.start;
        let at = |kind| Ok(Stmt { pos, kind });
        if let (Tok::Name(name), false) = (self.tok.tok, self.tok.escaped) {
            match name {
                names::function => {
                    let f = self.function(false, false)?;
                    return at(St::Function(Box::new(f), false));
                }
                names::r#async if self.is_async_function()? => {
                    let f = self.function(false, false)?;
                    return at(St::Function(Box::new(f), false));
                }
                names::class => {
                    let class = self.class(true, false)?;
                    return at(St::Class(Box::new(class)));
                }
                names::r#const => return self.lexical(DeclKind::Const),
                names::r#let if self.starts_let()? => return self.lexical(DeclKind::Let),
                names::import if self.at_top(self.ctx.module || self.ctx.line) => {
                    let next = self.peek()?.tok;
                    if next != Tok::P(P::LParen) && next != Tok::P(P::Dot) {
                        return self.import();
                    }
                }
                names::export if self.at_top(self.ctx.module) => return self.export(),
                _ => {}
            }
        }
        self.statement()
    }
    /// Whether this is no statement inside another, or in a function, of such a text.
    fn at_top(&self, known: bool) -> bool {
        let ctx = &self.ctx;
        known && self.depth == 0 && !ctx.returns && !ctx.no_arguments
    }
    /// Whether the token can be a label, which `arguments` always can.
    fn is_label(&self) -> bool {
        self.is_name() || self.tok.tok == Tok::Name(names::arguments)
    }
    fn is_async_function(&mut self) -> Parsed<bool> {
        let next = self.peek()?;
        Ok(next.tok == Tok::Name(names::function) && !next.newline && !next.escaped)
    }
    /// Whether `let` begins a declaration.
    fn starts_let(&mut self) -> Parsed<bool> {
        let next = self.peek()?;
        Ok(match next.tok {
            Tok::P(P::LBracket | P::LBrace) => true,
            Tok::Name(n) => next.escaped || n != names::r#in && n != names::instanceof,
            _ => false,
        })
    }
    fn lexical(&mut self, kind: DeclKind) -> Parsed<Stmt> {
        let pos = self.tok.start;
        self.next()?;
        let list = self.declarations(kind, false)?;
        self.semicolon()?;
        Ok(Stmt {
            pos,
            kind: St::Decl(kind, list),
        })
    }
    /// `head` is whether it is in the head of a `for`, where `of` and `in` can follow.
    #[allow(clippy::type_complexity)]
    fn declarations(
        &mut self,
        kind: DeclKind,
        head: bool,
    ) -> Parsed<Vec<(Pat, Option<Expr>, u32)>> {
        let mut list = vec![];
        loop {
            let pos = self.tok.start;
            let pat = self.binding()?;
            self.declare(kind, &pat)?;
            let value = if self.eat(P::Assign)? {
                Some(self.assignment()?)
            } else {
                None
            };
            let loops = head && list.is_empty() && (self.word(names::r#in) || self.word(names::of));
            let named = matches!(pat, Pat::Name(..));
            if value.is_none() && !loops && (kind == DeclKind::Const || !named) {
                return self.unexpected("this declaration needs a value");
            }
            list.push((pat, value, pos));
            if !self.eat(P::Comma)? {
                return Ok(list);
            }
        }
    }
    /// Note the names of a pattern that `var` declares, and refuse `let` for the others.
    fn declare(&mut self, kind: DeclKind, pat: &Pat) -> Parsed<()> {
        let mut names = vec![];
        names_of(pat, &mut names);
        for (name, pos) in names {
            if kind == DeclKind::Var {
                self.vars.push((name, pos));
            } else if name == names::r#let {
                return fail("let cannot be the name of such a variable", pos);
            }
        }
        Ok(())
    }
    fn block(&mut self) -> Parsed<Block> {
        self.expect(P::LBrace)?;
        let body = self.statements_to(Tok::P(P::RBrace))?;
        self.next()?;
        Ok(Block { body, scope: 0 })
    }
    fn condition(&mut self) -> Parsed<Expr> {
        self.expect(P::LParen)?;
        let test = self.expression()?;
        self.expect(P::RParen)?;
        Ok(test)
    }
    fn statement(&mut self) -> Parsed<Stmt> {
        self.deeper(Self::statement_inner)
    }
    fn statement_inner(&mut self) -> Parsed<Stmt> {
        let pos = self.tok.start;
        let kind = match self.tok.tok {
            Tok::P(P::LBrace) => St::Block(self.block()?),
            Tok::P(P::Semi) => {
                self.next()?;
                St::Empty
            }
            Tok::Name(name) if !self.tok.escaped => match name {
                names::var => {
                    self.next()?;
                    let list = self.declarations(DeclKind::Var, false)?;
                    self.semicolon()?;
                    St::Decl(DeclKind::Var, list)
                }
                names::r#if => {
                    self.next()?;
                    let test = self.condition()?;
                    let yes = self.branch()?;
                    let no = if self.eat_word(names::r#else)? {
                        Some(Box::new(self.branch()?))
                    } else {
                        None
                    };
                    St::If(test, Box::new(yes), no)
                }
                names::r#for => self.for_loop()?,
                names::r#while => {
                    self.next()?;
                    let test = self.condition()?;
                    St::While(test, self.loop_body()?)
                }
                names::r#do => {
                    self.next()?;
                    let body = self.loop_body()?;
                    if !self.eat_word(names::r#while)? {
                        return self.unexpected("expected 'while'");
                    }
                    let test = self.condition()?;
                    self.eat(P::Semi)?;
                    St::DoWhile(body, test)
                }
                names::r#continue | names::r#break => self.jump(name == names::r#continue)?,
                names::r#return => {
                    if !self.ctx.returns {
                        return fail("return stands only in a function", pos);
                    }
                    self.next()?;
                    let ends = self.is(P::Semi)
                        || self.is(P::RBrace)
                        || self.tok.newline
                        || self.tok.tok == Tok::End;
                    let value = if ends { None } else { Some(self.expression()?) };
                    self.semicolon()?;
                    St::Return(value)
                }
                names::with => {
                    if self.ctx.strict {
                        return fail("strict code has no with", pos);
                    }
                    self.next()?;
                    let object = self.condition()?;
                    St::With(object, Box::new(self.single()?), 0)
                }
                names::switch => self.switch()?,
                names::throw => {
                    self.next()?;
                    if self.tok.newline {
                        return self.unexpected("expected a value on the same line");
                    }
                    let value = self.expression()?;
                    self.semicolon()?;
                    St::Throw(value)
                }
                names::r#try => self.try_statement()?,
                names::debugger => {
                    self.next()?;
                    self.semicolon()?;
                    St::Debugger
                }
                names::function => return self.unexpected("a function cannot be declared here"),
                names::class => return self.unexpected("a class cannot be declared here"),
                names::r#async if self.is_async_function()? => {
                    return self.unexpected("a function cannot be declared here")
                }
                names::r#let if self.peek()?.tok == Tok::P(P::LBracket) => {
                    return self.unexpected("a variable cannot be declared here")
                }
                names::r#let if !self.peek()?.newline && self.starts_let()? => {
                    return self.unexpected("a variable cannot be declared here")
                }
                _ => return self.expression_statement(),
            },
            _ => return self.expression_statement(),
        };
        Ok(Stmt { pos, kind })
    }
    fn expression_statement(&mut self) -> Parsed<Stmt> {
        let pos = self.tok.start;
        if let Tok::Name(name) = self.tok.tok {
            if self.is_label() && self.peek()?.tok == Tok::P(P::Colon) {
                self.next()?;
                self.next()?;
                if self.labels.iter().any(|l| l.name == Some(name)) {
                    return fail("this label is in use", pos);
                }
                // A label names a loop when nothing but labels stands between them.
                let at = self.mark();
                let mut kind = 0;
                loop {
                    let tok = self.tok.tok;
                    match tok {
                        Tok::Name(names::r#for | names::r#while | names::r#do)
                            if !self.tok.escaped =>
                        {
                            kind = 1
                        }
                        Tok::Name(_) if self.peek()?.tok == Tok::P(P::Colon) => {
                            self.next()?;
                            self.next()?;
                            continue;
                        }
                        _ => {}
                    }
                    break;
                }
                self.back(&at);
                self.labels.push(Label {
                    name: Some(name),
                    kind,
                });
                let body = if self.word(names::function) {
                    if self.ctx.strict || self.peek()?.tok == Tok::P(P::Mul) {
                        return self.unexpected("a function cannot be declared here");
                    }
                    let pos = self.tok.start;
                    let f = self.function(false, false)?;
                    Stmt {
                        pos,
                        kind: St::Function(Box::new(f), false),
                    }
                } else {
                    self.statement()?
                };
                self.labels.pop();
                return Ok(Stmt {
                    pos,
                    kind: St::Labeled(name, Box::new(body)),
                });
            }
        }
        let value = self.expression()?;
        self.semicolon()?;
        Ok(Stmt {
            pos,
            kind: St::Expr(value),
        })
    }
    /// The statement of a loop or a `with`, which is no function, not with a label either.
    fn single(&mut self) -> Parsed<Stmt> {
        let body = self.statement()?;
        let mut at = &body;
        while let St::Labeled(_, inner) = &at.kind {
            at = inner;
        }
        if let St::Function(..) = at.kind {
            return fail("a function cannot be declared here", at.pos);
        }
        Ok(body)
    }
    fn loop_body(&mut self) -> Parsed<Box<Stmt>> {
        self.labels.push(Label {
            name: None,
            kind: 1,
        });
        let body = self.single()?;
        self.labels.pop();
        Ok(Box::new(body))
    }
    /// A statement of an `if`, which in sloppy code can be a function (section B.3.3).
    fn branch(&mut self) -> Parsed<Stmt> {
        if self.word(names::function) && !self.ctx.strict {
            let pos = self.tok.start;
            if self.peek()?.tok == Tok::P(P::Mul) {
                return self.unexpected("a generator cannot be declared here");
            }
            let f = self.function(false, false)?;
            let body = vec![Stmt {
                pos,
                kind: St::Function(Box::new(f), false),
            }];
            return Ok(Stmt {
                pos,
                kind: St::Block(Block { body, scope: 0 }),
            });
        }
        self.single()
    }
    fn jump(&mut self, is_continue: bool) -> Parsed<St> {
        let pos = self.tok.start;
        self.next()?;
        let mut name = None;
        if let Tok::Name(label) = self.tok.tok {
            if !self.tok.newline {
                if !self.is_label() {
                    self.check_name(label, self.tok.start, false)?;
                }
                self.next()?;
                name = Some(label);
            }
        }
        let known = self.labels.iter().any(|l| match name {
            Some(_) => l.name == name && (!is_continue || l.kind == 1),
            None => l.name.is_none() && (!is_continue || l.kind == 1),
        });
        if !known {
            return fail("there is nothing here that this could leave", pos);
        }
        self.semicolon()?;
        Ok(if is_continue {
            St::Continue(name)
        } else {
            St::Break(name)
        })
    }
    fn for_loop(&mut self) -> Parsed<St> {
        self.next()?;
        let waits = self.word(names::r#await);
        if waits {
            if !self.ctx.awaits {
                return self.unexpected("for await stands only in an async function");
            }
            self.note_await()?;
            self.next()?;
        }
        self.expect(P::LParen)?;
        let pos = self.tok.start;
        let mut init = None;
        let decl = match self.tok.tok {
            Tok::Name(names::var) if !self.tok.escaped => Some(DeclKind::Var),
            Tok::Name(names::r#const) if !self.tok.escaped => Some(DeclKind::Const),
            Tok::Name(names::r#let) if !self.tok.escaped => {
                // `for (let of x)` is an error, and `for (let in x)` is not.
                self.starts_let()?.then_some(DeclKind::Let)
            }
            _ => None,
        };
        let outer = self.ctx;
        if let Some(kind) = decl {
            self.next()?;
            self.ctx.no_in = true;
            let mut list = self.declarations(kind, true)?;
            self.ctx = outer;
            let is_in = self.word(names::r#in);
            if list.len() == 1 && (self.word(names::of) || is_in) && !(waits && is_in) {
                let Some((pat, value, _)) = list.pop() else {
                    return self.unexpected("expected a declaration");
                };
                // Section B.3.5.
                let old = is_in
                    && !self.ctx.strict
                    && kind == DeclKind::Var
                    && matches!(pat, Pat::Name(..));
                if value.is_some() && !old {
                    return self.unexpected("such a loop gives the variable its value");
                }
                return self.for_each(ForHead::Decl(kind, pat, value), waits);
            }
            init = Some(Box::new(Stmt {
                pos,
                kind: St::Decl(kind, list),
            }));
        } else if !self.is(P::Semi) {
            let starts_let = self.word(names::r#let);
            let starts_async =
                self.word(names::r#async) && self.peek()?.tok == Tok::Name(names::of);
            self.ctx.no_in = true;
            self.cover = None;
            self.protos = None;
            let first = self.assignment_cover()?;
            self.ctx = outer;
            let is_of = self.word(names::of);
            if is_of && (starts_let || starts_async && !waits && matches!(first.kind, Ex::Name(_)))
            {
                return self.unexpected("this name cannot come before of");
            }
            if is_of || self.word(names::r#in) && !waits {
                self.cover = None;
                self.protos = None;
                let pat = self.to_pattern(first)?;
                return self.for_each(ForHead::Pat(pat), waits);
            }
            self.check_cover()?;
            self.ctx.no_in = true;
            let value = self.comma_after(first)?;
            self.ctx = outer;
            init = Some(Box::new(Stmt {
                pos,
                kind: St::Expr(value),
            }));
        }
        if waits {
            return self.unexpected("expected 'of'");
        }
        self.expect(P::Semi)?;
        let test = if self.is(P::Semi) {
            None
        } else {
            Some(self.expression()?)
        };
        self.expect(P::Semi)?;
        let step = if self.is(P::RParen) {
            None
        } else {
            Some(self.expression()?)
        };
        self.expect(P::RParen)?;
        Ok(St::For(init, test, step, self.loop_body()?, 0))
    }
    fn for_each(&mut self, head: ForHead, waits: bool) -> Parsed<St> {
        let is_of = self.word(names::of);
        self.next()?;
        let from = if is_of {
            self.assignment()?
        } else {
            self.expression()?
        };
        self.expect(P::RParen)?;
        let body = self.loop_body()?;
        let head = Box::new(head);
        Ok(if is_of {
            St::ForOf(head, from, body, [0; 2], waits)
        } else {
            St::ForIn(head, from, body, [0; 2])
        })
    }
    fn switch(&mut self) -> Parsed<St> {
        self.next()?;
        let value = self.condition()?;
        self.expect(P::LBrace)?;
        self.labels.push(Label {
            name: None,
            kind: 2,
        });
        let mut cases: Vec<(Option<Expr>, Vec<Stmt>)> = vec![];
        while !self.eat(P::RBrace)? {
            let pos = self.tok.start;
            let test = if self.eat_word(names::case)? {
                Some(self.expression()?)
            } else if self.eat_word(names::default)? {
                if cases.iter().any(|c| c.0.is_none()) {
                    return fail("a switch has one default", pos);
                }
                None
            } else {
                return self.unexpected("expected 'case'");
            };
            self.expect(P::Colon)?;
            let mut body = vec![];
            while !self.word(names::case) && !self.word(names::default) && !self.is(P::RBrace) {
                body.push(self.item()?);
            }
            cases.push((test, body));
        }
        self.labels.pop();
        Ok(St::Switch(value, cases, 0))
    }
    fn try_statement(&mut self) -> Parsed<St> {
        self.next()?;
        let body = self.block()?;
        let mut catch = None;
        if self.eat_word(names::r#catch)? {
            let mut param = None;
            if self.eat(P::LParen)? {
                param = Some(self.binding()?);
                self.expect(P::RParen)?;
            }
            catch = Some(Box::new(Catch {
                param,
                scope: 0,
                body: self.block()?,
            }));
        }
        let finally = if self.eat_word(names::finally)? {
            Some(self.block()?)
        } else {
            None
        };
        if catch.is_none() && finally.is_none() {
            return self.unexpected("expected 'catch' or 'finally'");
        }
        Ok(St::Try(body, catch, finally))
    }

    // Modules.

    fn module_name(&mut self) -> Parsed<(StrId, bool, u32)> {
        let pos = self.tok.start;
        match self.tok.tok {
            Tok::Name(name) => {
                self.next()?;
                Ok((name, false, pos))
            }
            Tok::Str(s) => {
                let text = self.heap.str(s);
                let whole = text.code_points().all(|c| !(0xD800..0xE000).contains(&c));
                if !whole {
                    return fail("the name of an export has half a character", pos);
                }
                self.next()?;
                Ok((self.heap.intern(text), true, pos))
            }
            _ => self.unexpected("expected a name"),
        }
    }
    fn request(&mut self) -> Parsed<Request> {
        let Tok::Str(specifier) = self.tok.tok else {
            return self.unexpected("expected the name of a module");
        };
        self.next()?;
        let mut attributes: Vec<(StrId, StrId)> = vec![];
        if self.word(names::with) {
            self.next()?;
            self.expect(P::LBrace)?;
            while !self.is(P::RBrace) {
                let pos = self.tok.start;
                let key = match self.tok.tok {
                    Tok::Name(name) => name,
                    Tok::Str(s) => {
                        let text = self.heap.str(s);
                        self.heap.intern(text)
                    }
                    _ => return self.unexpected("expected an attribute"),
                };
                self.next()?;
                self.expect(P::Colon)?;
                let Tok::Str(value) = self.tok.tok else {
                    return self.unexpected("expected a string");
                };
                self.next()?;
                if attributes.iter().any(|a| a.0 == key) {
                    return fail("an attribute comes twice", pos);
                }
                attributes.push((key, value));
                if !self.eat(P::Comma)? {
                    break;
                }
            }
            self.expect(P::RBrace)?;
        }
        Ok(Request {
            specifier,
            attributes,
        })
    }
    fn import(&mut self) -> Parsed<Stmt> {
        let pos = self.tok.start;
        self.next()?;
        let mut names = vec![];
        if !matches!(self.tok.tok, Tok::Str(_)) {
            let mut more = true;
            if let Tok::Name(_) = self.tok.tok {
                let (name, pos) = self.binding_name()?;
                names.push((Some(names::default), name, pos));
                more = self.eat(P::Comma)?;
            }
            if !more {
            } else if self.eat(P::Mul)? {
                if !self.eat_word(names::r#as)? {
                    return self.unexpected("expected 'as'");
                }
                let (name, pos) = self.binding_name()?;
                names.push((None, name, pos));
            } else {
                self.expect(P::LBrace)?;
                while !self.is(P::RBrace) {
                    let (from, quoted, at) = self.module_name()?;
                    if self.eat_word(names::r#as)? {
                        let (name, at) = self.binding_name()?;
                        names.push((Some(from), name, at));
                    } else {
                        if quoted {
                            return self.unexpected("expected 'as'");
                        }
                        self.check_name(from, at, true)?;
                        names.push((Some(from), from, at));
                    }
                    if !self.eat(P::Comma)? {
                        break;
                    }
                }
                self.expect(P::RBrace)?;
            }
            if !self.eat_word(names::from)? {
                return self.unexpected("expected 'from'");
            }
        }
        let request = self.request()?;
        self.semicolon()?;
        let kind = if self.ctx.line {
            self.note_await()?;
            St::ImportNow(await_import(request, pos), names)
        } else {
            St::Import(Box::new(Import { request, names }))
        };
        Ok(Stmt { pos, kind })
    }
    fn export(&mut self) -> Parsed<Stmt> {
        let pos = self.tok.start;
        let at = |kind| Ok(Stmt { pos, kind });
        self.next()?;
        if self.eat(P::Mul)? {
            let mut names = vec![];
            if self.eat_word(names::r#as)? {
                names.push((None, self.module_name()?.0));
            }
            if !self.eat_word(names::from)? {
                return self.unexpected("expected 'from'");
            }
            let request = self.request()?;
            self.semicolon()?;
            let star = names.is_empty();
            return at(St::ExportFrom(Box::new(ExportFrom {
                request,
                names,
                star,
            })));
        }
        if self.eat(P::LBrace)? {
            let mut list = vec![];
            while !self.is(P::RBrace) {
                let (from, quoted, at) = self.module_name()?;
                let to = if self.eat_word(names::r#as)? {
                    self.module_name()?.0
                } else {
                    from
                };
                list.push((from, quoted, at, to));
                if !self.eat(P::Comma)? {
                    break;
                }
            }
            self.expect(P::RBrace)?;
            if self.eat_word(names::from)? {
                let request = self.request()?;
                self.semicolon()?;
                let names = list.iter().map(|n| (Some(n.0), n.3)).collect();
                return at(St::ExportFrom(Box::new(ExportFrom {
                    request,
                    names,
                    star: false,
                })));
            }
            self.semicolon()?;
            for (from, quoted, at, _) in &list {
                if *quoted {
                    return fail("this export needs a module that it comes from", *at);
                }
                self.check_name(*from, *at, false)?;
            }
            return at(St::ExportNames(list.iter().map(|n| (n.0, n.3)).collect()));
        }
        if self.eat_word(names::default)? {
            let start = self.tok.start;
            let is_async = self.word(names::r#async) && self.is_async_function()?;
            if self.word(names::function) || is_async {
                let mut f = self.function(false, true)?;
                f.name.get_or_insert(names::star_default);
                let decl = Stmt {
                    pos: start,
                    kind: St::Function(Box::new(f), false),
                };
                return at(St::ExportDecl(Box::new(decl), true));
            }
            if self.word(names::class) {
                let mut class = self.class(true, true)?;
                class.name.get_or_insert(names::star_default);
                let decl = Stmt {
                    pos: start,
                    kind: St::Class(Box::new(class)),
                };
                return at(St::ExportDecl(Box::new(decl), true));
            }
            let value = self.assignment()?;
            self.semicolon()?;
            return at(St::ExportDefault(value));
        }
        let is_decl = match self.tok.tok {
            Tok::Name(name) if !self.tok.escaped => match name {
                names::var | names::r#const | names::class | names::function => true,
                names::r#let => true,
                names::r#async => self.is_async_function()?,
                _ => false,
            },
            _ => false,
        };
        if !is_decl {
            return self.unexpected("expected a declaration");
        }
        let decl = self.item()?;
        at(St::ExportDecl(Box::new(decl), false))
    }

    // Patterns.

    fn binding(&mut self) -> Parsed<Pat> {
        self.deeper(Self::binding_inner)
    }
    fn binding_inner(&mut self) -> Parsed<Pat> {
        let pos = self.tok.start;
        if self.eat(P::LBracket)? {
            let mut elems = vec![];
            let mut rest = None;
            while !self.is(P::RBracket) {
                if self.eat(P::Comma)? {
                    elems.push(None);
                    continue;
                }
                if self.eat(P::Ellipsis)? {
                    rest = Some(Box::new(self.binding()?));
                    break;
                }
                elems.push(Some(self.binding_elem()?));
                if !self.is(P::RBracket) {
                    self.expect(P::Comma)?;
                }
            }
            self.expect(P::RBracket)?;
            return Ok(Pat::Array(elems, rest, pos));
        }
        if self.eat(P::LBrace)? {
            let mut props = vec![];
            let mut rest = None;
            while !self.is(P::RBrace) {
                if self.eat(P::Ellipsis)? {
                    let (name, pos) = self.binding_name()?;
                    rest = Some(Box::new(Pat::Name(name, pos)));
                    break;
                }
                let tok = self.tok;
                let key = self.prop_key()?;
                self.no_private(&key, tok.start)?;
                let elem = if self.eat(P::Colon)? {
                    self.binding_elem()?
                } else {
                    let Tok::Name(name) = tok.tok else {
                        return self.unexpected("expected ':'");
                    };
                    self.check_name(name, tok.start, true)?;
                    let default = self.default_value()?;
                    PatElem {
                        pat: Pat::Name(name, tok.start),
                        default,
                    }
                };
                props.push((key, elem));
                if !self.is(P::RBrace) {
                    self.expect(P::Comma)?;
                }
            }
            self.expect(P::RBrace)?;
            return Ok(Pat::Object(props, rest, pos));
        }
        let (name, pos) = self.binding_name()?;
        Ok(Pat::Name(name, pos))
    }
    fn default_value(&mut self) -> Parsed<Option<Expr>> {
        if !self.eat(P::Assign)? {
            return Ok(None);
        }
        let outer = std::mem::replace(&mut self.ctx.no_in, false);
        let value = self.assignment()?;
        self.ctx.no_in = outer;
        Ok(Some(value))
    }
    fn binding_elem(&mut self) -> Parsed<PatElem> {
        let pat = self.binding()?;
        let default = self.default_value()?;
        Ok(PatElem { pat, default })
    }
    /// What an assignment writes to, from the expression that was read.
    fn to_pattern(&self, e: Expr) -> Parsed<Pat> {
        let pos = e.pos;
        match e.kind {
            Ex::Array(elems) => {
                let mut out = vec![];
                let mut rest = None;
                let count = elems.len();
                for (i, elem) in elems.into_iter().enumerate() {
                    match elem {
                        Elem::Hole => out.push(None),
                        Elem::One(e) => out.push(Some(self.to_element(e)?)),
                        Elem::Spread(e) => {
                            if i + 1 < count || self.spread_commas.contains(&pos) {
                                return fail("the rest comes last", e.pos);
                            }
                            if let Ex::Assign(..) = e.kind {
                                return fail("the rest has no default", e.pos);
                            }
                            rest = Some(Box::new(self.to_pattern(e)?));
                        }
                    }
                }
                Ok(Pat::Array(out, rest, pos))
            }
            Ex::Object(props) => {
                let mut out = vec![];
                let mut rest = None;
                let count = props.len();
                for (i, prop) in props.into_iter().enumerate() {
                    match prop {
                        Prop::Value(key, e) => out.push((key, self.to_element(e)?)),
                        Prop::Proto(e) => {
                            out.push((PropKey::Name(names::__proto__), self.to_element(e)?))
                        }
                        Prop::Short(name, at) => {
                            self.check_name(name, at, true)?;
                            let pat = Pat::Name(name, at);
                            out.push((PropKey::Name(name), PatElem { pat, default: None }));
                        }
                        Prop::ShortDefault(name, at, value) => {
                            self.check_name(name, at, true)?;
                            let elem = PatElem {
                                pat: Pat::Name(name, at),
                                default: Some(value),
                            };
                            out.push((PropKey::Name(name), elem));
                        }
                        Prop::Spread(e) => {
                            if i + 1 < count || self.spread_commas.contains(&pos) {
                                return fail("the rest comes last", e.pos);
                            }
                            if matches!(e.kind, Ex::Array(_) | Ex::Object(_)) {
                                return fail("the rest of an object goes to a name", e.pos);
                            }
                            rest = Some(Box::new(self.to_target(e)?));
                        }
                        _ => return fail("a method cannot be assigned to", pos),
                    }
                }
                Ok(Pat::Object(out, rest, pos))
            }
            _ => self.to_target(e),
        }
    }
    fn to_element(&self, e: Expr) -> Parsed<PatElem> {
        let elem = match e.kind {
            Ex::Assign(AssignOp::Plain, pat, value) => PatElem {
                pat: *pat,
                default: Some(*value),
            },
            _ => PatElem {
                pat: self.to_pattern(e)?,
                default: None,
            },
        };
        match &elem.pat {
            Pat::Expr(e) if matches!(e.kind, Ex::Call(..)) => {
                fail("a call cannot be assigned to", e.pos)
            }
            _ => Ok(elem),
        }
    }
    /// A name or a member.
    fn to_target(&self, e: Expr) -> Parsed<Pat> {
        let pos = e.pos;
        match e.kind {
            Ex::Paren(inner) => match self.to_target(*inner)? {
                Pat::Expr(e) if matches!(e.kind, Ex::Call(..)) && self.ctx.strict => {
                    fail("a call cannot be assigned to", e.pos)
                }
                pat => Ok(pat),
            },
            Ex::Name(name) => {
                self.check_name(name, pos, true)?;
                Ok(Pat::Name(name, pos))
            }
            Ex::Member(..)
            | Ex::Index(..)
            | Ex::Private(..)
            | Ex::SuperMember(_)
            | Ex::SuperIndex(_) => Ok(Pat::Expr(e)),
            // Section B.3.9: it fails when it runs.
            Ex::Call(_, _, false) if !self.ctx.strict => Ok(Pat::Expr(e)),
            _ => fail("this cannot be assigned to", pos),
        }
    }

    // Expressions.

    pub fn expression(&mut self) -> Parsed<Expr> {
        let outer = std::mem::replace(&mut self.ctx.no_in, false);
        let first = self.assignment()?;
        let out = self.comma_after(first);
        self.ctx.no_in = outer;
        out
    }
    fn comma_after(&mut self, first: Expr) -> Parsed<Expr> {
        if !self.is(P::Comma) {
            return Ok(first);
        }
        let pos = first.pos;
        let mut list = vec![first];
        while self.eat(P::Comma)? {
            list.push(self.assignment()?);
        }
        Ok(Expr {
            pos,
            kind: Ex::Comma(list),
        })
    }
    fn check_cover(&mut self) -> Parsed<()> {
        if let Some(pos) = self.cover.take() {
            return fail("a default value stands only in a pattern", pos);
        }
        if let Some(pos) = self.protos.take() {
            return fail("an object has one __proto__", pos);
        }
        Ok(())
    }
    fn assignment(&mut self) -> Parsed<Expr> {
        let outer = (self.cover.take(), self.protos.take());
        let e = self.assignment_cover()?;
        self.check_cover()?;
        (self.cover, self.protos) = outer;
        Ok(e)
    }
    /// An expression that may still turn out to be a pattern.
    fn assignment_cover(&mut self) -> Parsed<Expr> {
        let begin = std::mem::replace(&mut self.begin, self.tok.start);
        let e = self.deeper(Self::assignment_inner)?;
        self.begin = begin;
        Ok(e)
    }
    fn assignment_inner(&mut self) -> Parsed<Expr> {
        let pos = self.tok.start;
        if let (Tok::Name(name), false) = (self.tok.tok, self.tok.escaped) {
            if name == names::r#yield && self.ctx.yields {
                return self.yield_expression();
            }
            if name == names::r#async {
                let next = self.peek()?;
                if matches!(next.tok, Tok::Name(n) if n != names::function) && !next.newline {
                    // `async x => ...`
                    let mark = self.mark();
                    self.next()?;
                    if self.peek()?.tok == Tok::P(P::Arrow) {
                        return self.arrow(pos, true);
                    }
                    self.back(&mark);
                }
            }
        }
        if let Tok::Name(_) = self.tok.tok {
            let next = self.peek()?;
            if next.tok == Tok::P(P::Arrow) && self.is_name() {
                return self.arrow(pos, false);
            }
        }
        let is_async = self.word(names::r#async);
        let mark = if self.is(P::LParen) || is_async {
            if self.arrows.contains(&pos) {
                if is_async {
                    self.next()?;
                }
                return self.arrow(pos, is_async);
            }
            Some((self.mark(), self.ctx, self.depth))
        } else {
            None
        };
        let outer = (self.cover.take(), self.protos.take());
        let left = match (self.conditional(), mark) {
            (Ok(left), _) => left,
            // What was read were the parameters of an arrow function.
            (Err(_), Some((mark, ctx, depth))) if self.arrows.contains(&pos) => {
                self.back(&mark);
                (self.ctx, self.depth) = (ctx, depth);
                (self.cover, self.protos) = outer;
                if is_async {
                    self.next()?;
                }
                return self.arrow(pos, is_async);
            }
            (Err(e), _) => return Err(e),
        };
        let op = match self.tok.tok {
            Tok::P(P::Assign) => AssignOp::Plain,
            Tok::P(p) => match assign_op(p) {
                Some(op) => op,
                None => return self.keep_cover(left, outer),
            },
            _ => return self.keep_cover(left, outer),
        };
        // A function takes the name of a variable, but not in parentheses.
        let nameless = matches!(left.kind, Ex::Paren(_));
        let pat = if op == AssignOp::Plain {
            if matches!(left.kind, Ex::Object(_) | Ex::Array(_)) {
                self.cover = None;
                self.protos = None;
            }
            self.check_cover()?;
            self.to_pattern(left)?
        } else {
            self.check_cover()?;
            match self.to_target(left)? {
                Pat::Expr(e) if matches!((op, &e.kind), (AssignOp::Log(_), Ex::Call(..))) => {
                    return fail("a call cannot be assigned to", e.pos)
                }
                pat => pat,
            }
        };
        let pos = match &pat {
            Pat::Name(_, at) | Pat::Array(.., at) | Pat::Object(.., at) => *at,
            Pat::Expr(e) => e.pos,
        };
        self.next()?;
        let mut value = self.assignment()?;
        if nameless && matches!(value.kind, Ex::Function(_) | Ex::Class(_)) {
            value = Expr {
                pos: value.pos,
                kind: Ex::Comma(vec![value]),
            };
        }
        (self.cover, self.protos) = outer;
        Ok(Expr {
            pos,
            kind: Ex::Assign(op, Box::new(pat), Box::new(value)),
        })
    }
    /// A literal can still become part of a pattern around it. Anything else cannot.
    fn keep_cover(&mut self, e: Expr, outer: (Option<u32>, Option<u32>)) -> Parsed<Expr> {
        if !matches!(e.kind, Ex::Object(_) | Ex::Array(_)) {
            self.check_cover()?;
        }
        self.cover = outer.0.or(self.cover);
        self.protos = outer.1.or(self.protos);
        Ok(e)
    }
    fn yield_expression(&mut self) -> Parsed<Expr> {
        let pos = self.tok.start;
        if self.ctx.params {
            return fail("parameters cannot yield", pos);
        }
        self.next()?;
        let ends = self.tok.newline
            || match self.tok.tok {
                Tok::End => true,
                Tok::P(p) => matches!(
                    p,
                    P::RParen | P::RBracket | P::RBrace | P::Comma | P::Semi | P::Colon
                ),
                Tok::Name(n) => n == names::r#in || n == names::of,
                _ => false,
            };
        let kind = if ends {
            Ex::Yield(None, false)
        } else {
            let all = self.eat(P::Mul)?;
            Ex::Yield(Some(Box::new(self.assignment()?)), all)
        };
        Ok(Expr { pos, kind })
    }
    fn conditional(&mut self) -> Parsed<Expr> {
        let test = self.binary(0)?;
        if !self.is(P::Question) {
            return Ok(test);
        }
        self.next()?;
        let outer = std::mem::replace(&mut self.ctx.no_in, false);
        let yes = self.assignment()?;
        self.ctx.no_in = outer;
        self.expect(P::Colon)?;
        let no = self.assignment()?;
        Ok(Expr {
            pos: test.pos,
            kind: Ex::Cond(Box::new(test), Box::new(yes), Box::new(no)),
        })
    }
    /// Binary operators that bind at least as strongly as `least`.
    fn binary(&mut self, least: u8) -> Parsed<Expr> {
        let mut left = if let Tok::Private(name) = self.tok.tok {
            // `#x in object`
            let pos = self.tok.start;
            self.next()?;
            if !self.word(names::r#in) || self.ctx.no_in || least > 7 {
                return fail("a private name stands alone only before in", pos);
            }
            self.next()?;
            let name = self.private_name(name);
            let right = self.binary(8)?;
            Expr {
                pos,
                kind: Ex::PrivateIn(name, Box::new(right)),
            }
        } else {
            self.unary()?
        };
        let mut count = 0;
        // Whether `??`, or `&&` or `||`, stands at this level without parentheses.
        let mut mixed = 0;
        loop {
            let Some((op, power)) = self.binary_op() else {
                return Ok(left);
            };
            if power < least {
                return Ok(left);
            }
            count += 1;
            if count > LONGEST {
                return fail("the expression is too long", self.tok.start);
            }
            if op == Op::Bin(BinOp::Exp) && matches!(left.kind, Ex::Unary(..) | Ex::Await(_)) {
                return self.unexpected("this needs parentheses before **");
            }
            if let Op::Log(op) = op {
                let kind = if op == LogOp::Coalesce { 1 } else { 2 };
                if mixed | kind == 3 {
                    return self.unexpected("?? needs parentheses beside && and ||");
                }
                mixed |= kind;
            }
            self.next()?;
            // ** binds to the right.
            let right = self.binary(if op == Op::Bin(BinOp::Exp) {
                power
            } else {
                power + 1
            })?;
            if let (Op::Log(op), Ex::Logical(inner, ..)) = (op, &right.kind) {
                if (op == LogOp::Coalesce) != (*inner == LogOp::Coalesce) {
                    return fail("?? needs parentheses beside && and ||", right.pos);
                }
            }
            let pos = left.pos;
            let (a, b) = (Box::new(left), Box::new(right));
            left = Expr {
                pos,
                kind: match op {
                    Op::Bin(op) => Ex::Binary(op, a, b),
                    Op::Log(op) => Ex::Logical(op, a, b),
                },
            };
        }
    }
    fn binary_op(&self) -> Option<(Op, u8)> {
        let p = match self.tok.tok {
            Tok::P(p) => p,
            Tok::Name(names::r#in) if !self.ctx.no_in && !self.tok.escaped => {
                return Some((Op::Bin(BinOp::In), 7))
            }
            Tok::Name(names::instanceof) if !self.tok.escaped => {
                return Some((Op::Bin(BinOp::InstanceOf), 7))
            }
            _ => return None,
        };
        let bin = |op, power| Some((Op::Bin(op), power));
        match p {
            P::Coalesce => Some((Op::Log(LogOp::Coalesce), 1)),
            P::OrOr => Some((Op::Log(LogOp::Or), 1)),
            P::AndAnd => Some((Op::Log(LogOp::And), 2)),
            P::Or => bin(BinOp::Or, 3),
            P::Xor => bin(BinOp::Xor, 4),
            P::And => bin(BinOp::And, 5),
            P::Eq => bin(BinOp::Eq, 6),
            P::Ne => bin(BinOp::Ne, 6),
            P::StrictEq => bin(BinOp::StrictEq, 6),
            P::StrictNe => bin(BinOp::StrictNe, 6),
            P::Lt => bin(BinOp::Lt, 7),
            P::Gt => bin(BinOp::Gt, 7),
            P::Le => bin(BinOp::Le, 7),
            P::Ge => bin(BinOp::Ge, 7),
            P::Shl => bin(BinOp::Shl, 8),
            P::Shr => bin(BinOp::Shr, 8),
            P::UShr => bin(BinOp::UShr, 8),
            P::Add => bin(BinOp::Add, 9),
            P::Sub => bin(BinOp::Sub, 9),
            P::Mul => bin(BinOp::Mul, 10),
            P::Div => bin(BinOp::Div, 10),
            P::Mod => bin(BinOp::Mod, 10),
            P::Exp => bin(BinOp::Exp, 11),
            _ => None,
        }
    }
    fn unary(&mut self) -> Parsed<Expr> {
        self.deeper(Self::unary_inner)
    }
    fn note_await(&mut self) -> Parsed<()> {
        if self.ctx.params {
            return fail("parameters cannot await", self.tok.start);
        }
        if self.ctx.awaits && !self.ctx.returns {
            self.is_async = true;
        }
        Ok(())
    }
    fn unary_inner(&mut self) -> Parsed<Expr> {
        let pos = self.tok.start;
        let op = match self.tok.tok {
            Tok::P(P::Sub) => UnOp::Neg,
            Tok::P(P::Add) => UnOp::Plus,
            Tok::P(P::Not) => UnOp::Not,
            Tok::P(P::Tilde) => UnOp::BitNot,
            Tok::P(p @ (P::Inc | P::Dec)) => {
                self.next()?;
                let target = self.unary()?;
                return self.update(target, true, p == P::Inc, pos);
            }
            Tok::Name(name) if !self.tok.escaped => match name {
                names::r#typeof => UnOp::TypeOf,
                names::void => UnOp::Void,
                names::delete => UnOp::Delete,
                names::r#await if self.ctx.awaits => {
                    self.note_await()?;
                    self.next()?;
                    let value = Box::new(self.unary()?);
                    return Ok(Expr {
                        pos,
                        kind: Ex::Await(value),
                    });
                }
                _ => return self.postfix(),
            },
            _ => return self.postfix(),
        };
        self.next()?;
        let value = self.unary()?;
        if op == UnOp::Delete {
            let mut at = &value;
            loop {
                match &at.kind {
                    Ex::Paren(inner) | Ex::Chain(inner) => at = inner,
                    Ex::Name(_) if self.ctx.strict => {
                        return fail("strict code cannot delete a variable", pos)
                    }
                    Ex::Private(..) => return fail("a private name cannot be deleted", pos),
                    _ => break,
                }
            }
        }
        if let (UnOp::Neg, Ex::Num(n)) = (op, &value.kind) {
            let n = -n;
            // `-1 ** 2` is an error, which `Ex::Num` would hide.
            if !self.is(P::Exp) {
                return Ok(Expr {
                    pos,
                    kind: Ex::Num(n),
                });
            }
        }
        Ok(Expr {
            pos,
            kind: Ex::Unary(op, Box::new(value)),
        })
    }
    fn update(&mut self, target: Expr, first: bool, adds: bool, pos: u32) -> Parsed<Expr> {
        let at = target.pos;
        let target = match self.to_target(target)? {
            Pat::Name(name, pos) => Expr {
                pos,
                kind: Ex::Name(name),
            },
            Pat::Expr(e) => e,
            _ => return fail("this cannot be assigned to", at),
        };
        Ok(Expr {
            pos,
            kind: Ex::Update(first, adds, Box::new(target)),
        })
    }
    fn postfix(&mut self) -> Parsed<Expr> {
        let e = self.left_side()?;
        if (self.is(P::Inc) || self.is(P::Dec)) && !self.tok.newline {
            let adds = self.is(P::Inc);
            let pos = e.pos;
            let e = self.update(e, false, adds, pos)?;
            self.next()?;
            return Ok(e);
        }
        Ok(e)
    }
    fn arguments(&mut self) -> Parsed<Args> {
        self.expect(P::LParen)?;
        let outer = std::mem::replace(&mut self.ctx.no_in, false);
        let mut args = vec![];
        while !self.is(P::RParen) {
            if self.eat(P::Ellipsis)? {
                args.push(Elem::Spread(self.assignment()?));
            } else {
                args.push(Elem::One(self.assignment()?));
            }
            if !self.is(P::RParen) {
                self.expect(P::Comma)?;
            }
        }
        self.ctx.no_in = outer;
        self.next()?;
        Ok(args)
    }
    fn new_expression(&mut self) -> Parsed<Expr> {
        let pos = self.tok.start;
        self.next()?;
        if self.eat(P::Dot)? {
            if !self.word(names::target) {
                return self.unexpected("expected target");
            }
            if !self.ctx.new_target {
                return fail("new.target stands only in a function", pos);
            }
            self.next()?;
            return Ok(Expr {
                pos,
                kind: Ex::NewTarget,
            });
        }
        let callee = if self.word(names::new) {
            self.deeper(Self::new_expression)?
        } else {
            if self.word(names::import) && self.peek()?.tok != Tok::P(P::Dot) {
                return self.unexpected("import() cannot be constructed");
            }
            if self.word(names::super_) && self.peek()?.tok != Tok::P(P::LParen) {
                self.super_expression()?
            } else {
                self.primary()?
            }
        };
        let callee = self.members(callee, false)?;
        if self.is(P::OptionalDot) {
            return self.unexpected("new does not go with ?.");
        }
        let args = if self.is(P::LParen) {
            self.arguments()?
        } else {
            vec![]
        };
        Ok(Expr {
            pos,
            kind: Ex::New(Box::new(callee), args),
        })
    }
    fn left_side(&mut self) -> Parsed<Expr> {
        let first = if self.word(names::new) {
            self.new_expression()?
        } else if self.word(names::super_) {
            self.super_expression()?
        } else {
            let pos = self.tok.start;
            let is_async = self.word(names::r#async) && !self.tok.escaped;
            let first = self.primary()?;
            // `async (...)` is a call, unless an arrow follows.
            if is_async
                && matches!(first.kind, Ex::Name(_))
                && self.is(P::LParen)
                && !self.tok.newline
            {
                let outer = (self.cover.take(), self.protos.take());
                let args = self.cover_arguments()?;
                if self.is(P::Arrow) && !self.tok.newline {
                    return self.found_arrow(pos);
                }
                self.check_cover()?;
                (self.cover, self.protos) = outer;
                let call = Expr {
                    pos,
                    kind: Ex::Call(Box::new(first), args, false),
                };
                return self.members(call, true);
            }
            first
        };
        self.members(first, true)
    }
    /// An arrow function begins here. `assignment_inner` reads it again, with its parameters.
    fn found_arrow(&mut self, pos: u32) -> Parsed<Expr> {
        if self.begin == pos {
            self.arrows.push(pos);
        }
        fail("an arrow function needs parentheses here", pos)
    }
    /// Arguments that may still turn out to be parameters.
    fn cover_arguments(&mut self) -> Parsed<Args> {
        self.next()?;
        let outer = std::mem::replace(&mut self.ctx.no_in, false);
        let mut args = vec![];
        while !self.is(P::RParen) {
            if self.eat(P::Ellipsis)? {
                args.push(Elem::Spread(self.assignment_cover()?));
            } else {
                args.push(Elem::One(self.assignment_cover()?));
            }
            if !self.is(P::RParen) {
                self.expect(P::Comma)?;
            }
        }
        self.ctx.no_in = outer;
        self.next()?;
        Ok(args)
    }
    fn super_expression(&mut self) -> Parsed<Expr> {
        let pos = self.tok.start;
        self.next()?;
        if self.is(P::LParen) {
            if !self.ctx.super_call {
                return fail(
                    "super() stands only in the constructor of a derived class",
                    pos,
                );
            }
            let args = self.arguments()?;
            return Ok(Expr {
                pos,
                kind: Ex::SuperCall(args),
            });
        }
        if !self.ctx.super_member {
            return fail("super stands only in a method", pos);
        }
        let at = self.tok.end;
        if self.eat(P::Dot)? {
            let Tok::Name(name) = self.tok.tok else {
                return self.unexpected("expected a name");
            };
            self.next()?;
            return Ok(Expr {
                pos: at,
                kind: Ex::SuperMember(name),
            });
        }
        self.expect(P::LBracket)?;
        let key = self.expression()?;
        self.expect(P::RBracket)?;
        Ok(Expr {
            pos: at,
            kind: Ex::SuperIndex(Box::new(key)),
        })
    }
    /// Members, calls, and templates that follow an expression.
    fn members(&mut self, mut e: Expr, calls: bool) -> Parsed<Expr> {
        let mut chain = false;
        let mut count = 0;
        loop {
            count += 1;
            if count > LONGEST_CHAIN {
                return fail("the expression is too long", self.tok.start);
            }
            let mut optional = false;
            if self.is(P::OptionalDot) && calls {
                self.next()?;
                chain = true;
                optional = true;
                if let Tok::Template(..) = self.tok.tok {
                    return self.unexpected("a template cannot follow ?.");
                }
            }
            let pos = self.tok.start;
            let kind = match self.tok.tok {
                Tok::P(P::LParen) if calls => {
                    let pos = e.pos;
                    self.check_cover()?;
                    self.evals |= matches!(bare(&e).kind, Ex::Name(names::eval)) && !optional;
                    let args = self.arguments()?;
                    e = Expr {
                        pos,
                        kind: Ex::Call(Box::new(e), args, optional),
                    };
                    continue;
                }
                Tok::P(P::LBracket) => {
                    self.next()?;
                    let key = self.expression()?;
                    self.expect(P::RBracket)?;
                    Ex::Index(Box::new(e), Box::new(key), optional)
                }
                Tok::Template(cooked, raw, last) => {
                    if chain {
                        return self.unexpected("a template cannot follow ?.");
                    }
                    let (texts, values) = self.template(cooked, raw, last)?;
                    Ex::Tagged(Box::new(e), texts, values)
                }
                Tok::P(P::Dot) => {
                    self.next()?;
                    self.member_name(e, false)?
                }
                Tok::Name(_) | Tok::Private(_) if optional => self.member_name(e, true)?,
                _ if optional => return self.unexpected("expected a name after ?."),
                _ => break,
            };
            let pos = match kind {
                Ex::Member(..) | Ex::Private(..) => self.last_start(pos),
                _ => pos,
            };
            e = Expr { pos, kind };
        }
        if chain {
            let pos = e.pos;
            e = Expr {
                pos,
                kind: Ex::Chain(Box::new(e)),
            };
        }
        Ok(e)
    }
    /// The place of a member's name, one after the dot.
    fn last_start(&self, pos: u32) -> u32 {
        if self.lex.src.get(pos as usize) == Some(b'.'.into()) {
            pos + 1
        } else {
            pos
        }
    }
    fn member_name(&mut self, e: Expr, optional: bool) -> Parsed<Ex> {
        let kind = match self.tok.tok {
            Tok::Name(name) => Ex::Member(Box::new(e), name, optional),
            Tok::Private(name) => {
                let name = self.private_name(name);
                Ex::Private(Box::new(e), name, optional)
            }
            _ => return self.unexpected("expected a name"),
        };
        self.next()?;
        Ok(kind)
    }
    /// The rest of a template, which begins at its first part.
    #[allow(clippy::type_complexity)]
    fn template(
        &mut self,
        cooked: Option<StrId>,
        raw: StrId,
        last: bool,
    ) -> Parsed<(Vec<(Option<StrId>, StrId)>, Vec<Expr>)> {
        let mut texts = vec![(cooked, raw)];
        let mut values = vec![];
        let mut ends = last;
        while !ends {
            self.next()?;
            values.push(self.expression()?);
            if !self.is(P::RBrace) {
                return self.unexpected("expected '}'");
            }
            self.lex.pos = self.tok.end as usize;
            let start = self.tok.start;
            let part = self.lex.template(self.heap)?;
            self.tok = Token {
                tok: part,
                start,
                end: self.lex.pos as u32,
                newline: false,
                escaped: false,
                octal: None,
            };
            let Tok::Template(cooked, raw, last) = part else {
                break;
            };
            texts.push((cooked, raw));
            ends = last;
        }
        self.next()?;
        Ok((texts, values))
    }
    fn primary(&mut self) -> Parsed<Expr> {
        let pos = self.tok.start;
        let at = |kind| Ok(Expr { pos, kind });
        match self.tok.tok {
            Tok::Num(n) => {
                self.octal(&self.tok)?;
                self.next()?;
                at(Ex::Num(n))
            }
            Tok::Big(s) => {
                self.next()?;
                at(Ex::Big(s))
            }
            Tok::Str(s) => {
                self.octal(&self.tok)?;
                self.next()?;
                at(Ex::Str(s))
            }
            Tok::Template(cooked, raw, last) => {
                let (texts, values) = self.template(cooked, raw, last)?;
                let mut out = vec![];
                for (text, _) in texts {
                    match text {
                        Some(text) => out.push(text),
                        None => return fail("a template has an escape that is not valid", pos),
                    }
                }
                at(Ex::Template(out, values))
            }
            Tok::P(P::LParen) => self.parenthesized(),
            Tok::P(P::LBracket) => self.array(),
            Tok::P(P::LBrace) => self.object(),
            Tok::P(P::Div | P::DivAssign) => {
                let (body, flags) = self.lex.regexp(self.heap, pos)?;
                let text = self.heap.str(body);
                let options = self.heap.str(flags);
                if let Err(why) = regexp::check(&text, &options, self.heap.left().max(1 << 16)) {
                    return fail(format!("in a regular expression, {why}"), pos);
                }
                self.tok.end = self.lex.pos as u32;
                self.next()?;
                at(Ex::RegExp(body, flags))
            }
            Tok::Name(name) if !self.tok.escaped => match name {
                names::null => {
                    self.next()?;
                    at(Ex::Null)
                }
                names::r#true | names::r#false => {
                    self.next()?;
                    at(Ex::Bool(name == names::r#true))
                }
                names::this => {
                    self.next()?;
                    at(Ex::This)
                }
                names::function => {
                    let f = self.function(true, false)?;
                    at(Ex::Function(Box::new(f)))
                }
                names::class => {
                    let class = self.class(false, false)?;
                    at(Ex::Class(Box::new(class)))
                }
                names::r#async if self.is_async_function()? => {
                    let f = self.function(true, false)?;
                    at(Ex::Function(Box::new(f)))
                }
                names::import => self.import_expression(),
                names::super_ => self.unexpected("super needs a member or a call"),
                names::new => self.new_expression(),
                _ => self.name_expression(),
            },
            Tok::Name(_) => self.name_expression(),
            _ => self.unexpected("expected an expression"),
        }
    }
    fn name_expression(&mut self) -> Parsed<Expr> {
        let Tok::Name(name) = self.tok.tok else {
            return self.unexpected("expected a name");
        };
        let pos = self.tok.start;
        self.check_name(name, pos, false)?;
        self.next()?;
        Ok(Expr {
            pos,
            kind: Ex::Name(name),
        })
    }
    fn import_expression(&mut self) -> Parsed<Expr> {
        let pos = self.tok.start;
        self.next()?;
        if self.eat(P::Dot)? {
            if !self.word(names::meta) {
                return self.unexpected("expected meta");
            }
            if !self.ctx.module {
                return fail("import.meta stands only in a module", pos);
            }
            self.next()?;
            return Ok(Expr {
                pos,
                kind: Ex::ImportMeta,
            });
        }
        self.expect(P::LParen)?;
        let outer = std::mem::replace(&mut self.ctx.no_in, false);
        let specifier = Box::new(self.assignment()?);
        let mut options = None;
        if self.eat(P::Comma)? && !self.is(P::RParen) {
            options = Some(Box::new(self.assignment()?));
            self.eat(P::Comma)?;
        }
        self.ctx.no_in = outer;
        self.expect(P::RParen)?;
        Ok(Expr {
            pos,
            kind: Ex::Import(specifier, options),
        })
    }
    fn parenthesized(&mut self) -> Parsed<Expr> {
        let pos = self.tok.start;
        self.next()?;
        // Only parameters look like `()` and `(...`.
        let mut sure = self.is(P::RParen) || self.is(P::Ellipsis);
        let mut inner = None;
        if !sure {
            let outer = std::mem::replace(&mut self.ctx.no_in, false);
            let covers = (self.cover.take(), self.protos.take());
            let mut list = vec![self.assignment_cover()?];
            while self.eat(P::Comma)? {
                if self.is(P::RParen) || self.is(P::Ellipsis) {
                    sure = true;
                    break;
                }
                list.push(self.assignment_cover()?);
            }
            self.ctx.no_in = outer;
            if !sure {
                self.expect(P::RParen)?;
                sure = self.is(P::Arrow) && !self.tok.newline;
            }
            if !sure {
                self.check_cover()?;
            }
            (self.cover, self.protos) = covers;
            inner = Some(list);
        }
        if sure {
            return self.found_arrow(pos);
        }
        let mut list = inner.unwrap_or_default();
        let kind = if list.len() == 1 {
            list.pop().map(Box::new)
        } else {
            let pos = list[0].pos;
            Some(Box::new(Expr {
                pos,
                kind: Ex::Comma(list),
            }))
        };
        match kind {
            Some(e) => Ok(Expr {
                pos: e.pos,
                kind: Ex::Paren(e),
            }),
            None => self.unexpected("expected an expression"),
        }
    }
    fn array(&mut self) -> Parsed<Expr> {
        let pos = self.tok.start;
        self.next()?;
        let outer = std::mem::replace(&mut self.ctx.no_in, false);
        let mut elems = vec![];
        while !self.is(P::RBracket) {
            if self.eat(P::Comma)? {
                elems.push(Elem::Hole);
                continue;
            }
            let spread = self.eat(P::Ellipsis)?;
            let value = self.assignment_cover()?;
            elems.push(if spread {
                Elem::Spread(value)
            } else {
                Elem::One(value)
            });
            if !self.is(P::RBracket) {
                self.expect(P::Comma)?;
                if spread {
                    self.spread_commas.push(pos);
                }
            }
        }
        self.ctx.no_in = outer;
        self.next()?;
        Ok(Expr {
            pos,
            kind: Ex::Array(elems),
        })
    }
    fn prop_key(&mut self) -> Parsed<PropKey> {
        let tok = self.tok;
        let key = match tok.tok {
            Tok::Name(name) => PropKey::Name(name),
            Tok::Str(s) => {
                self.octal(&tok)?;
                self.key(s)
            }
            Tok::Num(n) => {
                self.octal(&tok)?;
                let text = crate::number::to_text(n);
                let s = self.heap.string(text);
                self.key(s)
            }
            Tok::Big(s) => self.key(s),
            Tok::P(P::LBracket) => {
                self.next()?;
                let outer = std::mem::replace(&mut self.ctx.no_in, false);
                let e = self.assignment()?;
                self.ctx.no_in = outer;
                if !self.is(P::RBracket) {
                    return self.unexpected("expected ]");
                }
                PropKey::Computed(e)
            }
            Tok::Private(name) => PropKey::Private(self.private_name(name)),
            _ => return self.unexpected("expected the name of a property"),
        };
        self.next()?;
        Ok(key)
    }
    fn key(&mut self, s: StrId) -> PropKey {
        match self.heap.key_of(s) {
            Key::Idx(n) => PropKey::Index(n),
            Key::Str(name) => PropKey::Name(name),
            Key::Sym(_) => PropKey::Name(s),
        }
    }
    fn object(&mut self) -> Parsed<Expr> {
        let pos = self.tok.start;
        self.next()?;
        let outer = std::mem::replace(&mut self.ctx.no_in, false);
        let mut props = vec![];
        let mut proto = false;
        while !self.is(P::RBrace) {
            if self.eat(P::Ellipsis)? {
                props.push(Prop::Spread(self.assignment_cover()?));
                if self.is(P::Comma) {
                    self.spread_commas.push(pos);
                }
            } else {
                let prop = self.property()?;
                if let Prop::Proto(e) = &prop {
                    if std::mem::replace(&mut proto, true) {
                        self.protos.get_or_insert(e.pos);
                    }
                }
                props.push(prop);
            }
            if !self.is(P::RBrace) {
                self.expect(P::Comma)?;
            }
        }
        self.ctx.no_in = outer;
        self.next()?;
        Ok(Expr {
            pos,
            kind: Ex::Object(props),
        })
    }
    /// Whether the token ends the name of a property, so that a word before it such as
    /// `get` is the name and not a modifier.
    fn ends_key(&self) -> bool {
        matches!(
            self.tok.tok,
            Tok::End | Tok::P(P::LParen | P::Comma | P::RBrace | P::Colon | P::Assign | P::Semi)
        )
    }
    fn property(&mut self) -> Parsed<Prop> {
        let tok = self.tok;
        let start = tok.start;
        if self.eat(P::Mul)? {
            let key = self.prop_key()?;
            self.no_private(&key, start)?;
            let f = self.method(FuncKind::Method, false, true, start)?;
            return Ok(Prop::Method(key, f));
        }
        let key = self.prop_key()?;
        self.no_private(&key, start)?;
        if let (Tok::Name(name), false, false) = (tok.tok, tok.escaped, self.ends_key()) {
            if name == names::get || name == names::set {
                let kind = if name == names::get {
                    FuncKind::Getter
                } else {
                    FuncKind::Setter
                };
                let key = self.prop_key()?;
                self.no_private(&key, start)?;
                let f = self.method(kind, false, false, start)?;
                return Ok(if name == names::get {
                    Prop::Getter(key, f)
                } else {
                    Prop::Setter(key, f)
                });
            }
            if name == names::r#async && !self.tok.newline {
                let generator = self.eat(P::Mul)?;
                let key = self.prop_key()?;
                self.no_private(&key, start)?;
                let f = self.method(FuncKind::Method, true, generator, start)?;
                return Ok(Prop::Method(key, f));
            }
        }
        if self.is(P::LParen) {
            let f = self.method(FuncKind::Method, false, false, start)?;
            return Ok(Prop::Method(key, f));
        }
        if self.eat(P::Colon)? {
            let value = self.assignment_cover()?;
            if matches!(key, PropKey::Name(names::__proto__)) {
                return Ok(Prop::Proto(value));
            }
            return Ok(Prop::Value(key, value));
        }
        let Tok::Name(name) = tok.tok else {
            return self.unexpected("expected ':'");
        };
        self.check_name(name, start, false)?;
        if self.is(P::Assign) {
            self.cover.get_or_insert(self.tok.start);
            self.next()?;
            let value = self.assignment()?;
            return Ok(Prop::ShortDefault(name, start, value));
        }
        Ok(Prop::Short(name, start))
    }
    fn no_private(&self, key: &PropKey, pos: u32) -> Parsed<()> {
        match key {
            PropKey::Private(_) => fail("a private name stands only in a class", pos),
            _ => Ok(()),
        }
    }

    // Functions.

    /// A declaration or an expression that begins with `function` or `async`.
    fn function(&mut self, expression: bool, default: bool) -> Parsed<Func> {
        let start = self.tok.start;
        let is_async = self.eat_word(names::r#async)?;
        self.next()?;
        let generator = self.eat(P::Mul)?;
        let mut name = None;
        if !self.is(P::LParen) {
            // The name of an expression belongs to the function itself.
            let outer = self.ctx;
            if expression {
                self.ctx.yields = generator;
                self.ctx.awaits = is_async;
                self.ctx.no_await = false;
                self.ctx.no_arguments = false;
            }
            name = Some(self.binding_name()?);
            self.ctx = outer;
        } else if !expression && !default {
            return self.unexpected("expected the name of the function");
        }
        let ctx = Ctx {
            strict: self.ctx.strict,
            module: self.ctx.module,
            yields: generator,
            awaits: is_async,
            new_target: true,
            returns: true,
            ..Ctx::default()
        };
        let mut f = self.function_rest(FuncKind::Normal, ctx, is_async, generator, start, name)?;
        f.expression = expression;
        Ok(f)
    }
    fn method(
        &mut self,
        kind: FuncKind,
        is_async: bool,
        generator: bool,
        start: u32,
    ) -> Parsed<Box<Func>> {
        let ctx = Ctx {
            strict: self.ctx.strict,
            module: self.ctx.module,
            yields: generator,
            awaits: is_async,
            new_target: true,
            returns: true,
            super_member: true,
            super_call: kind == FuncKind::Derived,
            ..Ctx::default()
        };
        let pos = self.tok.start;
        let f = self.function_rest(kind, ctx, is_async, generator, start, None)?;
        let count = f.params.len();
        match kind {
            FuncKind::Getter if count > 0 || f.rest.is_some() => {
                fail("a getter has no parameters", pos)
            }
            FuncKind::Setter if count != 1 || f.rest.is_some() => {
                fail("a setter has one parameter", pos)
            }
            _ => Ok(Box::new(f)),
        }
    }
    /// The parameters and the body.
    fn function_rest(
        &mut self,
        kind: FuncKind,
        ctx: Ctx,
        is_async: bool,
        generator: bool,
        start: u32,
        name: Option<(Name, u32)>,
    ) -> Parsed<Func> {
        let outer = std::mem::replace(&mut self.ctx, ctx);
        let labels = std::mem::take(&mut self.labels);
        let vars = std::mem::take(&mut self.vars);
        let evals = std::mem::take(&mut self.evals);
        let covers = (self.cover.take(), self.protos.take());
        let from = self.mark();
        let mut f = Func {
            name: name.map(|n| n.0),
            kind,
            is_async,
            generator,
            strict: ctx.strict,
            params: vec![],
            rest: None,
            body: vec![],
            concise: false,
            start,
            end: 0,
            vars: vec![],
            evals: false,
            expression: true,
            scope: 0,
            body_scope: 0,
        };
        loop {
            self.ctx.params = true;
            self.expect(P::LParen)?;
            self.parameters(&mut f)?;
            self.ctx.params = false;
            if !self.is(P::LBrace) {
                return self.unexpected("expected {");
            }
            let body = self.mark();
            self.next()?;
            if self.directives(!f.simple())? && !self.ctx.strict {
                // Read it again as strict code, from the parameters on.
                self.ctx.strict = true;
                self.back(&from);
                (f.params, f.rest) = (vec![], None);
                continue;
            }
            self.back(&body);
            break;
        }
        if let Some((name, pos)) = name {
            if self.ctx.strict {
                self.check_strict_name(name, pos)?;
            }
        }
        f.strict = self.ctx.strict;
        self.next()?;
        f.body = self.statements_to(Tok::P(P::RBrace))?;
        f.end = self.tok.end;
        self.check_params(&f)?;
        f.vars = std::mem::replace(&mut self.vars, vars);
        f.evals = std::mem::replace(&mut self.evals, evals);
        self.labels = labels;
        self.ctx = outer;
        (self.cover, self.protos) = covers;
        // The token after the body belongs to the code around it.
        self.next()?;
        Ok(f)
    }
    fn check_strict_name(&self, name: Name, pos: u32) -> Parsed<()> {
        if names::is_strict_reserved(name)
            || name == names::eval
            || name == names::arguments
            || name == names::r#yield
        {
            return fail("strict code cannot use this name", pos);
        }
        Ok(())
    }
    /// Parameters up to the closing parenthesis.
    fn parameters(&mut self, f: &mut Func) -> Parsed<()> {
        while !self.is(P::RParen) {
            if self.eat(P::Ellipsis)? {
                f.rest = Some(self.binding()?);
                break;
            }
            f.params.push(self.binding_elem()?);
            if !self.is(P::RParen) {
                self.expect(P::Comma)?;
            }
        }
        self.expect(P::RParen)
    }
    /// No name twice, except in a sloppy function with simple parameters.
    fn check_params(&self, f: &Func) -> Parsed<()> {
        if !f.strict && f.simple() && f.kind == FuncKind::Normal {
            return Ok(());
        }
        let mut names = vec![];
        f.params.iter().for_each(|p| names_of(&p.pat, &mut names));
        f.rest.iter().for_each(|p| names_of(p, &mut names));
        names.sort_unstable_by_key(|n| n.0);
        match names.windows(2).find(|pair| pair[0].0 == pair[1].0) {
            Some(pair) => fail("two parameters have the same name", pair[1].1),
            None => Ok(()),
        }
    }
    /// An arrow function, from its parameters on. `start` is where `async` is, if it is.
    fn arrow(&mut self, start: u32, is_async: bool) -> Parsed<Expr> {
        let outer = self.ctx;
        let covers = (self.cover.take(), self.protos.take());
        let vars = std::mem::take(&mut self.vars);
        let evals = std::mem::take(&mut self.evals);
        let labels = std::mem::take(&mut self.labels);
        let from = self.mark();
        let mut f = Func {
            name: None,
            kind: FuncKind::Arrow,
            is_async,
            generator: false,
            strict: self.ctx.strict,
            params: vec![],
            rest: None,
            body: vec![],
            concise: false,
            start,
            end: 0,
            vars: vec![],
            evals: false,
            expression: true,
            scope: 0,
            body_scope: 0,
        };
        loop {
            self.ctx.params = true;
            self.ctx.awaits |= is_async;
            self.ctx.no_in = false;
            if self.eat(P::LParen)? {
                self.parameters(&mut f)?;
            } else {
                let (name, pos) = self.binding_name()?;
                f.params.push(PatElem {
                    pat: Pat::Name(name, pos),
                    default: None,
                });
            }
            if self.tok.newline {
                return self.unexpected("=> stands on the line of the parameters");
            }
            self.expect(P::Arrow)?;
            self.ctx = Ctx {
                strict: self.ctx.strict,
                params: false,
                yields: false,
                awaits: is_async,
                no_await: false,
                returns: true,
                ..outer
            };
            if !self.is(P::LBrace) {
                self.ctx.no_in = outer.no_in;
                f.concise = true;
                let value = self.assignment()?;
                f.end = self.last;
                f.body.push(Stmt {
                    pos: value.pos,
                    kind: St::Return(Some(value)),
                });
                break;
            }
            self.ctx.no_in = false;
            let body = self.mark();
            self.next()?;
            if self.directives(!f.simple())? && !self.ctx.strict {
                self.ctx = outer;
                self.ctx.strict = true;
                self.back(&from);
                (f.params, f.rest) = (vec![], None);
                continue;
            }
            self.back(&body);
            self.next()?;
            f.body = self.statements_to(Tok::P(P::RBrace))?;
            f.end = self.tok.end;
            break;
        }
        f.strict = self.ctx.strict;
        self.check_params(&f)?;
        f.vars = std::mem::replace(&mut self.vars, vars);
        f.evals = std::mem::replace(&mut self.evals, evals);
        self.labels = labels;
        self.ctx = outer;
        (self.cover, self.protos) = covers;
        if !f.concise {
            self.next()?;
        }
        Ok(Expr {
            pos: start,
            kind: Ex::Function(Box::new(f)),
        })
    }

    // Classes.

    fn hidden_name(&mut self, what: &str) -> Name {
        self.hidden += 1;
        let name = format!("%{what} {}", self.hidden);
        self.heap.intern(name.as_str())
    }
    fn synthetic(&self, body: Vec<Stmt>, pos: u32) -> Box<Func> {
        Box::new(Func {
            name: None,
            kind: FuncKind::Fields,
            is_async: false,
            generator: false,
            strict: true,
            params: vec![],
            rest: None,
            body,
            concise: false,
            start: pos,
            end: pos,
            vars: vec![],
            evals: false,
            expression: true,
            scope: 0,
            body_scope: 0,
        })
    }
    fn class(&mut self, declaration: bool, default: bool) -> Parsed<Class> {
        let start = self.tok.start;
        let outer = self.ctx;
        self.next()?;
        self.ctx.strict = true;
        let mut name = None;
        let named = matches!(self.tok.tok, Tok::Name(n) if n != names::extends || self.tok.escaped);
        if named {
            name = Some(self.binding_name()?.0);
        } else if declaration && !default {
            return self.unexpected("expected the name of the class");
        }
        let covers = (self.cover.take(), self.protos.take());
        let mut parent = None;
        if self.eat_word(names::extends)? {
            parent = Some(self.left_side()?);
            self.check_cover()?;
        }
        self.expect(P::LBrace)?;
        let mut class = Class {
            name,
            parent,
            constructor: None,
            members: vec![],
            fields: None,
            statics: None,
            hidden: vec![],
            start,
            end: 0,
            scope: 0,
        };
        let mut privates: Vec<(Name, u8, bool)> = vec![];
        let (mut methods, mut fields, mut statics) = (vec![], vec![], vec![]);
        while !self.is(P::RBrace) {
            if self.eat(P::Semi)? {
                continue;
            }
            self.member(
                &mut class,
                &mut privates,
                &mut methods,
                &mut fields,
                &mut statics,
            )?;
        }
        class.end = self.tok.end;
        if !methods.is_empty() || !fields.is_empty() {
            methods.append(&mut fields);
            class.fields = Some(self.synthetic(methods, start));
        }
        if !statics.is_empty() {
            class.statics = Some(self.synthetic(statics, start));
        }
        for (name, ..) in privates {
            if !class.hidden.contains(&name) {
                class.hidden.push(name);
            }
        }
        self.ctx = outer;
        (self.cover, self.protos) = covers;
        self.next()?;
        Ok(class)
    }
    fn member(
        &mut self,
        class: &mut Class,
        privates: &mut Vec<(Name, u8, bool)>,
        methods: &mut Vec<Stmt>,
        fields: &mut Vec<Stmt>,
        statics: &mut Vec<Stmt>,
    ) -> Parsed<()> {
        let mut start = self.tok.start;
        let mut is_static = false;
        let mut tok = self.tok;
        let mut key = None;
        if self.word(names::r#static) {
            self.next()?;
            if self.is(P::LBrace) {
                let block = self.static_block(start)?;
                statics.push(Stmt {
                    pos: start,
                    kind: St::StaticBlock(block),
                });
                return Ok(());
            }
            if self.ends_key() {
                key = Some(PropKey::Name(names::r#static));
            } else {
                is_static = true;
                start = self.tok.start;
                tok = self.tok;
            }
        }
        let mut is_async = false;
        let mut generator = false;
        let mut kind = FuncKind::Method;
        if key.is_none() && self.eat(P::Mul)? {
            generator = true;
        } else if let (None, Tok::Name(name), false) = (&key, tok.tok, tok.escaped) {
            if [names::get, names::set, names::r#async].contains(&name) {
                self.next()?;
                let alone = self.ends_key()
                    || self.is(P::Mul) && name != names::r#async
                    || self.tok.newline && name == names::r#async;
                if alone || self.tok.newline && self.is(P::Mul) {
                    key = Some(PropKey::Name(name));
                } else if name == names::r#async {
                    is_async = true;
                    generator = self.eat(P::Mul)?;
                } else if name == names::get {
                    kind = FuncKind::Getter;
                } else {
                    kind = FuncKind::Setter;
                }
            }
        }
        let pos = self.tok.start;
        let key = match key {
            Some(key) => key,
            None => self.prop_key()?,
        };
        let is_constructor = matches!(key, PropKey::Name(names::constructor));
        if matches!(key, PropKey::Private(names::hash_constructor)) {
            return fail("a private name cannot be #constructor", pos);
        }
        if self.is(P::LParen) {
            if is_static && matches!(key, PropKey::Name(names::prototype)) {
                return fail("a static method cannot be called prototype", pos);
            }
            if is_constructor && !is_static {
                if generator || is_async || kind != FuncKind::Method {
                    return fail("the constructor is an ordinary method", pos);
                }
                if class.constructor.is_some() {
                    return fail("a class has one constructor", pos);
                }
                let kind = if class.parent.is_some() {
                    FuncKind::Derived
                } else {
                    FuncKind::Base
                };
                class.constructor = Some(self.method(kind, false, false, start)?);
                return Ok(());
            }
            let f = self.method(kind, is_async, generator, start)?;
            let mut hidden = None;
            if let PropKey::Private(name) = key {
                let part = match kind {
                    FuncKind::Getter => 1,
                    FuncKind::Setter => 2,
                    _ => 3,
                };
                self.add_private(privates, name, part, is_static, pos)?;
                if !is_static {
                    let at = self.hidden_name("method");
                    class.hidden.push(at);
                    hidden = Some(at);
                    methods.push(Stmt {
                        pos,
                        kind: St::PrivateMethod(name, at, part % 3),
                    });
                }
            }
            class.members.push(Member {
                key,
                is_static,
                kind: match kind {
                    FuncKind::Getter => MemberKind::Getter(f),
                    FuncKind::Setter => MemberKind::Setter(f),
                    _ => MemberKind::Method(f),
                },
                hidden,
                pos,
            });
            return Ok(());
        }
        if generator || is_async || kind != FuncKind::Method {
            return self.unexpected("expected (");
        }
        let is_prototype = matches!(key, PropKey::Name(names::prototype));
        if is_constructor || is_static && is_prototype {
            return fail("a field cannot have this name", pos);
        }
        let key = match key {
            PropKey::Private(name) => {
                self.add_private(privates, name, 3, is_static, pos)?;
                key
            }
            PropKey::Computed(e) => {
                let at = self.hidden_name("key");
                class.hidden.push(at);
                class.members.push(Member {
                    key: PropKey::Computed(e),
                    is_static,
                    kind: MemberKind::FieldKey(at),
                    hidden: None,
                    pos,
                });
                PropKey::Computed(Expr {
                    pos,
                    kind: Ex::Name(at),
                })
            }
            key => key,
        };
        let mut value = None;
        if self.eat(P::Assign)? {
            let outer = self.ctx;
            self.ctx = Ctx {
                strict: true,
                module: outer.module,
                new_target: true,
                super_member: true,
                no_arguments: true,
                // A field is a function of its own, where `await` is but a name.
                no_await: outer.no_await,
                ..Ctx::default()
            };
            value = Some(self.assignment()?);
            self.ctx = outer;
        }
        self.semicolon()?;
        let field = Stmt {
            pos,
            kind: St::Field(key, value),
        };
        if is_static {
            statics.push(field)
        } else {
            fields.push(field)
        }
        Ok(())
    }
    /// Refuse a private name that is there, unless one is a getter and one a setter.
    fn add_private(
        &self,
        privates: &mut Vec<(Name, u8, bool)>,
        name: Name,
        part: u8,
        is_static: bool,
        pos: u32,
    ) -> Parsed<()> {
        let clash = |p: &(Name, u8, bool)| p.0 == name && (p.1 & part != 0 || p.2 != is_static);
        if privates.iter().any(clash) {
            return fail("a class has this private name twice", pos);
        }
        privates.push((name, part, is_static));
        Ok(())
    }
    fn static_block(&mut self, start: u32) -> Parsed<Box<Func>> {
        let ctx = Ctx {
            strict: true,
            module: self.ctx.module,
            new_target: true,
            super_member: true,
            no_arguments: true,
            no_await: true,
            ..Ctx::default()
        };
        let outer = std::mem::replace(&mut self.ctx, ctx);
        let labels = std::mem::take(&mut self.labels);
        let vars = std::mem::take(&mut self.vars);
        let evals = std::mem::take(&mut self.evals);
        self.next()?;
        let body = self.statements_to(Tok::P(P::RBrace))?;
        let mut f = self.synthetic(body, start);
        f.end = self.tok.end;
        f.vars = std::mem::replace(&mut self.vars, vars);
        f.evals = std::mem::replace(&mut self.evals, evals);
        self.labels = labels;
        self.ctx = outer;
        self.next()?;
        Ok(f)
    }

    /// The parameters and the body that the `Function` constructor was given, each on its
    /// own, so that neither can end the other.
    pub fn check_parts(heap: &mut Heap, params: JsStr, body: JsStr, ctx: Ctx) -> Parsed<()> {
        let mut parser = Parser::new(
            heap,
            params,
            Ctx {
                params: true,
                ..ctx
            },
        )?;
        while parser.tok.tok != Tok::End {
            if parser.eat(P::Ellipsis)? {
                parser.binding()?;
                break;
            }
            parser.binding_elem()?;
            if parser.tok.tok != Tok::End {
                parser.expect(P::Comma)?;
            }
        }
        if parser.tok.tok != Tok::End {
            return parser.unexpected("expected the end of the parameters");
        }
        let mut parser = Parser::new(heap, body, ctx)?;
        let start = parser.mark();
        parser.ctx.strict |= parser.directives(false)?;
        parser.back(&start);
        parser.statements_to(Tok::End)?;
        Ok(())
    }
    /// One function expression and nothing after it.
    pub fn only_function(mut self) -> Parsed<Func> {
        let f = self.function(true, false)?;
        if self.tok.tok != Tok::End {
            return self.unexpected("expected the end of the function");
        }
        Ok(f)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Op {
    Bin(BinOp),
    Log(LogOp),
}
/// `await import(specifier, { with: { ... } })`, for an import in a line of a prompt.
fn await_import(request: Request, pos: u32) -> Expr {
    let at = |kind: Ex| Expr { pos, kind };
    let pair = |name: StrId, value: Expr| Prop::Value(PropKey::Name(name), value);
    let list = request.attributes.into_iter();
    let list: Vec<_> = list.map(|(name, v)| pair(name, at(Ex::Str(v)))).collect();
    let options = (!list.is_empty()).then(|| {
        let with = at(Ex::Object(list));
        Box::new(at(Ex::Object(vec![pair(names::with, with)])))
    });
    let specifier = Box::new(at(Ex::Str(request.specifier)));
    at(Ex::Await(Box::new(at(Ex::Import(specifier, options)))))
}

fn assign_op(p: P) -> Option<AssignOp> {
    Some(match p {
        P::AddAssign => AssignOp::Bin(BinOp::Add),
        P::SubAssign => AssignOp::Bin(BinOp::Sub),
        P::MulAssign => AssignOp::Bin(BinOp::Mul),
        P::DivAssign => AssignOp::Bin(BinOp::Div),
        P::ModAssign => AssignOp::Bin(BinOp::Mod),
        P::ExpAssign => AssignOp::Bin(BinOp::Exp),
        P::ShlAssign => AssignOp::Bin(BinOp::Shl),
        P::ShrAssign => AssignOp::Bin(BinOp::Shr),
        P::UShrAssign => AssignOp::Bin(BinOp::UShr),
        P::AndAssign => AssignOp::Bin(BinOp::And),
        P::OrAssign => AssignOp::Bin(BinOp::Or),
        P::XorAssign => AssignOp::Bin(BinOp::Xor),
        P::AndAndAssign => AssignOp::Log(LogOp::And),
        P::OrOrAssign => AssignOp::Log(LogOp::Or),
        P::CoalesceAssign => AssignOp::Log(LogOp::Coalesce),
        _ => return None,
    })
}

/// The names that a pattern gives values to.
pub fn names_of(pat: &Pat, out: &mut Vec<(Name, u32)>) {
    match pat {
        Pat::Name(name, pos) => out.push((*name, *pos)),
        Pat::Expr(_) => {}
        Pat::Array(elems, rest, _) => {
            elems
                .iter()
                .flatten()
                .for_each(|e| names_of(&e.pat, &mut *out));
            rest.iter().for_each(|p| names_of(p, out));
        }
        Pat::Object(props, rest, _) => {
            props.iter().for_each(|(_, e)| names_of(&e.pat, &mut *out));
            rest.iter().for_each(|p| names_of(p, out));
        }
    }
}
