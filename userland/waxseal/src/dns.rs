//! The answers to dns-01 challenges (RFC 8555 section 8.4): TXT records that a provider of
//! name servers takes over its interface, or that a name server of our own has.
mod cloudflare;
mod desec;
mod google;
mod infomaniak;
mod rfc2136;
mod route53;
mod standalone;
#[cfg(test)]
mod tests;

use crate::answer::Wanted;
use crate::conf::{Conf, Item, OPTIONS};
use crate::options::Value;
use crate::web::{Answer, Call, Web};
use crate::{files, stop, talk::shown, talk::Talk, Failure, Run};
use bu_json::Json;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

/// One of the plug-ins.
pub struct Plugin {
    pub name: &'static str,
    pub about: &'static str,
    /// Whose credentials it asks for. Empty if it can do without.
    owner: &'static str,
    /// How many seconds the servers get to pass a record on, if no option says it.
    wait: i64,
    begin: for<'r> fn(&'r Run<'r>, &Plugin) -> Result<Box<dyn Provider + 'r>, Failure>,
}
pub const PLUGINS: [Plugin; 7] = [
    Plugin {
        name: "dns-cloudflare",
        about: "Answers DNS challenges with records at Cloudflare.",
        owner: "Cloudflare",
        wait: 10,
        begin: cloudflare::begin,
    },
    Plugin {
        name: "dns-desec",
        about: "Answers DNS challenges with records at deSEC.",
        owner: "deSEC",
        wait: 80,
        begin: desec::begin,
    },
    Plugin {
        name: "dns-google",
        about: "Answers DNS challenges with records in Google Cloud DNS.",
        owner: "",
        wait: 60,
        begin: google::begin,
    },
    Plugin {
        name: "dns-infomaniak",
        about: "Answers DNS challenges with records at Infomaniak.",
        owner: "Infomaniak",
        wait: 120,
        begin: infomaniak::begin,
    },
    Plugin {
        name: "dns-rfc2136",
        about:
            "Answers DNS challenges with updates (RFC 2136) that a key signs, as BIND, Knot, and \
                PowerDNS take them.",
        owner: "RFC 2136",
        wait: 60,
        begin: rfc2136::begin,
    },
    Plugin {
        name: "dns-route53",
        about: "Answers DNS challenges with records in Amazon Route 53.",
        owner: "",
        wait: 0,
        begin: route53::begin,
    },
    Plugin {
        name: "dns-standalone",
        about:
            "Answers DNS challenges with a small name server of its own, to which an NS record of \
                _acme-challenge has to lead.",
        owner: "",
        wait: 0,
        begin: standalone::begin,
    },
];
/// Whether an option belongs to one of them, by its key.
pub fn owns(key: &str) -> bool {
    PLUGINS.iter().any(|own| key.starts_with(&own.key("")))
}
pub fn plugin(name: &str) -> Option<&'static Plugin> {
    PLUGINS.iter().find(|own| own.name == name)
}
impl Plugin {
    /// The key of one of its options, such as dns_cloudflare_credentials.
    pub fn key(&self, option: &str) -> String {
        format!("{}_{option}", self.name.replace('-', "_"))
    }
    /// Put the options that it goes by into the settings of a certificate.
    pub fn remember(&self, conf: &mut Conf, run: &Run) {
        for option in [
            "propagation_seconds",
            "project",
            "address",
            "ipv6_address",
            "port",
        ] {
            let key = self.key(option);
            match run.options.value(&key) {
                Some(Value::Number(number)) => {
                    conf.set(OPTIONS, &key, Item::Text(number.to_string()));
                }
                Some(Value::Text(text)) => conf.set(OPTIONS, &key, Item::Text(text.clone())),
                _ => {}
            }
        }
        let key = self.key("credentials");
        let path = run.options.path(&key).map(|path| shown(&path));
        if let Some(path) = path.or_else(|| run.credentials.borrow().clone()) {
            conf.set(OPTIONS, &key, Item::Text(path));
        }
    }
    fn waits(&self, run: &Run) -> i64 {
        let own = run.options.number(&self.key("propagation_seconds"));
        own.unwrap_or(self.wait)
    }
    /// What may have gone wrong.
    pub fn hint(&self, run: &Run) -> String {
        let own = self.name;
        let more = match own {
            "dns-route53" => ".".into(),
            "dns-standalone" => format!(
                ". The name _acme-challenge of each of them needs an NS record that leads to this \
                 machine, and port {} has to be open for UDP and TCP.",
                run.options.number("dns_standalone_port").unwrap_or(53)
            ),
            _ => format!(
                ", or try increasing --{own}-propagation-seconds (currently {} seconds).",
                self.waits(run)
            ),
        };
        let hosts = match own {
            "dns-standalone" => "lead here",
            _ => "are hosted by this DNS provider",
        };
        format!(
            "verify the DNS TXT records created by --{own}. Ensure the above domains {hosts}{more}"
        )
    }
}

/// Where records can be put.
trait Provider {
    /// Add a TXT record, beside those that this run gave the name.
    fn add(&mut self, name: &str, text: &str) -> Result<(), Failure>;
    /// Take that record away again, and no other.
    fn remove(&mut self, name: &str, text: &str) -> Result<(), Failure>;
    /// Wait until the provider says that its servers have all of it. False if it cannot say.
    fn settle(&mut self) -> Result<bool, Failure> {
        Ok(false)
    }
}
/// How often to begin again where somebody else changes the records of a name at the same time.
const TRIES: u64 = 6;
/// Change the records of a name that a provider only changes together. A step reads them, writes
/// them with one of ours more or less, and says whether they are as they should be. If they
/// changed in between, the provider wrote nothing, and the step reads them again.
fn change(name: &str, mut step: impl FnMut() -> Result<bool, Failure>) -> Result<(), Failure> {
    for tries in 0..TRIES {
        stop::sleep(Duration::from_millis(tries * tries * 200))?;
        if step()? {
            return Ok(());
        }
    }
    Err(Failure::Plain(format!(
        "The TXT records of {name} changed each time that waxseal was about to change them"
    )))
}
/// The records of one order. They are gone once this is dropped.
pub struct Records<'r> {
    run: &'r Run<'r>,
    provider: Box<dyn Provider + 'r>,
    /// The names with their texts, and whether the provider took each.
    done: Vec<(String, String, bool)>,
}
impl Drop for Records<'_> {
    fn drop(&mut self) {
        // What is public now goes also after a signal.
        let _calm = stop::later();
        for (name, text, taken) in &self.done {
            let Err(failure) = self.provider.remove(name, text) else {
                continue;
            };
            let why = failure.text();
            let line = format!("The TXT record of {name} could not be deleted: {why}");
            if *taken {
                self.run.talk.warning(&line);
            } else {
                self.run.talk.debug(&line);
            }
        }
    }
}

pub fn put<'r>(
    run: &'r Run<'r>,
    plugin: &Plugin,
    wanted: &[Wanted],
) -> Result<Records<'r>, Failure> {
    let mut own = Records {
        run,
        provider: (plugin.begin)(run, plugin)?,
        done: Vec::new(),
    };
    for one in wanted {
        stop::check()?;
        let name = one.place();
        let done = own.provider.add(&name, &one.text);
        // A request without an answer can have done its work.
        own.done.push((name, one.text.clone(), done.is_ok()));
        done?;
    }
    let wait = plugin.waits(run);
    if !own.provider.settle()? && wait > 0 {
        run.talk.notice(&format!(
            "Waiting {wait} seconds for DNS changes to propagate"
        ));
        stop::sleep(Duration::from_secs(wait as u64))?;
    }
    Ok(own)
}

/// A name with those above it, the name itself first.
fn above(name: &str) -> impl Iterator<Item = &str> {
    let mut next = Some(name).filter(|name| !name.is_empty());
    std::iter::from_fn(move || {
        let own = next?;
        next = own.split_once('.').map(|(_, rest)| rest);
        Some(own)
    })
}
/// The same names as messages show them.
fn listed(name: &str) -> String {
    let all: Vec<_> = above(name).map(|name| format!("'{name}'")).collect();
    format!("[{}]", all.join(", "))
}

/// The file with what a provider wants to know of its customer.
struct Credentials {
    path: String,
    conf: Conf,
    /// What the names in it begin with.
    prefix: String,
}
impl Credentials {
    /// Read the file of the option, or of the user if there is none.
    fn read(run: &Run, plugin: &Plugin) -> Result<Self, Failure> {
        let key = plugin.key("credentials");
        let typed = run.options.path(&key).map(|path| shown(&path));
        let path = match typed {
            Some(path) => path,
            None => Self::ask(run, plugin)?,
        };
        // Its text goes into no message.
        let gone = |error: std::io::Error| match error.kind() {
            std::io::ErrorKind::NotFound => Failure::Plain(format!("File not found: {path}")),
            _ => Failure::io(&path, &error),
        };
        let text = files::read(Path::new(&path)).map_err(gone)?;
        let open = std::fs::metadata(&path);
        if open.is_ok_and(|own| own.permissions().mode() & 0o007 != 0) {
            run.talk.warning(&format!(
                "Unsafe permissions on credentials configuration file: {path}"
            ));
        }
        let wrong = |why: &str| {
            Failure::Plain(format!(
                "Error parsing credentials configuration '{path}': {why}"
            ))
        };
        let text = String::from_utf8(text).map_err(|_| wrong("it is not UTF-8"))?;
        let conf = Conf::parse(&text).map_err(|why| wrong(&why))?;
        let prefix = plugin.key("");
        Ok(Self { path, conf, prefix })
    }
    fn ask(run: &Run, plugin: &Plugin) -> Result<String, Failure> {
        let question = format!(
            "Input the path to your {} credentials INI file",
            plugin.owner
        );
        loop {
            let answer = run.talk.input(&question, "")?.ok_or_else(|| {
                Failure::Plain(format!(
                    "{} needs a file with credentials (--{0}-credentials)",
                    plugin.name
                ))
            })?;
            let path = std::path::absolute(&answer).map_or(answer, |path| shown(&path));
            if Path::new(&path).is_file() {
                *run.credentials.borrow_mut() = Some(path.clone());
                return Ok(path);
            }
            run.talk.error(&format!("File not found: {path}"));
        }
    }
    /// A value by the end of its name. One that is empty counts as absent.
    fn get(&self, name: &str) -> Option<String> {
        let item = self.conf.get(&[], &format!("{}{name}", self.prefix))?;
        Some(item.list().join(",")).filter(|text| !text.is_empty())
    }
    /// The values with these names, or what is missing with its description.
    fn all<const N: usize>(&self, names: [(&str, &str); N]) -> Result<[String; N], Failure> {
        let found = names.map(|(name, _)| self.get(name));
        let missing: Vec<_> = names
            .iter()
            .zip(&found)
            .filter(|(_, found)| found.is_none())
            .map(|((name, about), _)| {
                format!(
                    "\n * Property \"{}{name}\" not found (should be {about}).",
                    self.prefix
                )
            })
            .collect();
        if missing.is_empty() {
            return Ok(found.map(Option::unwrap_or_default));
        }
        let word = if missing.len() == 1 {
            "property"
        } else {
            "properties"
        };
        Err(Failure::Plain(format!(
            "Missing {word} in credentials configuration file {}:{}",
            self.path,
            missing.concat()
        )))
    }
    /// Trouble with what the file says.
    fn wrong(&self, why: &str) -> Failure {
        Failure::Plain(format!("{}: {why}", self.path))
    }
}

/// The interface of a provider: HTTP with fields that say who we are.
struct Api<'r> {
    web: Web<'r>,
    /// What the messages call it.
    name: &'static str,
    /// What each address begins with.
    base: String,
    fields: Vec<(&'static str, String)>,
}
impl<'r> Api<'r> {
    fn new(talk: &'r Talk, name: &'static str, base: &str) -> Result<Self, Failure> {
        let agent = format!("{}/{}", crate::NAME, env!("CARGO_PKG_VERSION"));
        Ok(Self {
            web: Web::new(talk, agent, true)?,
            name,
            base: base.into(),
            fields: Vec::new(),
        })
    }
    /// Send a request, with JSON if there is any, and get the answer whatever its status.
    fn send(&mut self, method: &str, path: &str, body: Option<&Json>) -> Result<Answer, Failure> {
        let text = body.map(Json::to_string);
        let call = Call {
            method,
            kind: "application/json",
            fields: &self.fields,
            body: text.as_deref(),
            ..Call::default()
        };
        self.web.call(&format!("{}{path}", self.base), &call)
    }
    /// The JSON of an answer.
    fn json(&self, answer: &Answer) -> Result<Json, Failure> {
        let text = std::str::from_utf8(&answer.body).ok();
        let read = text.and_then(|text| Json::parse(text).ok());
        read.ok_or_else(|| {
            Failure::Plain(format!(
                "{} answered with status {} and no JSON",
                self.name, answer.status
            ))
        })
    }
}
/// A text of somebody else's as it goes into a message.
fn clean(text: &str) -> String {
    crate::acme::clean(text)
}
/// A value inside of the query of an address.
fn escape(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(byte.into());
        } else {
            out += &format!("%{byte:02X}");
        }
    }
    out
}

#[test]
fn names_above_a_name() {
    let all: Vec<_> = above("_acme-challenge.a.example").collect();
    assert_eq!(all, ["_acme-challenge.a.example", "a.example", "example"]);
    assert_eq!(listed("a.example"), "['a.example', 'example']");
    assert_eq!(above("").count(), 0);
}
#[test]
fn values_in_a_query() {
    assert_eq!(escape("a-_.~+/ \"é"), "a-_.~%2B%2F%20%22%C3%A9");
}
