//! The answers to dns-01 challenges (RFC 8555 section 8.4): TXT records that a provider of
//! name servers takes over its interface, or that a name server of our own has.
mod cloudflare;
mod desec;
mod digitalocean;
mod dnsimple;
mod dnsmadeeasy;
mod gehirn;
mod google;
mod infomaniak;
mod linode;
mod luadns;
mod nsone;
mod numbered;
mod ovh;
mod rfc2136;
mod route53;
mod sakuracloud;
mod standalone;
#[cfg(test)]
mod tests;

use crate::acme::{at, clean};
use crate::answer::Wanted;
use crate::conf::{Conf, Item, OPTIONS};
use crate::options::Value;
use crate::web::{Answer, Call, Web};
use crate::{files, stop, talk::shown, talk::Talk, Failure, Run};
use bu_json::Json;
use std::collections::BTreeMap;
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
pub const PLUGINS: [Plugin; 16] = [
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
        name: "dns-digitalocean",
        about: "Answers DNS challenges with records at DigitalOcean.",
        owner: "DigitalOcean",
        wait: 10,
        begin: digitalocean::begin,
    },
    Plugin {
        name: "dns-dnsimple",
        about: "Answers DNS challenges with records at DNSimple.",
        owner: "DNSimple",
        wait: 30,
        begin: dnsimple::begin,
    },
    Plugin {
        name: "dns-dnsmadeeasy",
        about: "Answers DNS challenges with records at DNS Made Easy.",
        owner: "DNS Made Easy",
        wait: 60,
        begin: dnsmadeeasy::begin,
    },
    Plugin {
        name: "dns-gehirn",
        about: "Answers DNS challenges with records at Gehirn.",
        owner: "Gehirn",
        wait: 30,
        begin: gehirn::begin,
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
        name: "dns-linode",
        about: "Answers DNS challenges with records at Linode.",
        owner: "Linode",
        wait: 120,
        begin: linode::begin,
    },
    Plugin {
        name: "dns-luadns",
        about: "Answers DNS challenges with records at LuaDNS.",
        owner: "LuaDNS",
        wait: 30,
        begin: luadns::begin,
    },
    Plugin {
        name: "dns-nsone",
        about: "Answers DNS challenges with records at NS1.",
        owner: "NS1",
        wait: 30,
        begin: nsone::begin,
    },
    Plugin {
        name: "dns-ovh",
        about: "Answers DNS challenges with records at OVH.",
        owner: "OVH",
        wait: 30,
        begin: ovh::begin,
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
        name: "dns-sakuracloud",
        about: "Answers DNS challenges with records at Sakura Cloud.",
        owner: "Sakura Cloud",
        wait: 90,
        begin: sakuracloud::begin,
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
/// What a name has with a text of ours more or less. None if it is so already.
fn altered(
    mut all: Vec<Json>,
    goes: bool,
    own: Json,
    is: impl Fn(&Json) -> bool,
) -> Option<Vec<Json>> {
    if all.iter().any(&is) != goes {
        return None;
    }
    if goes {
        all.retain(|own| !is(own));
    } else {
        all.push(own);
    }
    Some(all)
}
/// The values that a name had beside ours ahead of our last change.
#[derive(Default)]
struct Others(Vec<Json>);
impl Others {
    /// Put those behind the list that are no longer in it, since somebody else wrote it as a whole
    /// at the same time. False means that all of them are there. Each comes back once, so that one
    /// that somebody deletes stays away.
    fn put_back(&mut self, all: &mut Vec<Json>, same: impl Fn(&Json, &Json) -> bool) -> bool {
        let count = all.len();
        for old in std::mem::take(&mut self.0) {
            if !all.iter().any(|own| same(own, &old)) {
                all.push(old);
            }
        }
        all.len() > count
    }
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
/// What a record of ours is for.
fn domain(name: &str) -> &str {
    name.split_once('.').map_or(name, |(_, rest)| rest)
}
/// The same names as messages show them.
fn listed(name: &str) -> String {
    let all: Vec<_> = above(name).map(|name| format!("'{name}'")).collect();
    format!("[{}]", all.join(", "))
}

/// A zone of a provider.
#[derive(Clone)]
struct Zone {
    name: String,
    /// What the provider knows it by.
    id: String,
}
impl Zone {
    /// The part of a name that is below the zone.
    fn below<'n>(&self, name: &'n str) -> &'n str {
        let own = name.strip_suffix(self.name.as_str());
        own.map_or(name, |own| own.trim_end_matches('.'))
    }
}
/// The zones that names are in, as far as we have looked for them.
struct Zones {
    owner: &'static str,
    known: BTreeMap<String, Zone>,
}
impl Zones {
    fn new(owner: &'static str) -> Self {
        let known = BTreeMap::new();
        Self { owner, known }
    }
    /// The zone of a record: the longest name above it that the account has, or its own name,
    /// which can be a zone by itself.
    fn of(
        &mut self,
        name: &str,
        mut look: impl FnMut(&str) -> Result<Option<String>, Failure>,
    ) -> Result<Zone, Failure> {
        if let Some(own) = self.known.get(name) {
            return Ok(own.clone());
        }
        for zone in above(name) {
            if let Some(id) = look(zone)? {
                let zone = zone.to_string();
                let own = Zone { name: zone, id };
                self.known.insert(name.into(), own.clone());
                return Ok(own);
            }
        }
        Err(Failure::Plain(format!(
            "The account at {} has no domain for {}, using the names: {}.",
            self.owner,
            domain(name),
            listed(name)
        )))
    }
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

/// The fields that sign a request, from its method, its address, and its body.
type Sign = Box<dyn Fn(&str, &str, &str) -> Vec<(&'static str, String)>>;

/// The interface of a provider: HTTP with fields that say who we are.
struct Api<'r> {
    web: Web<'r>,
    /// What the messages call it.
    name: &'static str,
    /// What each address begins with.
    base: String,
    fields: Vec<(&'static str, String)>,
    sign: Option<Sign>,
}
/// How long a provider can have us wait that has had too many requests.
const LONGEST: u64 = 120;

impl<'r> Api<'r> {
    fn new(talk: &'r Talk, name: &'static str, base: &str) -> Result<Self, Failure> {
        let agent = format!("{}/{}", crate::NAME, env!("CARGO_PKG_VERSION"));
        Ok(Self {
            web: Web::new(talk, agent, true)?,
            name,
            base: base.into(),
            fields: Vec::new(),
            sign: None,
        })
    }
    /// Send a request, with JSON if there is any, and get the answer whatever its status.
    fn send(&mut self, method: &str, path: &str, body: Option<&Json>) -> Result<Answer, Failure> {
        let text = body.map(Json::to_string);
        let address = format!("{}{path}", self.base);
        let mut fields = self.fields.clone();
        if let Some(sign) = &self.sign {
            fields.extend(sign(method, &address, text.as_deref().unwrap_or("")));
        }
        let call = Call {
            method,
            kind: "application/json",
            fields: &fields,
            body: text.as_deref(),
            ..Call::default()
        };
        self.web.call(&address, &call)
    }
    /// The same, again and again as long as the provider has had too many requests.
    fn patiently(
        &mut self,
        method: &str,
        path: &str,
        body: Option<&Json>,
    ) -> Result<Answer, Failure> {
        for _ in 0..4 {
            let answer = self.send(method, path, body)?;
            if answer.status != 429 {
                return Ok(answer);
            }
            let wait = answer.header("Retry-After");
            let wait = wait.and_then(|own| own.trim().parse().ok()).unwrap_or(5);
            stop::sleep(Duration::from_secs(LONGEST.min(wait)))?;
        }
        self.send(method, path, body)
    }
    /// The JSON of an answer, or None if the place that we asked for is not there.
    fn good(&self, answer: &Answer) -> Result<Option<Json>, Failure> {
        match answer.status {
            404 => Ok(None),
            200..=299 if answer.body.trim_ascii().is_empty() => Ok(Some(Json::Null)),
            200..=299 => self.json(answer).map(Some),
            status => {
                let why = self.json(answer).ok().and_then(|own| words(&own));
                let why = why.unwrap_or_else(|| "it does not say why".into());
                let why: String = clean(&why).chars().take(500).collect();
                Err(Failure::Plain(format!(
                    "{} answered with status {status}: {why}",
                    self.name
                )))
            }
        }
    }
    /// Ask, and get the JSON of the answer.
    fn ask(
        &mut self,
        method: &str,
        path: &str,
        body: Option<&Json>,
    ) -> Result<Option<Json>, Failure> {
        let answer = self.patiently(method, path, body)?;
        self.good(&answer)
    }
    /// Change something at a place that has to be there.
    fn write(&mut self, method: &str, path: &str, body: &Json) -> Result<Json, Failure> {
        let done = self.ask(method, path, Some(body))?;
        done.ok_or_else(|| self.gone())
    }
    fn gone(&self) -> Failure {
        Failure::Plain(format!("{} answered with status 404", self.name))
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
/// What an error says, wherever its words are.
fn words(error: &Json) -> Option<String> {
    match error {
        Json::String(own) => Some(own.clone()).filter(|own| !own.is_empty()),
        Json::Array(all) => {
            let all: Vec<_> = all.iter().filter_map(words).collect();
            Some(all.join("; ")).filter(|own| !own.is_empty())
        }
        Json::Object(_) => {
            let names = ["message", "reason", "error_msg", "errors", "error"];
            names.iter().find_map(|name| words(at(error, name)?))
        }
        _ => None,
    }
}
/// A number that can come as a text too.
fn number(json: &Json) -> Option<String> {
    match json {
        Json::Number(own) | Json::String(own) if !own.is_empty() => Some(own.clone()),
        _ => None,
    }
}
/// The numbers of records with their texts, which each provider has under a name of its own.
fn records(all: &[Json], text: &str) -> Vec<(String, String)> {
    let read = |own: &Json| Some((number(at(own, "id")?)?, crate::acme::text(own, text)?));
    all.iter().filter_map(read).collect()
}
/// A list that comes in pages. Each of them has the number of the last one, if there are more.
fn pages(
    mut get: impl FnMut(u32) -> Result<(Vec<Json>, Option<String>), Failure>,
) -> Result<Vec<Json>, Failure> {
    let mut all = Vec::new();
    for page in 1..=200 {
        let (some, last) = get(page)?;
        let done = some.is_empty();
        all.extend(some);
        let last = last.and_then(|own| own.trim().parse::<u32>().ok());
        if done || page >= last.unwrap_or(1) {
            break;
        }
    }
    Ok(all)
}
/// The field of a login with a name and a password (RFC 7617).
fn basic(name: &str, password: &str) -> (&'static str, String) {
    let field = bu_http::auth::basic_field(format!("{name}:{password}").as_bytes());
    let field = String::from_utf8_lossy(&field).into_owned();
    ("Authorization", field)
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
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
