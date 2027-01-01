//! What xslt_stylesheet makes of a document of XML.
use crate::{
    conf::*,
    request::decode,
    serve::{Body, Exchange, Reply},
};
use bu_xslt::{Document, Fault, Given, Library, Limits, Made, Meter, Way};
use std::{
    cell::RefCell, ffi::OsStr, fs, io::Read, os::unix::ffi::OsStrExt, path::Path, path::PathBuf,
};

/// Templates that call each other, and elements in each other.
pub const DEPTH: usize = 3000;
/// The largest style sheet, and the largest file with entities.
const FILE: u64 = 1 << 24;

/// The bytes of a plain file. One that is too large is an error.
pub fn file(path: &Path, most: u64) -> Result<Vec<u8>, String> {
    let why = |error: std::io::Error| crate::log::cause(&error);
    // Not even opened, since a pipe would wait.
    if !fs::metadata(path).map_err(why)?.is_file() {
        return Err("it is no plain file".into());
    }
    let mut bytes = Vec::new();
    let file = fs::File::open(path).map_err(why)?;
    file.take(most + 1).read_to_end(&mut bytes).map_err(why)?;
    match bytes.len() as u64 > most {
        true => Err("it is too large".into()),
        false => Ok(bytes),
    }
}
pub fn small_file(path: &[u8]) -> Result<Vec<u8>, String> {
    file(Path::new(OsStr::from_bytes(path)), FILE)
}
/// The path of an address in a document that is at BASE. Nothing means that it is no file.
fn beside(address: &str, base: &str) -> Option<PathBuf> {
    let path = address.strip_prefix("file://").unwrap_or(address);
    // What has a scheme, or a query, is somewhere else.
    let first = path.split('/').next().unwrap_or("");
    if first.contains(':') || path.is_empty() || path.contains('\0') {
        return None;
    }
    let path = decode(path.as_bytes());
    let folder = Path::new(base).parent().unwrap_or(Path::new(""));
    Some(folder.join(OsStr::from_bytes(&path)))
}

/// What a style sheet includes and imports, while the configuration is read, and what is not right
/// in it.
#[derive(Default)]
pub struct Beside(pub RefCell<Vec<String>>);
impl Library for Beside {
    fn read(&self, address: &str, base: &str) -> Option<(Vec<u8>, String)> {
        let path = beside(address, base)?;
        let bytes = file(&path, FILE).ok()?;
        Some((bytes, path.to_str()?.into()))
    }
    fn say(&self, text: &str) {
        self.0.borrow_mut().push(text.into());
    }
}

/// The files that document() may read, and the log for what xsl:message says.
struct Below<'a> {
    exchange: &'a Exchange,
    folder: Option<&'a Path>,
    most: u64,
}
impl Below<'_> {
    fn find(&self, address: &str, base: &str) -> Result<(Vec<u8>, String), String> {
        let Some(folder) = self.folder else {
            return Err("xslt_documents names no folder".into());
        };
        let why = |error: std::io::Error| crate::log::cause(&error);
        // What the answer itself names is below the folder.
        let own = folder.join("answer").to_string_lossy().into_owned();
        let base = if base.is_empty() { &own } else { base };
        let path = beside(address, base).ok_or("it is no file")?;
        let folder = fs::canonicalize(folder).map_err(why)?;
        let path = fs::canonicalize(path).map_err(why)?;
        if !path.starts_with(folder) {
            return Err("it is not below the folder of xslt_documents".into());
        }
        let bytes = file(&path, self.most)?;
        let name = path.to_str().ok_or("its name is no text")?.into();
        Ok((bytes, name))
    }
}
impl Library for Below<'_> {
    fn read(&self, address: &str, base: &str) -> Option<(Vec<u8>, String)> {
        let found = self.find(address, base);
        let log = |why: &String| {
            let text = format!("xslt: document(\"{address}\") is not read: {why}");
            self.exchange.log(Level::Error, &one_line(&text));
        };
        found.inspect_err(log).ok()
    }
    fn say(&self, text: &str) {
        let text = one_line(&format!("xslt: message: {text}"));
        self.exchange.log(Level::Notice, &text);
    }
}

/// What a document or a client has written, as a part of one line of the log.
fn one_line(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().take(1000) {
        match c.is_control() {
            true => out.push_str(&format!("\\x{:02X}", u32::from(c))),
            false => out.push(c),
        }
    }
    out
}

/// The parameters in a word: names with expressions, and a colon between two of them.
fn pairs(text: &[u8]) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for pair in text.split(|byte| *byte == b':') {
        if pair.is_empty() {
            continue;
        }
        let shown = || format!("invalid parameter \"{}\"", crate::log::shown(pair));
        let at = pair
            .iter()
            .position(|byte| *byte == b'=')
            .ok_or_else(shown)?;
        let word = |text: &[u8]| String::from_utf8(decode(text)).map_err(|_| shown());
        out.push((word(&pair[..at])?, word(&pair[at + 1..])?));
    }
    Ok(out)
}

impl Exchange {
    /// Make another answer of one with a document. Nothing means that this goes wrong.
    pub fn restyle(&mut self, own: &Styles, mut reply: Reply, body: Vec<u8>) -> Option<Reply> {
        let made = match self.styled(own, &body) {
            Ok(made) => made,
            Err(why) => {
                self.log(Level::Error, &one_line(&format!("xslt: {why}")));
                return None;
            }
        };
        let mut kind = match (made.media, made.way) {
            (Some(media), _) => media.into_bytes(),
            (None, Way::Html) => b"text/html".to_vec(),
            _ => {
                let own = self.kind.take().or_else(|| reply.kind.take());
                own.unwrap_or_else(|| b"text/xml".to_vec())
            }
        };
        if let Some(encoding) = made.encoding {
            let end = kind.iter().position(|byte| *byte == b';');
            kind.truncate(end.unwrap_or(kind.len()));
            kind.extend([b"; charset=", encoding.as_bytes()].concat());
        }
        match self.settings().xslt_last_modified {
            true => {
                self.become_another(&mut reply, &mut None);
                if let Some(etag) = reply.etag.as_mut().filter(|etag| etag.starts_with('"')) {
                    etag.insert_str(0, "W/");
                }
            }
            false => self.forget_file(&mut reply, false),
        }
        self.kind = None;
        reply.kind = Some(kind);
        reply.length = Some(made.bytes.len() as u64);
        reply.body = Body::text(made.bytes);
        Some(reply)
    }
    fn styled(&mut self, own: &Styles, body: &[u8]) -> Result<Made, String> {
        let settings = self.settings();
        // The parameters of all style sheets, and then those of each.
        let mut all = Vec::new();
        for param in settings.xslt_params.iter() {
            let value = String::from_utf8(self.expand(&param.value));
            let value =
                value.map_err(|_| format!("the parameter \"{}\" is no text", param.name))?;
            all.push((param.name.clone(), value, param.is_text));
        }
        let mut each = Vec::new();
        for style in &own.0 {
            let mut list = all.clone();
            for word in &style.params {
                let pairs = pairs(&self.expand(word))?;
                list.extend(pairs.into_iter().map(|(name, value)| (name, value, false)));
            }
            each.push((style, list));
        }
        let most = |size: usize| if size == 0 { usize::MAX >> 1 } else { size };
        let meter = Meter::new(&Limits {
            memory: most(settings.xslt_max_memory),
            depth: DEPTH,
            time: settings.xslt_max_time,
        });
        let library = Below {
            exchange: self,
            folder: settings.xslt_documents.as_ref().map(|folder| &***folder),
            most: most(settings.xslt_max_size) as u64,
        };
        let why = |fault: Fault| fault.0;
        let entities = settings.xml_entities.as_deref();
        let Some((first, _)) = each.first() else {
            return Err("there is no style sheet".into());
        };
        let mut document = Document::read(body, entities, "", &first.sheet, &meter).map_err(why)?;
        for (style, list) in &each {
            let given = list.iter().map(|(name, value, is_text)| match is_text {
                true => (&name[..], Given::Text(value)),
                false => (&name[..], Given::Expr(value)),
            });
            let given: Vec<(&str, Given<'_>)> = given.collect();
            document = document
                .through(&style.sheet, &given, &library, &meter)
                .map_err(|fault| format!("{}: {fault}", style.shown))?;
        }
        let made = document.write(&meter).map_err(why)?;
        match made.bytes.is_empty() {
            true => Err("the result is empty".into()),
            false => Ok(made),
        }
    }
}

#[test]
fn addresses_are_files() {
    let path = |address, base| beside(address, base).map(|path| path.to_str().unwrap().to_owned());
    assert_eq!(path("b.xsl", "/a/c.xsl").as_deref(), Some("/a/b.xsl"));
    assert_eq!(path("/b%20c", "/a/c.xsl").as_deref(), Some("/b c"));
    assert_eq!(path("file:///b", "/a/c").as_deref(), Some("/b"));
    assert_eq!(path("d/e:f", "/a/c").as_deref(), Some("/a/d/e:f"));
    for address in ["http://a/b", "data:x", "", "a\0"] {
        assert_eq!(path(address, "/a/c"), None);
    }
}
#[test]
fn parameters_of_a_word() {
    let right = |pairs: &[(&str, &str)]| {
        let own = pairs.iter().map(|(a, b)| (a.to_string(), b.to_string()));
        Ok(own.collect::<Vec<_>>())
    };
    assert_eq!(
        pairs(b"a=1:b='x%3ay'"),
        right(&[("a", "1"), ("b", "'x:y'")])
    );
    assert_eq!(pairs(b""), right(&[]));
    assert_eq!(pairs(b"a=b=c"), right(&[("a", "b=c")]));
    assert!(pairs(b"a").is_err());
}
