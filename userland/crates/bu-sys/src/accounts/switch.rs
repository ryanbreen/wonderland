//! The lines of nsswitch.conf(5): the sources of a database, and what follows the answer of each.

/// What follows an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Return,
    Continue,
    Merge,
}
/// What a source says about a name or an ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Success,
    NotFound,
    /// It is not there, or does not answer.
    Unavailable,
    TryAgain,
}
const STATUSES: [&str; 4] = ["SUCCESS", "NOTFOUND", "UNAVAIL", "TRYAGAIN"];

/// The actions of a source, one for each status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Actions([Action; 4]);
impl Default for Actions {
    fn default() -> Self {
        use Action::{Continue, Return};
        Self([Return, Continue, Continue, Continue])
    }
}
impl Actions {
    pub fn after(&self, status: Status) -> Action {
        self.0[status as usize]
    }
    /// Take what stands between two brackets, or None if it makes no sense.
    pub fn read(&mut self, text: &str) -> Option<()> {
        let text = text.replace('=', " = ").replace('!', " ! ");
        let mut words = text.split_ascii_whitespace().peekable();
        words.peek()?;
        while let Some(word) = words.next() {
            let (not, word) = match word {
                "!" => (true, words.next()?),
                word => (false, word),
            };
            let status = STATUSES.iter().position(|name| name.eq_ignore_ascii_case(word))?;
            words.next().filter(|word| *word == "=")?;
            let action = match &words.next()?.to_ascii_lowercase()[..] {
                "return" => Action::Return,
                "continue" => Action::Continue,
                "merge" => Action::Merge,
                _ => return None,
            };
            for (at, own) in self.0.iter_mut().enumerate() {
                if (at == status) != not {
                    *own = action;
                }
            }
        }
        Some(())
    }
}

/// A source by its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Service {
    pub name: String,
    pub actions: Actions,
}
impl Service {
    fn new(name: &str) -> Self {
        Self { name: name.into(), actions: Actions::default() }
    }
    /// Whether no later source is asked after this answer.
    pub fn ends(&self, status: Status) -> bool {
        self.actions.after(status) == Action::Return
    }
}
/// The sources that a database has, or the usual ones if it has no line. Brackets that make no
/// sense change nothing here.
pub fn services(config: &[u8], database: &[u8], usual: &[&str]) -> Vec<Service> {
    let line = config.split(|&b| b == b'\n').find_map(|line| {
        let line = line.split(|&b| b == b'#').next()?.trim_ascii_start();
        let rest = line.strip_prefix(database)?.trim_ascii_start();
        rest.strip_prefix(b":")
    });
    let Some(line) = line else {
        return usual.iter().map(|name| Service::new(name)).collect();
    };
    let line = String::from_utf8_lossy(line);
    let mut rest = line.trim_ascii();
    let mut found: Vec<Service> = Vec::new();
    while !rest.is_empty() {
        let after = if let Some(inside) = rest.strip_prefix('[') {
            let (inside, after) = inside.split_once(']').unwrap_or((inside, ""));
            if let Some(last) = found.last_mut() {
                let mut actions = last.actions;
                if actions.read(inside).is_some() {
                    last.actions = actions;
                }
            }
            after
        } else {
            let end = rest.find(|c: char| c.is_ascii_whitespace() || c == '[');
            let (name, after) = rest.split_at(end.unwrap_or(rest.len()));
            found.push(Service::new(name));
            after
        };
        rest = after.trim_ascii_start();
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn services_of_nsswitch() {
        for (text, wanted) in [
            ("passwd: files\n", &["files"][..]),
            ("netgroup: nis\n", &["nis"]),
            ("netgroup:\tnis [NOTFOUND=return !X=y] files # sss\n", &["nis", "files"]),
            ("netgroup:nis[NOTFOUND=return]files [\n", &["nis", "files"]),
            ("#netgroup: nis\n netgroup : files sss\n", &["files", "sss"]),
            ("netgroup:\n", &[]),
        ] {
            let found: Vec<_> = services(text.as_bytes(), b"netgroup", &["files"]).into_iter().map(|one| one.name).collect();
            assert_eq!(found, wanted, "{text}");
        }
    }
    #[test]
    fn what_ends_a_search() {
        use Status::{NotFound, Success, TryAgain, Unavailable};
        for (text, wanted) in [
            ("", &[Success][..]),
            ("[NOTFOUND=return]", &[Success, NotFound]),
            ("[ !unavail = Return ]", &[Success, NotFound, TryAgain]),
            ("[!UNAVAIL=return SUCCESS=continue]", &[NotFound, TryAgain]),
            ("[SUCCESS=merge] [UNAVAIL=return]", &[Unavailable]),
            ("[NOTFOUND=return X=y]", &[Success]),
        ] {
            let found = services(format!("hosts: files {text} dns").as_bytes(), b"hosts", &[]);
            let ends: Vec<_> = [Success, NotFound, Unavailable, TryAgain].into_iter().filter(|one| found[0].ends(*one)).collect();
            assert_eq!((ends, found.len()), (wanted.to_vec(), 2), "{text}");
        }
    }
}
