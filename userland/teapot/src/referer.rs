//! valid_referers: whether a request comes from a page that may link here.
use crate::{names::ServerNames, serve::Exchange};

#[derive(Default)]
pub struct Referers {
    /// Whether a request without the field is valid, and one whose field names no page.
    pub allows_none: bool,
    pub allows_blocked: bool,
    /// Whether the names of the server are valid, and which others, each with the start of the
    /// paths that count there.
    pub has_server: bool,
    pub names: ServerNames<Vec<u8>>,
    pub has_names: bool,
}

impl Exchange {
    pub fn is_referred(&self) -> bool {
        let settings = self.settings();
        let Some(valid) = &settings.valid_referers else {
            return true;
        };
        let field = self.request.field("referer").unwrap_or_default();
        if field.is_empty() {
            return valid.allows_none;
        }
        let starts = |scheme: &&str| {
            let start = field.get(..scheme.len());
            start.is_some_and(|start| start.eq_ignore_ascii_case(scheme.as_bytes()))
        };
        let Some(scheme) = ["http://", "https://"].iter().find(|scheme| starts(scheme)) else {
            return valid.allows_blocked;
        };
        let rest = &field[scheme.len()..];
        let place = |bytes: &[u8]| rest.iter().position(|byte| bytes.contains(byte));
        let host = rest[..place(b"/:").unwrap_or(rest.len())].to_ascii_lowercase();
        if host.is_empty() {
            return valid.allows_blocked;
        }
        let path = &rest[place(b"/").unwrap_or(rest.len())..];
        let own = &self.config.servers[self.server].matches;
        valid.has_server && own.find(&host, &host).is_some()
            || (valid.names.find_plain(&host)).is_some_and(|own| path.starts_with(own.value))
            || valid.names.find_pattern(rest).is_some()
    }
}
