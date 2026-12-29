//! The columns of a table, from the statement that made it.

pub struct Columns {
    /// Each name, and whether the column is an INTEGER.
    pub names: Vec<(String, bool)>,
    /// The column that stands for the number of the row, which its record leaves out.
    pub id: Option<usize>,
}

#[derive(PartialEq)]
enum Token {
    Word(String),
    /// A name in quotes, which is never a keyword.
    Quoted(String),
    Mark(char),
}
impl Token {
    fn is(&self, word: &str) -> bool {
        matches!(self, Self::Word(text) if text.eq_ignore_ascii_case(word))
    }
}

fn tokens(sql: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut rest = sql;
    while let Some(first) = rest.chars().next() {
        let after = &rest[first.len_utf8()..];
        rest = match first {
            _ if first.is_whitespace() => after,
            '-' if after.starts_with('-') => after.split_once('\n').map_or("", |(_, rest)| rest),
            '/' if after.starts_with('*') => after.split_once("*/").map_or("", |(_, rest)| rest),
            '"' | '`' | '\'' | '[' => {
                let close = if first == '[' { ']' } else { first };
                let mut name = String::new();
                let mut rest = after;
                loop {
                    let (part, after) = rest.split_once(close)?;
                    name.push_str(part);
                    rest = after;
                    // Two of them stand for one, but not in brackets.
                    match rest.strip_prefix(close) {
                        Some(after) if close != ']' => {
                            name.push(close);
                            rest = after;
                        }
                        _ => break,
                    }
                }
                tokens.push(Token::Quoted(name));
                rest
            }
            _ if first.is_alphanumeric() || first == '_' => {
                let is_part = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
                let end = rest.find(|c| !is_part(c)).unwrap_or(rest.len());
                tokens.push(Token::Word(rest[..end].into()));
                &rest[end..]
            }
            _ => {
                tokens.push(Token::Mark(first));
                after
            }
        };
    }
    Some(tokens)
}

/// Read a CREATE TABLE statement. None means that it has another form, which a table
/// without numbers of rows has too.
pub fn columns(sql: &str) -> Option<Columns> {
    let tokens = tokens(sql)?;
    let open = tokens.iter().position(|token| *token == Token::Mark('('))?;
    let mut columns = Columns { names: Vec::new(), id: None };
    let (mut depth, mut start, mut end) = (1, open + 1, None);
    for (at, token) in tokens.iter().enumerate().skip(open + 1) {
        match token {
            Token::Mark('(') => depth += 1,
            Token::Mark(')') => depth -= 1,
            _ => {}
        }
        if depth > 0 && !(depth == 1 && *token == Token::Mark(',')) {
            continue;
        }
        let part = &tokens[start..at];
        start = at + 1;
        let keyed = |words: &[Token]| words.windows(2).any(|pair| pair[0].is("PRIMARY") && pair[1].is("KEY"));
        match part.first()? {
            Token::Word(word) if ["CONSTRAINT", "PRIMARY", "UNIQUE", "CHECK", "FOREIGN"].iter().any(|key| word.eq_ignore_ascii_case(key)) => {
                // A key of the whole table that is one integer column stands for the number too.
                if keyed(part) {
                    if let [.., Token::Mark('('), Token::Word(name) | Token::Quoted(name), Token::Mark(')')] = part {
                        let is_integer = |at: &usize| columns.names[*at].1;
                        columns.id = columns.names.iter().position(|(column, _)| column.eq_ignore_ascii_case(name)).filter(is_integer);
                    }
                }
            }
            Token::Word(name) | Token::Quoted(name) => {
                let is_integer = part.get(1).is_some_and(|kind| kind.is("INTEGER"));
                if is_integer && keyed(part) {
                    columns.id = Some(columns.names.len());
                }
                columns.names.push((name.clone(), is_integer));
            }
            Token::Mark(_) => return None,
        }
        if depth == 0 {
            end = Some(at);
            break;
        }
    }
    let rest = &tokens[end? + 1..];
    let rows_have_numbers = !rest.iter().any(|token| token.is("WITHOUT"));
    rows_have_numbers.then_some(columns)
}
