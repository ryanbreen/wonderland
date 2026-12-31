//! Decoded symbol names: the C++ names of the Itanium C++ ABI, section 5.1, and the names of
//! Rust. A name that cannot be decoded stays as it is.
#![forbid(unsafe_code)]
mod cxx;
mod print;
mod rust;
#[cfg(test)]
mod tests;

pub fn demangle(name: &[u8], params: bool) -> Vec<u8> {
    Options {
        params,
        ..Options::default()
    }
    .decode(name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    None,
    /// C++ and Rust.
    Auto,
    Cxx,
    Rust,
}
impl Style {
    /// The style that a word names.
    pub fn named(word: &[u8]) -> Option<Self> {
        match word {
            b"none" => Some(Self::None),
            b"auto" => Some(Self::Auto),
            b"gnu-v3" => Some(Self::Cxx),
            b"rust" => Some(Self::Rust),
            _ => None,
        }
    }
}

pub struct Options {
    pub params: bool,
    pub types: bool,
    pub verbose: bool,
    pub strip: bool,
    /// Whether a name can be nested deeper than usual.
    pub extended: bool,
    pub style: Style,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            params: true,
            types: false,
            verbose: true,
            strip: false,
            extended: false,
            style: Style::Auto,
        }
    }
}

impl Options {
    pub fn decode(&self, word: &[u8]) -> Vec<u8> {
        let name = if self.strip {
            word.strip_prefix(b"_").unwrap_or(word)
        } else {
            word
        };
        self.decoded(name).unwrap_or_else(|| word.to_vec())
    }
    fn decoded(&self, name: &[u8]) -> Option<Vec<u8>> {
        let depth = if self.extended { 1024 } else { 256 };
        if matches!(self.style, Style::Auto | Style::Rust) {
            let rust = if name.starts_with(b"_R") {
                rust::v0(name, self.verbose, depth)
            } else {
                rust::legacy(name, self.verbose)
            };
            if rust.is_some() {
                return rust;
            }
        }
        if !matches!(self.style, Style::Auto | Style::Cxx) {
            return None;
        }
        let print = |s: cxx::Symbol| {
            let text = print::print(&s, self.verbose, self.params, 2 * depth);
            s.done();
            text
        };
        if let Some(rest) = name.strip_prefix(b"_Z") {
            return print(cxx::symbol(rest, depth)?);
        }
        if let Some((kind, rest)) = keyed(name) {
            let mut out = format!("global {kind} keyed to ").into_bytes();
            let inner = rest.strip_prefix(b"_Z");
            let inner = inner.and_then(|rest| print(cxx::symbol(rest, depth)?));
            out.extend(inner.unwrap_or_else(|| rest.to_vec()));
            return Some(out);
        }
        if self.types {
            return print(cxx::only_type(name, depth)?);
        }
        None
    }
}

/// The function that runs the constructors or destructors of a file is called like the first
/// name in it.
fn keyed(name: &[u8]) -> Option<(&'static str, &[u8])> {
    match name.strip_prefix(b"_GLOBAL_")? {
        [b'_' | b'.' | b'$', b'I', b'_', rest @ ..] => Some(("constructors", rest)),
        [b'_' | b'.' | b'$', b'D', b'_', rest @ ..] => Some(("destructors", rest)),
        _ => None,
    }
}
