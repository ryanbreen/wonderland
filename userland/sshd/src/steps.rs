//! AuthenticationMethods: what a client has to show, one step after the other, before it is
//! logged in.
use crate::file::{Config, Connection};

/// A way to show who one is (RFC 4252).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// An account without a password, which has nothing to show.
    Nothing,
    Key,
    /// The ticket of the key exchange, and one that comes now (RFC 4462).
    Exchanged,
    Ticket,
    Password,
    /// Questions and answers (RFC 4256).
    Interactive,
}
impl Method {
    /// In the order in which a client reads of them.
    const ALL: [Self; 6] = [
        Self::Nothing,
        Self::Key,
        Self::Exchanged,
        Self::Ticket,
        Self::Password,
        Self::Interactive,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Nothing => "none",
            Self::Key => "publickey",
            Self::Exchanged => "gssapi-keyex",
            Self::Ticket => "gssapi-with-mic",
            Self::Password => "password",
            Self::Interactive => "keyboard-interactive",
        }
    }
    pub fn named(name: &[u8]) -> Option<Self> {
        let mut all = Self::ALL.into_iter();
        all.find(|method| method.name().as_bytes() == name)
    }
    /// The keyword that turns it off.
    fn keyword(self) -> Option<&'static str> {
        match self {
            Self::Nothing => None,
            Self::Key => Some("pubkeyauthentication"),
            Self::Exchanged | Self::Ticket => Some("gssapiauthentication"),
            Self::Password => Some("passwordauthentication"),
            Self::Interactive => Some("kbdinteractiveauthentication"),
        }
    }
    /// Whether it needs a ticket.
    pub fn has_ticket(self) -> bool {
        matches!(self, Self::Exchanged | Self::Ticket)
    }
    pub fn enabled(self, config: &Config, to: Option<&Connection>) -> bool {
        self.keyword().is_none_or(|name| config.says_yes(name, to))
    }
}

/// What asks the questions of keyboard-interactive, as the original calls it where PAM does. A list
/// can ask for it by this name. Here too it is there only with UsePAM yes. Without that nobody gets
/// past the method, so that PasswordAuthentication no keeps passwords out where it does in the
/// original.
const DEVICE: &[u8] = b"pam";

/// A method, and the device that a list asks for with it.
type Step = (Method, Option<Vec<u8>>);

/// The steps of a list, when the server has a method for all of them. If not, the answer is the
/// name of the first that it does not have.
fn list(text: &[u8], config: &Config, to: Option<&Connection>) -> Result<Vec<Step>, Vec<u8>> {
    let step = |word: &[u8]| {
        let at = word.iter().position(|b| *b == b':');
        let name = &word[..at.unwrap_or(word.len())];
        let method = Method::named(name).filter(|method| method.enabled(config, to));
        let method = method.ok_or_else(|| name.to_vec())?;
        Ok((method, at.map(|at| word[at + 1..].to_vec())))
    };
    text.split(|b| *b == b',').map(step).collect()
}

/// What keeps the server from its start, or only some lists from any use: the lines for the log,
/// and whether a list is left.
pub fn check(config: &Config) -> (Vec<Vec<u8>>, bool) {
    let lists = config.values("authenticationmethods", None);
    let lists = lists.map_or(&[][..], Vec::as_slice);
    let mut said = Vec::new();
    let mut left = lists.is_empty() || lists == [b"any"];
    for text in lists.iter().filter(|text| *text != b"any") {
        match list(text, config, None) {
            Ok(_) => left = true,
            Err(name) => said.push(
                [
                    b"Disabled method \"",
                    &name[..],
                    b"\" in AuthenticationMethods list \"",
                    text,
                    b"\"",
                ]
                .concat(),
            ),
        }
    }
    (said, left)
}

fn fits((own, device): &Step, method: Method) -> bool {
    let has = method == Method::Interactive;
    *own == method && device.as_ref().is_none_or(|name| has && name == DEVICE)
}

/// The lists that a login has begun, each from its next step on.
pub struct Steps {
    lists: Vec<Vec<Step>>,
    /// Whether anything asks questions.
    asks: bool,
}
impl Steps {
    pub fn new(config: &Config, to: &Connection) -> Self {
        let lists = config.values("authenticationmethods", Some(to));
        let lists = lists.filter(|lists| lists[..] != [b"any"]);
        let lists = match lists {
            Some(lists) => {
                let read = |text: &Vec<u8>| list(text, config, Some(to)).ok();
                lists.iter().filter_map(read).collect()
            }
            None => {
                let all = Method::ALL.into_iter();
                let able = all.filter(|method| method.enabled(config, Some(to)));
                able.map(|method| vec![(method, None)]).collect()
            }
        };
        let asks = config.asks_for_pam();
        Self { lists, asks }
    }
    /// Whether a method is a next step.
    pub fn takes(&self, method: Method) -> bool {
        self.lists.iter().any(|list| list[0].0 == method)
    }
    /// Whether the server has what a next step by this method asks for. A device that it does not
    /// have is no reason to stop, and nobody gets past the step.
    pub fn has(&self, method: Method) -> bool {
        let able = self.asks || method != Method::Interactive;
        able && self.lists.iter().any(|list| fits(&list[0], method))
    }
    /// The next steps, as a client reads them. A client tries `none` by itself.
    pub fn offers(&self) -> String {
        let all = Method::ALL[1..]
            .iter()
            .filter(|method| self.takes(**method));
        all.map(|method| method.name())
            .collect::<Vec<_>>()
            .join(",")
    }
    /// No password counts any more, nor an answer. What is left are the lists without either.
    pub fn end_passwords(&mut self) {
        let is_other =
            |(method, _): &Step| !matches!(method, Method::Password | Method::Interactive);
        self.lists.retain(|list| list.iter().all(is_other));
    }
    /// A step is done. The answer is whether it was the last one of a list.
    pub fn done(&mut self, method: Method) -> bool {
        for list in &mut self.lists {
            if fits(&list[0], method) {
                list.remove(0);
            }
        }
        self.lists.iter().any(Vec::is_empty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::tests::settings;

    /// The methods that a client reads of at first and after each of these, and whether the last
    /// one lets it in.
    fn walk(text: &str, done: &[Method]) -> (Vec<String>, bool) {
        let settings = settings(&[], text);
        let mut steps = Steps::new(&settings.config, &Connection::default());
        let mut seen = vec![steps.offers()];
        for (at, method) in done.iter().enumerate() {
            assert!(steps.takes(*method));
            if steps.done(*method) {
                assert_eq!(at + 1, done.len());
                return (seen, true);
            }
            seen.push(steps.offers());
        }
        (seen, false)
    }

    // The original's clients read the same.
    #[test]
    fn a_login_follows_a_list_to_its_end() {
        use Method::{Interactive, Key, Nothing, Password};
        let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
        let all = "publickey,password,keyboard-interactive";
        assert_eq!(walk("", &[Password]), (names(&[all]), true));
        assert_eq!(walk("", &[Nothing]), (names(&[all]), true));
        let two = "AuthenticationMethods publickey,password publickey,keyboard-interactive";
        let both = names(&["publickey", "password,keyboard-interactive"]);
        assert_eq!(walk(two, &[Key, Interactive]), (both, true));
        let twice = "AuthenticationMethods publickey,publickey";
        let keys = names(&["publickey", "publickey"]);
        assert_eq!(walk(twice, &[Key, Key]), (keys, true));
        // Each list goes on by itself.
        let ways = "AuthenticationMethods publickey,password password,publickey";
        let seen = names(&["publickey,password", "password"]);
        assert_eq!(walk(ways, &[Key, Password]), (seen, true));
        for (device, fits) in [("pam", true), ("bsdauth", false)] {
            let text = format!("UsePAM yes\nAuthenticationMethods keyboard-interactive:{device}");
            assert_eq!(walk(&text, &[Interactive]).1, fits, "{device}");
            let settings = settings(&[], &text);
            let steps = Steps::new(&settings.config, &Connection::default());
            assert!(steps.takes(Interactive) && steps.has(Interactive) == fits);
        }
        // PasswordAuthentication no is enough to keep passwords out, but where PAM asks.
        for (pam, asks) in [
            ("", false),
            ("UsePAM no", false),
            ("UsePAM yes\nUsePAM no", true),
        ] {
            let settings = settings(&[], &format!("PasswordAuthentication no\n{pam}"));
            let steps = Steps::new(&settings.config, &Connection::default());
            assert_eq!(steps.offers(), "publickey,keyboard-interactive");
            assert_eq!(steps.has(Interactive), asks, "{pam}");
        }
        let off = "PasswordAuthentication no\nAuthenticationMethods password,publickey publickey";
        assert_eq!(walk(off, &[Key]), (names(&["publickey"]), true));
        let none = "PasswordAuthentication no\nKbdInteractiveAuthentication no";
        assert_eq!(walk(none, &[]).0, ["publickey"]);
    }
}
