//! Which names, subkeys, and signatures are taken: `--import-filter` and `--export-filter` with
//! the expressions of gpg(1), "FILTER EXPRESSIONS".
use bu_pgp::{
    key::PublicKey,
    keyblock::{KeyState, Keyblock, State, AUTHENTICATES, CERTIFIES, ENCRYPTS, SIGNS},
    say::{day, shown, Failure, Result},
    signature::{mailbox, Signature},
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Sign {
    Has,
    HasNot,
    Is,
    IsNot,
    Same,
    Other,
    Most,
    Less,
    More,
    Least,
    TextMost,
    TextLess,
    TextMore,
    TextLeast,
    Some,
    Empty,
}
const SIGNS_OF: [(&str, Sign); 18] = [
    ("=~", Sign::Has),
    ("!~", Sign::HasNot),
    ("==", Sign::Same),
    ("!=", Sign::Other),
    ("<>", Sign::IsNot),
    ("<=", Sign::Most),
    (">=", Sign::Least),
    ("=", Sign::Is),
    ("<", Sign::Less),
    (">", Sign::More),
    ("-le", Sign::TextMost),
    ("-lt", Sign::TextLess),
    ("-gt", Sign::TextMore),
    ("-ge", Sign::TextLeast),
    ("-n", Sign::Some),
    ("-z", Sign::Empty),
    // The same as a comparison with zero.
    ("-t", Sign::Other),
    ("-f", Sign::Same),
];
#[derive(Clone, Debug, PartialEq)]
struct Term {
    name: String,
    sign: Sign,
    value: String,
    exact: bool,
}
/// All terms of a group have to hold, for one of the groups.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter(Vec<Vec<Term>>);

/// A number as C has it, up to what is none.
fn number(text: &str) -> i64 {
    let text = text.trim_start();
    let (minus, text) = match text.strip_prefix('-') {
        Some(own) => (true, own),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let (base, text) = match text.strip_prefix("0x").or(text.strip_prefix("0X")) {
        Some(own) => (16, own),
        None if text.starts_with('0') => (8, text),
        None => (10, text),
    };
    let digits = text.chars().map_while(|own| own.to_digit(base));
    let own = digits.fold(0_i64, |all, own| {
        all.saturating_mul(base.into()).saturating_add(own.into())
    });
    if minus {
        -own
    } else {
        own
    }
}
impl Filter {
    fn add(&mut self, text: &str) -> std::result::Result<(), String> {
        let bad = |why: &str| format!("error in the filter '{}': {why}", shown(text.as_bytes()));
        let mut rest = text.trim_start();
        let mut starts = true;
        while starts || !rest.trim().is_empty() {
            rest = rest.trim_start();
            if let Some(own) = rest.strip_prefix("||") {
                self.0.push(Vec::new());
                rest = own;
            } else if let Some(own) = rest.strip_prefix("&&") {
                rest = own;
            } else if !starts {
                return Err(bad("no operator between two parts"));
            }
            starts = false;
            let (mut exact, mut whole, mut spaces) = (false, false, false);
            loop {
                rest = rest.trim_start();
                let Some((flag, own)) = rest.split_once(char::is_whitespace) else {
                    break;
                };
                match flag {
                    "--" => whole = true,
                    "-c" => exact = true,
                    "-t" => spaces = true,
                    _ => break,
                }
                rest = own;
            }
            let size = rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '/');
            let (name, own) = rest.split_at(size.unwrap_or(rest.len()));
            if name.is_empty() {
                return Err(bad("the name of a property is missing"));
            }
            let own = own.trim_start();
            let sign = SIGNS_OF.iter().find(|one| own.starts_with(one.0));
            let Some((word, sign)) = sign else {
                return Err(bad("an operator is missing"));
            };
            let own = &own[word.len()..];
            let bare = matches!(*word, "-n" | "-z" | "-t" | "-f");
            let end = match whole {
                true => own.len(),
                false => {
                    let ends = [own.find("&&"), own.find("||")];
                    ends.into_iter().flatten().min().unwrap_or(own.len())
                }
            };
            let (value, next) = own.split_at(end);
            let value = if spaces {
                value.strip_prefix(' ').unwrap_or(value)
            } else {
                value.trim()
            };
            if value.is_empty() != bare {
                return Err(bad(if bare {
                    "a value too many"
                } else {
                    "a value is missing"
                }));
            }
            let term = Term {
                // The scope only says what the name of a property says already.
                name: name.rsplit('/').next().unwrap_or(name).to_owned(),
                sign: *sign,
                value: if matches!(*word, "-t" | "-f") {
                    "0".into()
                } else {
                    value.to_owned()
                },
                exact,
            };
            if self.0.is_empty() {
                self.0.push(Vec::new());
            }
            if let Some(last) = self.0.last_mut() {
                last.push(term);
            }
            rest = next;
        }
        Ok(())
    }
    /// The filters by their names, out of `NAME=EXPRESSION`.
    pub fn read(all: &[String], names: [&str; 2]) -> Result<[Option<Self>; 2]> {
        let mut own = [None, None];
        for text in all {
            let (name, expression) = text.split_once('=').unwrap_or((text, ""));
            let Some(at) = names.iter().position(|one| *one == name) else {
                let text = format!("the filter '{}' is not here", shown(name.as_bytes()));
                return Err(Failure::new(text, 1));
            };
            let filter: &mut Self = own[at].get_or_insert_default();
            filter.add(expression).map_err(|own| Failure::new(own, 1))?;
        }
        Ok(own)
    }
    pub fn holds(&self, get: &dyn Fn(&str) -> String) -> bool {
        self.0
            .iter()
            .any(|all| all.iter().all(|own| own.holds(get)))
    }
}
impl Term {
    fn holds(&self, get: &dyn Fn(&str) -> String) -> bool {
        let (has, wanted) = (get(&self.name), self.value.clone());
        let (has, wanted) = match self.exact {
            true => (has, wanted),
            false => (has.to_lowercase(), wanted.to_lowercase()),
        };
        let numbers = || (number(&has), number(&wanted));
        match self.sign {
            Sign::Has => has.contains(&wanted),
            Sign::HasNot => !has.contains(&wanted),
            Sign::Is => has == wanted,
            Sign::IsNot => has != wanted,
            Sign::Same => numbers().0 == numbers().1,
            Sign::Other => numbers().0 != numbers().1,
            Sign::Most => numbers().0 <= numbers().1,
            Sign::Less => numbers().0 < numbers().1,
            Sign::More => numbers().0 > numbers().1,
            Sign::Least => numbers().0 >= numbers().1,
            Sign::TextMost => has <= wanted,
            Sign::TextLess => has < wanted,
            Sign::TextMore => has > wanted,
            Sign::TextLeast => has >= wanted,
            Sign::Some => !has.is_empty(),
            Sign::Empty => has.is_empty(),
        }
    }
}
fn flag(own: bool) -> String {
    u8::from(own).to_string()
}
fn date(own: Option<u64>) -> String {
    own.map(day).unwrap_or_default()
}
/// What a filter can ask about a name.
pub fn of_user(block: &Keyblock, state: &State, at: usize, name: &str) -> String {
    let (user, own) = (&block.users[at], &state.users[at]);
    match name {
        "uid" if user.is_name => String::from_utf8_lossy(&user.name).into_owned(),
        "mbox" => {
            let own = mailbox(&user.name).filter(|_| user.is_name);
            String::from_utf8_lossy(&own.unwrap_or_default()).into_owned()
        }
        "primary" => flag(state.main == Some(at)),
        "expired" => flag(own.expired),
        "revoked" => flag(own.revoked.is_some()),
        _ => of_key(&block.primary, &state.primary, false, 0, name),
    }
}
pub fn of_key(key: &PublicKey, state: &KeyState, secret: bool, now: u64, name: &str) -> String {
    match name {
        "algostr" => key.kind(),
        "key_algo" => key.algorithm.to_string(),
        "key_size" => key.size().to_string(),
        "key_created" => key.created.to_string(),
        "key_created_d" => date(Some(key.created.into())),
        "key_expires" => state.expires.unwrap_or(0).to_string(),
        "key_expires_d" => date(state.expires),
        "fpr" => key.hex(),
        "expired" => flag(state.is_expired(now)),
        "revoked" => flag(state.revoked.is_some()),
        "disabled" => flag(false),
        "secret" => flag(secret),
        "usage" => {
            let all = [
                (ENCRYPTS, 'e'),
                (CERTIFIES, 'c'),
                (SIGNS, 's'),
                (AUTHENTICATES, 'a'),
            ];
            all.iter()
                .filter(|own| state.usage & own.0 != 0)
                .map(|own| own.1)
                .collect()
        }
        _ => String::new(),
    }
}
pub fn of_sig(sig: &Signature, now: u64, name: &str) -> String {
    match name {
        "sig_created" => sig.created.to_string(),
        "sig_created_d" => date(Some(sig.created.into())),
        "sig_expires" => sig.expires().unwrap_or(0).to_string(),
        "sig_expires_d" => date(sig.expires()),
        "sig_algo" => sig.algorithm.to_string(),
        "sig_digest_algo" => sig.hash.0.to_string(),
        "expired" => flag(sig.is_expired(now)),
        _ => String::new(),
    }
}

#[test]
fn a_filter_reads_as_the_page_says() {
    let get = |name: &str| match name {
        "uid" => "Alfa Test".to_owned(),
        "n" => "255".to_owned(),
        _ => String::new(),
    };
    let holds = |all: &[&str]| {
        let all: Vec<String> = all.iter().map(|own| format!("keep-uid={own}")).collect();
        let own = Filter::read(&all, ["keep-uid", "drop-sig"]);
        own.map(|own| own[0].as_ref().is_some_and(|own| own.holds(&get)))
    };
    let four = [
        "uid =~ Alfa",
        "&& uid !~ Test",
        "|| uid =~ Alpha",
        "uid !~ Test",
    ];
    assert_eq!(holds(&four), Ok(false));
    assert_eq!(holds(&["uid =~ alfa", "|| uid =~ Alpha"]), Ok(true));
    assert_eq!(holds(&["-c uid =~ alfa"]), Ok(false));
    assert_eq!(holds(&["uid = alfa test&&n==0xff && n > 254"]), Ok(true));
    assert_eq!(holds(&["none -z && uid -n && n -t"]), Ok(true));
    assert_eq!(holds(&["-- uid = a||b"]), Ok(false));
    for bad in ["", "uid", "uid =", "= x", "uid = a || ", "uid -n x"] {
        assert!(holds(&[bad]).is_err(), "{bad}");
    }
}
