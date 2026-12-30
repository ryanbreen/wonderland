//! The preprocessors as groff(1) and its kin run them: one after the other, each on
//! every document, in this process.
use bu_roff::Device;
use std::{io::Write, path::PathBuf};

/// A document on its way to the formatter.
#[derive(Clone, Debug)]
pub struct Document {
    pub name: String,
    pub text: Vec<u8>,
}

/// What the preprocessors need to know.
#[derive(Clone, Debug, Default)]
pub struct Context {
    pub device: Device,
    /// Where to look for files.
    pub folders: Vec<PathBuf>,
    /// Allow no new line inside the delimiters of an equation.
    pub single: bool,
    /// Know the old macros whatever follows their names, as -C says.
    pub old: bool,
    /// Commands of a document may run.
    pub unsafer: bool,
    /// The encoding that is given, and the one to fall back to.
    pub encoding: Option<String>,
    pub fallback: Option<String>,
}

/// Change the documents. False means that something is wrong with them, which the
/// messages say.
pub type Filter = fn(&Context, &mut Vec<Document>, &mut dyn Write) -> bool;

/// The preprocessors in the order in which they run, each with the options of groff(1)
/// that call for it.
pub const ORDER: &[(&str, Filter)] = &[];
