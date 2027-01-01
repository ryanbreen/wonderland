//! The functions of XPath 1.0 and XSLT 1.0, and two of EXSLT that let a style sheet go through a
//! tree that it has made.
use super::{Expr, Sort};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Function {
    Boolean,
    Ceiling,
    Concat,
    Contains,
    Count,
    Current,
    Document,
    ElementAvailable,
    False,
    Floor,
    FormatNumber,
    FunctionAvailable,
    GenerateId,
    Id,
    Key,
    Lang,
    Last,
    LocalName,
    Name,
    NamespaceUri,
    NodeSet,
    NormalizeSpace,
    Not,
    Number,
    ObjectType,
    Position,
    Round,
    StartsWith,
    String,
    StringLength,
    Substring,
    SubstringAfter,
    SubstringBefore,
    Sum,
    SystemProperty,
    Translate,
    True,
    UnparsedEntityUri,
}
use Function::*;

pub const COMMON: &str = "http://exslt.org/common";
/// The name, how many words it takes, and what it gives.
const ALL: [(&str, Function, usize, usize, Sort); 36] = [
    ("boolean", Boolean, 1, 1, Sort::Truth),
    ("ceiling", Ceiling, 1, 1, Sort::Number),
    ("concat", Concat, 2, usize::MAX, Sort::Text),
    ("contains", Contains, 2, 2, Sort::Truth),
    ("count", Count, 1, 1, Sort::Number),
    ("current", Current, 0, 0, Sort::Nodes),
    ("document", Document, 1, 2, Sort::Nodes),
    ("element-available", ElementAvailable, 1, 1, Sort::Truth),
    ("false", False, 0, 0, Sort::Truth),
    ("floor", Floor, 1, 1, Sort::Number),
    ("format-number", FormatNumber, 2, 3, Sort::Text),
    ("function-available", FunctionAvailable, 1, 1, Sort::Truth),
    ("generate-id", GenerateId, 0, 1, Sort::Text),
    ("id", Id, 1, 1, Sort::Nodes),
    ("key", Key, 2, 2, Sort::Nodes),
    ("lang", Lang, 1, 1, Sort::Truth),
    ("last", Last, 0, 0, Sort::Number),
    ("local-name", LocalName, 0, 1, Sort::Text),
    ("name", Name, 0, 1, Sort::Text),
    ("namespace-uri", NamespaceUri, 0, 1, Sort::Text),
    ("normalize-space", NormalizeSpace, 0, 1, Sort::Text),
    ("not", Not, 1, 1, Sort::Truth),
    ("number", Number, 0, 1, Sort::Number),
    ("position", Position, 0, 0, Sort::Number),
    ("round", Round, 1, 1, Sort::Number),
    ("starts-with", StartsWith, 2, 2, Sort::Truth),
    ("string", String, 0, 1, Sort::Text),
    ("string-length", StringLength, 0, 1, Sort::Number),
    ("substring", Substring, 2, 3, Sort::Text),
    ("substring-after", SubstringAfter, 2, 2, Sort::Text),
    ("substring-before", SubstringBefore, 2, 2, Sort::Text),
    ("sum", Sum, 1, 1, Sort::Number),
    ("system-property", SystemProperty, 1, 1, Sort::Open),
    ("translate", Translate, 3, 3, Sort::Text),
    ("true", True, 0, 0, Sort::Truth),
    ("unparsed-entity-uri", UnparsedEntityUri, 1, 1, Sort::Text),
];

impl Function {
    pub fn of(space: &str, name: &str) -> Option<Self> {
        match (space, name) {
            (COMMON, "node-set") => Some(NodeSet),
            (COMMON, "object-type") => Some(ObjectType),
            ("", name) => ALL.iter().find(|own| own.0 == name).map(|own| own.1),
            _ => None,
        }
    }
    pub fn sort(self) -> Sort {
        match self {
            NodeSet => Sort::Nodes,
            ObjectType => Sort::Text,
            _ => ALL
                .iter()
                .find(|own| own.1 == self)
                .map_or(Sort::Open, |own| own.4),
        }
    }
    /// Whether the words are as many as the function takes, and nodes where it needs them.
    pub fn check(self, words: &[Expr], name: &str) -> Result<(), std::string::String> {
        let own = ALL.iter().find(|own| own.1 == self);
        let (least, most) = own.map_or((1, 1), |own| (own.2, own.3));
        if words.len() < least || words.len() > most {
            return Err(format!("{name}() has {} arguments", words.len()));
        }
        let needs = match self {
            Count | Sum | LocalName | Name | NamespaceUri | GenerateId => 0,
            Document => 1,
            _ => return Ok(()),
        };
        let is_right = |word: &Expr| matches!(word.sort(), Sort::Nodes | Sort::Open);
        match words.get(needs).is_none_or(is_right) {
            true => Ok(()),
            false => Err(format!("{name}() needs nodes")),
        }
    }
}
