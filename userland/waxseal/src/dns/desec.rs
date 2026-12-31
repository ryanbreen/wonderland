//! Records at deSEC.
use super::{change, clean, escape, Api, Credentials, Plugin, Provider};
use crate::acme::{at, text as field};
use crate::{stop, Failure, Run};
use bu_json::Json;
use std::collections::BTreeMap;
use std::time::Duration;

const BASE: &str = "https://desec.io/api/v1";
/// The longest wait that the server can ask for, as it takes only so many requests in a
/// minute.
const LONGEST: u64 = 120;

pub struct Desec<'r> {
    api: Api<'r>,
    /// The zone that a name is in, with the least time that others may keep its records.
    zones: BTreeMap<String, (String, u32)>,
}
pub fn begin<'r>(run: &'r Run<'r>, plugin: &Plugin) -> Result<Box<dyn Provider + 'r>, Failure> {
    let own = Credentials::read(run, plugin)?;
    let [token] = own.all([("token", "the token of your account at deSEC")])?;
    let base = own.get("endpoint").unwrap_or_else(|| BASE.into());
    let mut api = Api::new(run.talk, "deSEC", base.trim_end_matches('/'))?;
    api.fields = vec![("Authorization", format!("Token {token}"))];
    Ok(Box::new(of(api)))
}
pub fn of(api: Api) -> Desec {
    Desec {
        api,
        zones: BTreeMap::new(),
    }
}

impl Desec<'_> {
    /// Ask, and wait if the server has had too many requests. None is a place that is not
    /// there.
    fn ask(
        &mut self,
        method: &str,
        path: &str,
        body: Option<&Json>,
    ) -> Result<Option<Json>, Failure> {
        let mut tries = 0;
        let answer = loop {
            let answer = self.api.send(method, path, body)?;
            tries += 1;
            if answer.status != 429 || tries == 5 {
                break answer;
            }
            let wait = answer.header("Retry-After");
            let wait = wait.and_then(|own| own.trim().parse().ok()).unwrap_or(5);
            stop::sleep(Duration::from_secs(LONGEST.min(wait)))?;
        };
        match answer.status {
            404 => Ok(None),
            204 => Ok(Some(Json::Null)),
            200..=299 => self.api.json(&answer).map(Some),
            status => Err(Failure::Plain(format!(
                "deSEC answered with status {status}: {}",
                clean(String::from_utf8_lossy(&answer.body).trim())
            ))),
        }
    }
    fn zone(&mut self, name: &str) -> Result<(String, u32), Failure> {
        if let Some(own) = self.zones.get(name) {
            return Ok(own.clone());
        }
        let path = format!("/domains/?owns_qname={}", escape(name));
        let found = self.ask("GET", &path, None)?;
        let first = match &found {
            Some(Json::Array(all)) => all.first(),
            _ => None,
        };
        let own = first.and_then(|own| {
            let least = match at(own, "minimum_ttl") {
                Some(Json::Number(least)) => least.parse().ok(),
                _ => None,
            };
            Some((field(own, "name")?, least.unwrap_or(3600)))
        });
        // The rest of the name goes into addresses.
        let own = own.filter(|(zone, _)| name.ends_with(&format!(".{zone}")));
        let own = own.ok_or_else(|| {
            Failure::Plain(format!(
                "The account at deSEC has no domain that {name} is in"
            ))
        })?;
        self.zones.insert(name.into(), own.clone());
        Ok(own)
    }
    /// Give a name one text more or one less. True means that it was so already. deSEC takes no
    /// condition along with a change, so a second look shows whether somebody else, who read the
    /// records ahead of it, wrote them behind it.
    fn change(&mut self, name: &str, text: &str, goes: bool) -> Result<bool, Failure> {
        let (zone, least) = self.zone(name)?;
        let below = &name[..name.len() - zone.len() - 1];
        let place = format!("/domains/{}/rrsets/", escape(&zone));
        let path = format!("{place}{}/TXT/", escape(below));
        let old = self.ask("GET", &path, None)?;
        let old = old.as_ref();
        let mut texts = match old.and_then(|own| at(own, "records")) {
            Some(Json::Array(all)) => all.clone(),
            _ => Vec::new(),
        };
        let quoted = format!("\"{text}\"");
        let has = |own: &Json| matches!(own, Json::String(own) if *own == quoted);
        if texts.iter().any(has) != goes {
            return Ok(true);
        }
        if goes {
            texts.retain(|own| !has(own));
        } else {
            texts.push(quoted.clone().into());
        }
        let life = old.and_then(|own| at(own, "ttl").cloned());
        // Without records, the name has none of this type anymore.
        let new = Json::object([
            ("subname", below.into()),
            ("type", "TXT".into()),
            ("ttl", life.unwrap_or_else(|| Json::number(least))),
            ("records", Json::Array(texts)),
        ]);
        let done = self.ask("PATCH", &place, Some(&Json::Array(vec![new])))?;
        done.map(|_| false)
            .ok_or_else(|| Failure::Plain(format!("deSEC does not know the domain {zone}")))
    }
}
impl Provider for Desec<'_> {
    fn add(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        change(name, || self.change(name, text, false))
    }
    fn remove(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        change(name, || self.change(name, text, true))
    }
}
