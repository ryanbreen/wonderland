//! Records at Infomaniak.
use super::{above, clean, escape, listed, Api, Credentials, Plugin, Provider};
use crate::acme::{at, text as field};
use crate::{Failure, Run};
use bu_json::Json;
use std::collections::BTreeMap;

const BASE: &str = "https://api.infomaniak.com";

pub struct Infomaniak<'r> {
    api: Api<'r>,
    /// The domain that a name is in, with its number.
    zones: BTreeMap<String, (String, String)>,
    /// The numbers of the records that we made, by name and text.
    records: BTreeMap<(String, String), String>,
}
pub fn begin<'r>(run: &'r Run<'r>, plugin: &Plugin) -> Result<Box<dyn Provider + 'r>, Failure> {
    let own = Credentials::read(run, plugin)?;
    let [token] = own.all([("token", "the token of your account at Infomaniak")])?;
    let mut api = Api::new(run.talk, "Infomaniak", BASE)?;
    api.fields = vec![("Authorization", format!("Bearer {token}"))];
    Ok(Box::new(of(api)))
}
pub fn of(api: Api) -> Infomaniak {
    Infomaniak {
        api,
        zones: BTreeMap::new(),
        records: BTreeMap::new(),
    }
}

/// A number that can come as a text too.
fn number(json: &Json) -> Option<String> {
    match json {
        Json::Number(own) | Json::String(own) if !own.is_empty() => Some(own.clone()),
        _ => None,
    }
}
impl Infomaniak<'_> {
    /// Ask, and get the data of the answer.
    fn ask(&mut self, method: &str, path: &str, body: Option<&Json>) -> Result<Json, Failure> {
        let answer = self.api.send(method, path, body)?;
        let json = self.api.json(&answer)?;
        if answer.status / 100 == 2 && field(&json, "result").as_deref() == Some("success") {
            return Ok(at(&json, "data").cloned().unwrap_or(Json::Null));
        }
        let error = at(&json, "error");
        let why = error.and_then(|own| field(own, "description").or(field(own, "code")));
        let why = why.unwrap_or_else(|| "it does not say why".into());
        Err(Failure::Plain(format!(
            "Infomaniak answered with status {}: {}",
            answer.status,
            clean(&why)
        )))
    }
    fn zone(&mut self, name: &str) -> Result<(String, String), Failure> {
        let domain = name.split_once('.').map_or(name, |(_, rest)| rest);
        if let Some(own) = self.zones.get(domain) {
            return Ok(own.clone());
        }
        for zone in above(domain) {
            let path = format!(
                "/1/product?service_name=domain&customer_name={}",
                escape(zone)
            );
            let Json::Array(all) = self.ask("GET", &path, None)? else {
                continue;
            };
            let own = all
                .iter()
                .find(|own| field(own, "customer_name").as_deref() == Some(zone));
            if let Some(id) = own.and_then(|own| number(at(own, "id")?)) {
                let own = (zone.to_string(), id);
                self.zones.insert(domain.into(), own.clone());
                return Ok(own);
            }
        }
        Err(Failure::Plain(format!(
            "The account at Infomaniak has no domain for {domain}, using the names: {}.",
            listed(domain)
        )))
    }
}
impl Provider for Infomaniak<'_> {
    fn add(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        let (zone, id) = self.zone(name)?;
        let below = name.strip_suffix(&zone).unwrap_or(name);
        let record = Json::object([
            ("type", "TXT".into()),
            ("source", below.trim_end_matches('.').into()),
            ("target", text.into()),
            ("ttl", Json::number(300)),
        ]);
        let path = format!("/1/domain/{}/dns/record", escape(&id));
        let made = self.ask("POST", &path, Some(&record))?;
        let made = number(&made).or_else(|| number(at(&made, "id")?));
        self.records
            .extend(made.map(|made| ((name.into(), text.into()), made)));
        Ok(())
    }
    fn remove(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        let (_, id) = self.zone(name)?;
        let records = format!("/1/domain/{}/dns/record", escape(&id));
        let known = self.records.remove(&(name.into(), text.into()));
        let own = match known {
            Some(own) => Some(own),
            None => match self.ask("GET", &records, None)? {
                Json::Array(all) => all
                    .iter()
                    .find(|own| {
                        let target = field(own, "target").unwrap_or_default();
                        target.trim_matches('"') == text
                    })
                    .and_then(|own| number(at(own, "id")?)),
                _ => None,
            },
        };
        if let Some(own) = own {
            self.ask("DELETE", &format!("{records}/{}", escape(&own)), None)?;
        }
        Ok(())
    }
}
