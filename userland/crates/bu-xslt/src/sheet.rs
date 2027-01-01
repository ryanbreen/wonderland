//! A style sheet once it is read: what a run needs of it.
use crate::{
    compile, names::*, number::Signs, run, tree::*, xml, xpath::*, Entities, Fault, Library,
    Limits, Meter,
};
use std::{collections::HashMap, rc::Rc};

/// One piece of an attribute value template.
#[derive(Debug)]
pub enum Piece {
    Text(Rc<str>),
    Expr(Expr),
}
/// What becomes a text.
#[derive(Debug)]
pub enum Content {
    Pieces(Vec<Piece>),
    Body(Vec<Op>),
}
/// The value of a variable or a parameter.
#[derive(Debug)]
pub enum Source {
    Empty,
    Expr(Expr),
    Body(Vec<Op>),
}
#[derive(Debug)]
pub struct With {
    pub name: Name,
    pub value: Source,
}
#[derive(Debug)]
pub struct SortKey {
    pub select: Expr,
    pub order: Vec<Piece>,
    pub data: Vec<Piece>,
    pub case: Vec<Piece>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Single,
    Multiple,
    Any,
}
#[derive(Debug)]
pub struct Numbering {
    pub value: Option<Expr>,
    pub level: Level,
    pub count: Option<Pattern>,
    pub from: Option<Pattern>,
    pub format: Vec<Piece>,
    pub separator: Vec<Piece>,
    pub size: Vec<Piece>,
    /// Whether the patterns say the same each time, since no variable is in them.
    pub is_steady: bool,
}
/// An element or an attribute whose name comes out of the run.
#[derive(Debug)]
pub struct Named {
    pub name: Vec<Piece>,
    pub space: Option<Vec<Piece>>,
    pub place: Place,
}
#[derive(Debug)]
pub struct Literal {
    pub name: Name,
    pub prefix: Word,
    pub spaces: Vec<(Word, Word)>,
    pub attributes: Vec<(Name, Word, Vec<Piece>)>,
}
#[derive(Debug)]
pub enum Op {
    Text(Rc<str>, bool),
    ValueOf(Expr, bool),
    CopyOf(Expr),
    Literal(Box<Literal>, Vec<Op>),
    /// An attribute of a literal element that also has attribute sets, which it goes before.
    Put(Name, Word, Vec<Piece>),
    Element(Box<Named>, Vec<Op>),
    Attribute(Box<Named>, Content),
    Comment(Content),
    Instruction(Vec<Piece>, Content),
    /// The attribute sets that an xsl:copy uses are for elements only.
    Copy(Vec<usize>, Vec<Op>),
    Sets(Vec<usize>),
    If(Expr, Vec<Op>),
    Choose(Vec<(Option<Expr>, Vec<Op>)>),
    ForEach(Expr, Vec<SortKey>, Vec<Op>),
    Apply(Option<Expr>, Option<Name>, Vec<SortKey>, Vec<With>),
    ApplyImports,
    Call(usize, Vec<With>),
    Variable(Source),
    Param(Name, Source),
    Number(Box<Numbering>),
    Message(Content, bool),
    /// An instruction that is not known here, and what stands in for it.
    Unknown(Rc<str>, Option<Vec<Op>>),
}

#[derive(Debug)]
pub enum Begin {
    Anywhere,
    Root,
    /// The nodes of id() or key().
    Set(Expr),
}
#[derive(Debug)]
pub struct PatternStep {
    pub step: Step,
    /// Any element around it counts for what is to the left, not only the one next to it.
    pub is_deep: bool,
    /// Tells its lists of siblings from those of other steps. Nothing if a variable counts too.
    pub id: usize,
}
#[derive(Debug)]
pub struct Alternative {
    pub begin: Begin,
    pub steps: Vec<PatternStep>,
}
#[derive(Debug)]
pub struct Pattern(pub Vec<Rc<Alternative>>);

#[derive(Debug)]
pub struct Template {
    pub body: Vec<Op>,
    /// What came from the style sheets that its own one imports, and its own.
    pub first: u32,
    pub rank: u32,
}
#[derive(Clone, Debug)]
pub struct Rule {
    pub template: usize,
    pub pattern: Rc<Alternative>,
    pub rank: u32,
    pub priority: f64,
    pub order: usize,
}
/// The rules of a mode for each kind of node, the one that counts most first.
#[derive(Debug, Default)]
pub struct Rules {
    pub named: Quick<(Kind, Name), Vec<Rule>>,
    pub other: Quick<Kind, Vec<Rule>>,
}
#[derive(Debug)]
pub struct Global {
    pub name: Name,
    pub value: Source,
    pub is_param: bool,
}
#[derive(Debug)]
pub struct Key {
    pub name: Name,
    pub pattern: Pattern,
    pub value: Expr,
}
/// Which elements lose what is only space.
#[derive(Debug)]
pub struct Stripping {
    pub test: Test,
    pub strips: bool,
    /// That of its style sheet.
    pub rank: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Xml,
    Html,
    Text,
}
#[derive(Clone, Debug, Default)]
pub struct Output {
    pub way: Option<Way>,
    pub version: Option<Rc<str>>,
    pub encoding: Option<Rc<str>>,
    pub omits: Option<bool>,
    pub standalone: Option<bool>,
    pub public: Option<Rc<str>>,
    pub system: Option<Rc<str>>,
    pub indent: Option<bool>,
    pub media: Option<Rc<str>>,
    pub whole: Vec<Name>,
}
#[derive(Debug)]
pub struct Module {
    pub tree: Rc<Tree>,
}
/// A style sheet, with all that it includes and imports.
#[derive(Debug)]
pub struct Sheet {
    pub(crate) names: Rc<Names>,
    pub(crate) modules: Vec<Module>,
    pub(crate) templates: Vec<Template>,
    pub(crate) rules: Quick<Option<Name>, Rules>,
    pub(crate) globals: Vec<Global>,
    pub(crate) keys: Vec<Key>,
    pub(crate) decimals: HashMap<Option<Name>, Signs>,
    pub(crate) sets: Vec<Vec<Op>>,
    /// The rule that counts most first.
    pub(crate) stripping: Vec<Stripping>,
    pub(crate) output: Output,
}

/// A result, and what the style sheet says about it.
#[derive(Debug)]
pub struct Made {
    pub bytes: Vec<u8>,
    pub way: Way,
    /// What xsl:output says, where it does.
    pub media: Option<String>,
    pub encoding: Option<String>,
}
/// The value of a parameter from outside.
#[derive(Clone, Debug)]
pub enum Given<'a> {
    Text(&'a str),
    /// An expression.
    Expr(&'a str),
}
/// A document on its way through one style sheet or more.
#[derive(Debug)]
pub struct Document {
    tree: Rc<Tree>,
    names: Rc<Names>,
    last: Option<(Output, Way)>,
}
impl Document {
    /// Read a document for a style sheet. ENTITIES has those for one that names declarations
    /// outside.
    pub fn read(
        bytes: &[u8],
        entities: Option<&Entities>,
        name: &str,
        sheet: &Sheet,
        meter: &Meter,
    ) -> Result<Self, Fault> {
        let mut names = Names::behind(Some(sheet.names.clone()));
        let (tree, _) = xml::read(bytes, &mut names, meter, entities, name)?;
        Ok(Self {
            tree: tree.into(),
            names: names.into(),
            last: None,
        })
    }
    /// Take it through a style sheet.
    pub fn through(
        self,
        sheet: &Sheet,
        params: &[(&str, Given<'_>)],
        library: &dyn Library,
        meter: &Meter,
    ) -> Result<Self, Fault> {
        let (tree, names) = run::run(sheet, self.tree, self.names, params, library, meter)?;
        let way = sheet
            .output
            .way
            .unwrap_or_else(|| crate::write::usual_way(&tree, &names));
        Ok(Self {
            tree: tree.into(),
            names: names.into(),
            last: Some((sheet.output.clone(), way)),
        })
    }
    /// The bytes of the result, as the last style sheet wants them.
    pub fn write(&self, meter: &Meter) -> Result<Made, Fault> {
        let (output, way) = self.last.clone().unwrap_or((Output::default(), Way::Xml));
        Ok(Made {
            bytes: crate::write::write(&self.tree, &self.names, &output, way, meter)?,
            way,
            media: output.media.as_deref().map(Into::into),
            encoding: crate::write::coding_of(&output).map(Into::into),
        })
    }
}
impl Sheet {
    /// Read a style sheet with all that it includes and imports, which LIBRARY hands over.
    pub fn read(
        bytes: &[u8],
        name: &str,
        library: &dyn Library,
        limits: &Limits,
    ) -> Result<Self, Fault> {
        // What reads its elements calls itself.
        let depth = limits.depth.min(300);
        compile::compile(
            bytes,
            name,
            library,
            &Meter::new(&Limits { depth, ..*limits }),
        )
    }
}
