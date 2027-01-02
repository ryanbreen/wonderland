//! The catalogs of one text domain.
use crate::output::{self, Output};
use bu_locale::charset::Charset;
use bu_messages::{
    catalog::Catalog,
    names::{languages, locales},
};
use std::{
    cell::OnceCell,
    env,
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

const DIRECTORY: &str = "/usr/share/locale";

/// The catalogs to ask, in order. Each is read when a message gets that far.
pub struct Messages {
    paths: Box<dyn Iterator<Item = PathBuf>>,
    read: Vec<Known>,
    /// Found when a catalog has the message.
    output: OnceCell<Output>,
}

impl Messages {
    /// `domain` is the one on the command line, which comes before TEXTDOMAIN.
    pub fn new(domain: Option<&OsStr>) -> Self {
        let set = |name: &str| env::var_os(name).filter(|value| !value.is_empty());
        let domain = domain.map_or_else(|| set("TEXTDOMAIN"), |domain| Some(domain.to_owned()));
        let paths: Box<dyn Iterator<Item = PathBuf>> = match domain {
            Some(domain) if !domain.is_empty() => {
                let directory = set("TEXTDOMAINDIR").unwrap_or_else(|| DIRECTORY.into());
                let mut file = domain;
                file.push(".mo");
                let file = Path::new("LC_MESSAGES").join(file);
                let locales = locales(languages("LC_MESSAGES", set));
                Box::new(locales.map(move |locale| Path::new(&directory).join(locale).join(&file)))
            }
            _ => Box::new(std::iter::empty()),
        };
        Self {
            paths,
            read: Vec::new(),
            output: OnceCell::new(),
        }
    }

    /// The translation of a message, if a catalog has one. A count asks for a
    /// plural form.
    pub fn translate(
        &mut self,
        context: Option<&OsStr>,
        id: &[u8],
        count: Option<u64>,
    ) -> Option<Vec<u8>> {
        // The manual's "Format of GNU MO Files" puts EOT behind a context.
        let id = match context {
            Some(context) => [context.as_bytes(), b"\x04", id].concat(),
            None => id.to_vec(),
        };
        let output = &self.output;
        let look =
            |known: &Known| known.translate(&id, count, || output.get_or_init(Output::new));
        let found = self.read.iter().find_map(look);
        if found.is_some() {
            return found;
        }
        for known in self.paths.by_ref().filter_map(|path| Known::new(Catalog::open(&path)?)) {
            let found = look(&known);
            self.read.push(known);
            if found.is_some() {
                return found;
            }
        }
        None
    }
}

/// A catalog, and the character set that its texts have.
struct Known {
    catalog: Catalog,
    /// Without one, the bytes of a translation stay as they are.
    charset: Option<Charset>,
}

impl Known {
    fn new(catalog: Catalog) -> Option<Self> {
        let charset = match catalog.charset() {
            None => None,
            Some(name) => Some(output::charset(name)?),
        };
        Some(Self { catalog, charset })
    }

    /// The translation of `id`. With a count, the form that the header selects.
    /// All forms are converted, so one that has no conversion spoils the others,
    /// as in the reference.
    fn translate<'a>(
        &self,
        id: &[u8],
        count: Option<u64>,
        output: impl FnOnce() -> &'a Output,
    ) -> Option<Vec<u8>> {
        let forms = output().convert(self.charset, self.catalog.find(id)?)?;
        let mut forms = forms.split(|&b| b == 0);
        let first = forms.next()?;
        // Without that many forms the first one counts.
        let text = match self.catalog.form(count)? {
            0 => first,
            form => forms.nth(form - 1).unwrap_or(first),
        };
        Some(text.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bu_messages::catalog::build;

    #[test]
    fn character_sets() {
        for (name, to, expected) in [
            ("ISO-8859-1", "UTF-8", Some("café".as_bytes())),
            ("latin1", "UTF-8", Some("café".as_bytes())),
            ("KOI8-R", "UTF-8", Some("cafИ".as_bytes())),
            ("\"KOI8-R\"", "UTF-8", Some("cafИ".as_bytes())),
            ("KOI8-R; format=flowed", "'UTF-8'", Some("cafИ".as_bytes())),
            ("KOI8-R", "ISO-8859-5", Some(b"caf\xb8")),
            ("CP850", "ISO-8859-1//IGNORE", Some(b"caf\xda")),
            ("ISO-8859-1", "nosuch", None),
            // The bytes stay, and need not be valid.
            ("UTF-8", "utf8", Some(b"caf\xe9")),
            ("UTF-8", "ISO-8859-1", None),
            ("US-ASCII", "UTF-8", None),
            ("nosuch", "UTF-8", None),
        ] {
            let header = format!("Content-Type: text/plain; charset={name}\n");
            let entries: &[(&[u8], &[u8])] = &[(b"", header.as_bytes()), (b"cup", b"caf\xe9")];
            let output = Output::named(to.as_bytes());
            let text = Catalog::parse(build(entries, false))
                .and_then(Known::new)
                .and_then(|known| known.translate(b"cup", None, || &output));
            assert_eq!(text.as_deref(), expected, "{name} {to}");
        }
    }

    #[test]
    fn a_count_selects_the_form() {
        let header = b"Plural-Forms: nplurals=3; plural=n>1;\n";
        let entries: &[(&[u8], &[u8])] = &[(b"", header), (b"file\0files", b"fichier\0fichiers"), (b"hi", b"salut")];
        let known = Known::new(Catalog::parse(build(entries, true)).unwrap()).unwrap();
        let utf8 = Output::named(b"UTF-8");
        for (id, count, expected) in [
            ("file", None, &b"fichier"[..]),
            ("file", Some(0), b"fichier"),
            ("file", Some(2), b"fichiers"),
            ("hi", Some(5), b"salut"),
        ] {
            assert_eq!(known.translate(id.as_bytes(), count, || &utf8).as_deref(), Some(expected), "{id} {count:?}");
        }
    }
}
