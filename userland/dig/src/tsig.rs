//! The keys that sign messages, from the command line and from files.
pub use bu_dns::tsig::{Check, Key};

/// `[HMAC:]NAME:SECRET` from -y. A key that cannot be used says why, and the
/// query goes out without it.
pub fn argument(text: &str) -> Option<Option<Key>> {
    let parts: Vec<_> = text.splitn(3, ':').collect();
    let (algorithm, name, secret) = match parts[..] {
        [name, secret] => ("hmac-md5", name, secret),
        [algorithm, name, secret] => (algorithm, name, secret),
        _ => return None,
    };
    let key = Key::new(name, algorithm, secret);
    if let Err(why) = &key {
        if why.starts_with("algorithm") {
            bu_sys::eprintln!(";; Warning, ignoring invalid TSIG algorithm {algorithm}");
        }
        crate::say(&format!(";; Couldn't create key {name}: {why}\n"));
    }
    Some(key.ok())
}
/// The key of a file that holds `key "NAME" { algorithm HMAC; secret "KEY"; };`.
pub fn file(path: &[u8]) -> Result<Key, String> {
    use std::os::unix::ffi::OsStrExt;
    let text =
        std::fs::read_to_string(std::ffi::OsStr::from_bytes(path)).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => "file not found".into(),
            _ => bu_inet::reason(&e).to_lowercase(),
        })?;
    let mut words = Vec::new();
    for line in text.lines() {
        let end = ["//", "#"].iter().filter_map(|c| line.find(c)).min();
        // A secret may hold two slashes in a row.
        let end = end.filter(|at| line[..*at].matches('"').count() % 2 == 0);
        let line = &line[..end.unwrap_or(line.len())];
        let spaced = line
            .replace('{', " { ")
            .replace('}', " } ")
            .replace(';', " ; ");
        words.extend(
            spaced
                .split_whitespace()
                .map(|w| w.trim_matches('"').to_owned()),
        );
    }
    let after = |word: &str| {
        let at = words.iter().position(|w| w == word)?;
        words.get(at + 1).cloned()
    };
    let field = |word: &str| after(word).ok_or_else(|| "not found".to_owned());
    let (name, algorithm, secret) = (field("key")?, field("algorithm")?, field("secret")?);
    Key::new(&name, &algorithm, &secret).map_err(Into::into)
}
