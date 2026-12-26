//! `[[ ... ]]`, as bash(1) describes it under Compound Commands and
//! Conditional Expressions.
use crate::{
    arith,
    ast::*,
    expand::Text,
    pattern::{Charset, Pattern, Rules},
    shell::{Flow, Opt, Shell, Value, Variable},
    toggles::Toggle,
    variables::{split_reference, Key},
};
use bu_diag::TROUBLE;
use bu_locale::places::Places;
use bu_regex::{Options, Regex};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::rc::Rc;
use std::sync::Arc;

thread_local! {
    /// The places of the characters while a regular expression is read.
    static PLACES: RefCell<Option<Rc<Option<Arc<Places>>>>> = RefCell::default();
}

/// A regular expression, and what else decides how it is read.
pub struct Expression {
    text: Bytes,
    charset: Charset,
    icase: bool,
    /// The places of the characters in its ranges.
    places: Option<Rc<Option<Arc<Places>>>>,
}

impl Expression {
    fn is_same(&self, other: &Self) -> bool {
        let places = |own: &Self| own.places.as_ref().map(Rc::as_ptr);
        (&self.text, self.charset, self.icase) == (&other.text, other.charset, other.icase)
            && places(self) == places(other)
    }
}

/// Where `=~` puts what its groups matched.
pub const MATCHES: &[u8] = b"BASH_REMATCH";

/// Whether a word shows the bracket of a subscript, outside of single quotes.
/// Its expansions are then those of the subscript.
fn names_element(parts: &[Part]) -> bool {
    fn bracket(parts: &[Part]) -> Option<bool> {
        parts.iter().find_map(|part| match part {
            Part::Lit(text) => text.contains(&b'[').then_some(true),
            Part::Quoted(text) => text.contains(&b'[').then_some(false),
            Part::Double(parts) => bracket(parts),
            Part::Varying(text) => bracket(&text.parts),
            _ => None,
        })
    }
    bracket(parts) == Some(true)
}

impl Shell {
    /// Decide an expression: 0 for true, 1 for false, and 2 for a regular
    /// expression that is not valid.
    pub fn condition(&mut self, condition: &Condition) -> Flow<i32> {
        self.decide(condition, false)
    }

    fn decide(&mut self, condition: &Condition, negated: bool) -> Flow<i32> {
        Ok(match condition {
            Condition::Not(inner) => (self.decide(inner, true)? == 0).into(),
            Condition::Group(inner) => self.decide(inner, negated)?,
            Condition::All(list) => {
                for condition in list {
                    let status = self.decide(condition, false)?;
                    if status != 0 {
                        return Ok(status);
                    }
                }
                0
            }
            Condition::Any(list) => {
                let mut status = 1;
                for condition in list {
                    status = self.decide(condition, false)?;
                    if status == 0 {
                        break;
                    }
                }
                status
            }
            Condition::Unary { operator, word } => {
                let text = self.expand_single(word)?;
                self.trace_test(negated, &[&[b'-', *operator], shown(&text)])?;
                let found = match operator {
                    b'v' => self.is_there(&text, names_element(&word.0))?,
                    _ => self.unary(*operator, &text),
                };
                (!found).into()
            }
            Condition::Binary {
                operator,
                left,
                right,
            } => {
                let left = self.expand_single(left)?;
                let right = self.expand_path(right)?;
                if self.option(Opt::XTrace) {
                    let written = match *operator {
                        "=~" => self.regular(&right),
                        "=" | "==" | "!=" => escaped(&right, self.charset()),
                        _ => right.bytes().to_vec(),
                    };
                    let words = [shown(&left), operator.as_bytes(), shown(&written)];
                    self.trace_test(negated, &words)?;
                }
                // Groups need no `extglob` here.
                let rules = Rules {
                    groups: true,
                    ..self.rules()
                };
                let found = match *operator {
                    "=~" => return self.search(&left, self.regular(&right)),
                    "=" | "==" | "!=" => {
                        let pattern = Pattern::new(&right, rules, &|| self.collation());
                        pattern.matches(&left) == (*operator != "!=")
                    }
                    // Up to bash 4.0 the locale had no say.
                    "<" if self.acts_as(40) => &left[..] < right.bytes(),
                    ">" if self.acts_as(40) => &left[..] > right.bytes(),
                    "<" => self.collation().compare(&left, right.bytes()).is_lt(),
                    ">" => self.collation().compare(&left, right.bytes()).is_gt(),
                    "-nt" | "-ot" | "-ef" => {
                        test_expr::file_pair(&left, operator.as_bytes(), right.bytes())
                    }
                    _ => match self.compare(&left, right.bytes())? {
                        Some(order) => match *operator {
                            "-eq" => order.is_eq(),
                            "-ne" => order.is_ne(),
                            "-lt" => order.is_lt(),
                            "-le" => order.is_le(),
                            "-gt" => order.is_gt(),
                            _ => order.is_ge(),
                        },
                        None => false,
                    },
                };
                (!found).into()
            }
        })
    }

    /// The regular expression of a word. In bash 3.1 its quotes had no effect.
    fn regular(&self, text: &Text) -> Bytes {
        if self.acts_as(31) {
            text.bytes().to_vec()
        } else {
            expression(text)
        }
    }

    fn trace_test(&mut self, negated: bool, words: &[&[u8]]) -> Flow {
        if !self.option(Opt::XTrace) {
            return Ok(());
        }
        let start: &[u8] = if negated { b"[[ ! " } else { b"[[ " };
        self.trace(&[start, &words.join(&b' '), b" ]]"].concat())
    }

    pub fn unary(&self, operator: u8, text: &[u8]) -> bool {
        match operator {
            b'o' => self
                .known_options()
                .iter()
                .position(|(_, name)| name.as_bytes() == text)
                .is_some_and(|index| self.is_set(index)),
            b'R' => {
                let variable = self.variables.get(text);
                variable.is_some_and(|v| v.reference && v.text().is_some())
            }
            b'a' => test_expr::unary(b"-e", text).unwrap_or(false),
            // `-t` with something else than a number.
            _ => test_expr::unary(&[b'-', operator], text).unwrap_or(false),
        }
    }

    /// Whether the variable, the positional parameter, or the element that
    /// this names is set.
    pub fn has_value(&mut self, name: &[u8]) -> Flow<bool> {
        self.is_there(name, false)
    }

    /// The same. An `expanded` subscript is not expanded once more.
    fn is_there(&mut self, name: &[u8], expanded: bool) -> Flow<bool> {
        if let Ok(Ok(number)) = std::str::from_utf8(name).map(str::parse::<usize>) {
            return Ok(number <= self.parameters.len());
        }
        let Some((name, subscript)) = split_reference(name) else {
            return Ok(false);
        };
        let Some(subscript) = subscript.filter(|_| self.bash || name == MATCHES) else {
            return Ok(subscript.is_none() && self.value(name).is_some());
        };
        let name = self.follow(name).0;
        if self.is_map(&name) {
            let key = if expanded {
                subscript.to_vec()
            } else {
                self.given_subscript(&name, subscript)?
            };
            if key.is_empty() {
                self.error_about(&name, "bad array subscript");
            }
            let every = matches!(&key[..], b"@" | b"*") && self.acts_as(51);
            if every && !self.elements(&name).is_empty() {
                return Ok(true);
            }
            return Ok(self.element(&name, &Key::Name(key)).is_some());
        }
        if matches!(subscript, b"@" | b"*") {
            return Ok(self.element_count(&name) > 0);
        }
        let subscript = if expanded {
            subscript.to_vec()
        } else {
            self.subscript_text(&name, subscript)?
        };
        let index = self.evaluate_text(&subscript, b"")?;
        let index = self.index(&name, index);
        if index.is_none() {
            self.error_about(&name, "bad array subscript");
        }
        Ok(index.is_some_and(|index| self.element(&name, &Key::Index(index)).is_some()))
    }

    fn compare(&mut self, left: &[u8], right: &[u8]) -> Flow<Option<Ordering>> {
        let Some(left) = self.evaluate(left)? else {
            return Ok(None);
        };
        let right = self.evaluate(right)?;
        Ok(right.map(|right| left.cmp(&right)))
    }

    /// Evaluate an arithmetic expression. An error only makes the condition
    /// false, but the script ends if it is one of `set -u` or of an assignment.
    fn evaluate(&mut self, text: &[u8]) -> Flow<Option<i64>> {
        match arith::evaluate(text, self) {
            Ok(value) => Ok(Some(value)),
            Err(message) if message.is_empty() => Err(self.fail_part()),
            Err(message) if message.ends_with(arith::UNBOUND) => {
                self.error(&message);
                Err(self.fail_expansion())
            }
            Err(message) => {
                self.error(&[b"[[: ", &message[..]].concat());
                Ok(None)
            }
        }
    }

    /// Search for a regular expression, and keep what its groups matched.
    fn search(&mut self, text: &[u8], expression: Bytes) -> Flow<i32> {
        if repeats_nothing(&expression) {
            return Ok(TROUBLE.into());
        }
        let options = Options {
            charset: self.charset(),
            sed: true,
            icase: self.toggles.is(Toggle::NoCaseMatch),
            places: || PLACES.with_borrow(|places| places.as_deref().cloned().flatten()),
            ..Options::default()
        };
        let key = Expression {
            charset: options.charset,
            icase: options.icase,
            // Only a set can have a range.
            places: expression.contains(&b'[').then(|| self.places()),
            text: expression,
        };
        // A loop that tests one expression compiles it once.
        let last = self.regex.take().filter(|(own, _)| own.is_same(&key));
        let regex = match last {
            Some((_, regex)) => Ok(regex),
            None => {
                PLACES.set(key.places.clone());
                Regex::new_bytes(&key.text, options)
            }
        };
        let found = regex.and_then(|regex| {
            let found = regex.captures_at_bytes(text, 0);
            self.regex = Some((key, regex));
            found
        });
        let groups = match found {
            Ok(groups) => groups,
            Err(error) => {
                if error == bu_regex::Error::Limit {
                    self.error_about(b"[[", &error.to_string());
                }
                return Ok(TROUBLE.into());
            }
        };
        let found = groups.is_some();
        let groups = groups.into_iter().flatten();
        let matched = groups.map(|group| group.map_or(&b""[..], |range| &text[range]).to_vec());
        let matched: Vec<_> = matched.collect();
        if self.variables.get(MATCHES).is_none_or(|v| !v.readonly) {
            if found || self.bash {
                let variable = Variable {
                    value: Value::List((0..).zip(matched).collect()),
                    ..Variable::default()
                };
                self.variables.insert(MATCHES.to_vec(), variable);
            } else {
                self.variables.remove(MATCHES);
            }
        }
        Ok((!found).into())
    }
}

/// A word in a trace, where an empty one needs its quotes.
fn shown(text: &[u8]) -> &[u8] {
    if text.is_empty() {
        b"''"
    } else {
        text
    }
}

/// A pattern as text, with a backslash before each quoted character.
fn escaped(text: &Text, charset: Charset) -> Bytes {
    let mut out = Vec::new();
    for (start, unit) in charset.unit_indices(text.bytes()) {
        if text.is_quoted(start) {
            out.push(b'\\');
        }
        out.extend(&text.bytes()[start..start + unit.width()]);
    }
    out
}

/// A regular expression in which quoted text stands for itself. Between
/// brackets, quotes have no effect.
fn expression(text: &Text) -> Bytes {
    let bytes = text.bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        let mut end = i + 1;
        if text.is_quoted(i) {
            if b"\\.[()*+?{|^$".contains(&b) {
                out.push(b'\\');
            }
        } else if b == b'\\' {
            end = (i + 2).min(bytes.len());
        } else if b == b'[' {
            end = bracket_end(bytes, i);
        }
        out.extend(&bytes[i..end]);
        i = end;
    }
    out
}

/// Whether an operator such as `*` comes first, where it cannot repeat. POSIX
/// leaves the meaning open, and the library takes it as a character.
fn repeats_nothing(expression: &[u8]) -> bool {
    let mut first = true;
    let mut i = 0;
    while let Some(&b) = expression.get(i) {
        if first && b"*+?{".contains(&b) {
            return true;
        }
        first = b"(|".contains(&b);
        i = match b {
            b'\\' => i + 2,
            b'[' => bracket_end(expression, i),
            _ => i + 1,
        };
    }
    false
}

/// The end of the bracket expression at `start`, or of its first byte.
fn bracket_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    i += usize::from(bytes.get(i) == Some(&b'^'));
    let first = i;
    while let Some(&b) = bytes.get(i) {
        if b == b']' && i > first {
            return i + 1;
        }
        let kind = bytes.get(i + 1).filter(|kind| b":.=".contains(kind));
        if let Some(&kind) = kind.filter(|_| b == b'[') {
            let close = bytes[i + 2..].windows(2).position(|w| w == [kind, b']']);
            i = close.map_or(i + 1, |at| i + at + 4);
        } else {
            i += 1;
        }
    }
    start + 1
}
