//! Patterns with groups, followed one character at a time. All the ways to
//! match go side by side, so a text that cannot match any more ends the work
//! where it is.
use super::Token;
use bu_bytes::Unit;

/// The first node, where a match starts.
const START: usize = 0;
/// The node of a match.
const END: usize = 1;

enum Node {
    /// A character, and what comes after it.
    One(Token, usize),
    /// Any text.
    Many(usize),
    /// One of several ways.
    Ways(Vec<usize>),
    /// Any text that a program does not match.
    Not(Box<Program>, usize),
    End,
}

pub struct Program {
    nodes: Vec<Node>,
    /// Whether a node, once it is reached, matches any text that follows.
    full: Vec<bool>,
}

/// The nodes that a text so far leads to.
#[derive(Clone)]
pub struct State {
    /// Those that take another character.
    on: Vec<usize>,
    seen: Vec<bool>,
    /// The programs whose match has to fail, with their nodes.
    inside: Vec<(usize, State)>,
    todo: Vec<usize>,
}

impl PartialEq for State {
    fn eq(&self, other: &Self) -> bool {
        self.seen == other.seen && self.inside == other.inside
    }
}

impl State {
    pub fn is_match(&self) -> bool {
        self.seen[END]
    }

    /// Whether no other text can match.
    pub fn is_dead(&self) -> bool {
        self.on.is_empty() && self.inside.is_empty()
    }

    fn clear(&mut self) {
        self.on.clear();
        self.seen.fill(false);
        self.inside.clear();
    }
}

impl Program {
    pub fn new(tokens: &[Token]) -> Self {
        Self::any_of(&[tokens])
    }

    fn any_of(options: &[&[Token]]) -> Self {
        let mut own = Self {
            nodes: vec![Node::Ways(Vec::new()), Node::End],
            full: Vec::new(),
        };
        let ways = options.iter().map(|tokens| own.add(tokens, END)).collect();
        own.nodes[START] = Node::Ways(ways);
        let full = (0..own.nodes.len()).map(|node| match own.nodes[node] {
            Node::Many(next) => {
                let mut state = own.nothing();
                own.reach(&mut state, next);
                state.is_match()
            }
            _ => false,
        });
        own.full = full.collect();
        own
    }

    /// Add the nodes of tokens that lead to `next`, and return the first.
    fn add(&mut self, tokens: &[Token], mut next: usize) -> usize {
        for token in tokens.iter().rev() {
            let node = match token {
                Token::Many => Node::Many(next),
                Token::Group { kind, options } => {
                    next = self.add_group(*kind, options, next);
                    continue;
                }
                token => Node::One(token.clone(), next),
            };
            next = self.push(node);
        }
        next
    }

    fn push(&mut self, node: Node) -> usize {
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    fn add_group(&mut self, kind: char, options: &[Vec<Token>], next: usize) -> usize {
        if kind == '!' {
            let options: Vec<_> = options.iter().map(Vec::as_slice).collect();
            return self.push(Node::Not(Box::new(Self::any_of(&options)), next));
        }
        let repeats = matches!(kind, '*' | '+');
        // Where each of the options leads: back to all of them, or on.
        let after = if repeats {
            self.push(Node::Ways(Vec::new()))
        } else {
            next
        };
        let mut ways: Vec<_> = options
            .iter()
            .map(|tokens| self.add(tokens, after))
            .collect();
        let first = if kind == '+' {
            Some(self.push(Node::Ways(ways.clone())))
        } else {
            None
        };
        if kind != '@' {
            ways.push(next);
        }
        if repeats {
            self.nodes[after] = Node::Ways(ways);
            return first.unwrap_or(after);
        }
        self.push(Node::Ways(ways))
    }

    fn nothing(&self) -> State {
        State {
            on: Vec::new(),
            seen: vec![false; self.nodes.len()],
            inside: Vec::new(),
            todo: Vec::new(),
        }
    }

    pub fn start(&self) -> State {
        let mut state = self.nothing();
        self.reach(&mut state, START);
        state
    }

    /// Let another match start where the state is.
    pub fn begin(&self, state: &mut State) {
        self.reach(state, START);
    }

    /// Whether any text that follows matches as well.
    pub fn is_full(&self, state: &State) -> bool {
        state.on.iter().any(|&node| self.full[node])
    }

    /// Put a node into a state, with those that need no character.
    fn reach(&self, state: &mut State, node: usize) {
        state.todo.push(node);
        while let Some(node) = state.todo.pop() {
            if std::mem::replace(&mut state.seen[node], true) {
                continue;
            }
            match &self.nodes[node] {
                Node::One(..) => state.on.push(node),
                Node::Many(next) => {
                    state.on.push(node);
                    state.todo.push(*next);
                }
                Node::Ways(ways) => state.todo.extend(ways),
                Node::Not(program, next) => {
                    let inside = program.start();
                    self.go_inside(state, node, inside, (program, *next));
                }
                Node::End => {}
            }
        }
    }

    /// Keep a state of a program whose match has to fail. What comes after it
    /// can start where there is none.
    fn go_inside(
        &self,
        state: &mut State,
        node: usize,
        inside: State,
        (program, next): (&Self, usize),
    ) {
        if program.is_full(&inside) {
            return;
        }
        if !inside.is_match() {
            state.todo.push(next);
        }
        let own = (node, inside);
        if !state.inside.contains(&own) {
            state.inside.push(own);
        }
    }

    /// Take a character. `next` is what the state becomes.
    pub fn step(&self, state: &State, unit: Unit, next: &mut State) {
        next.clear();
        for &node in &state.on {
            match &self.nodes[node] {
                Node::One(token, to) if token.matches(unit) => self.reach(next, *to),
                Node::Many(_) => self.reach(next, node),
                _ => {}
            }
        }
        for (node, inside) in &state.inside {
            let Node::Not(program, to) = &self.nodes[*node] else {
                continue;
            };
            let mut after = program.nothing();
            program.step(inside, unit, &mut after);
            self.go_inside(next, *node, after, (program, *to));
            while let Some(node) = next.todo.pop() {
                self.reach(next, node);
            }
        }
    }
}
