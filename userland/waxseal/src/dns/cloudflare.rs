//! Records at Cloudflare, over version 4 of its interface.
use super::{above, clean, escape, listed, Api, Credentials, Plugin, Provider};
use crate::acme::{at, text as field};
use crate::{Failure, Run};
use bu_json::Json;
use std::collections::BTreeMap;

const BASE: &str = "https://api.cloudflare.com/client/v4";
const TOKENS: &str = "https://dash.cloudflare.com/?to=/:account/profile/api-tokens";

pub struct Cloudflare<'r> {
    api: Api<'r>,
    /// The number of the zone that a name is in.
    zones: BTreeMap<String, String>,
    /// The numbers of the records that we made, by name and text.
    records: BTreeMap<(String, String), String>,
}
/// An error of the interface, with its number.
struct Trouble(i64, String);

pub fn begin<'r>(run: &'r Run<'r>, plugin: &Plugin) -> Result<Box<dyn Provider + 'r>, Failure> {
    let own = Credentials::read(run, plugin)?;
    let mut api = Api::new(run.talk, "Cloudflare", BASE)?;
    let wrong = |why: &str| Err(own.wrong(why));
    api.fields =
        match (own.get("api_token"), own.get("email"), own.get("api_key")) {
            (Some(token), None, None) => vec![("Authorization", format!("Bearer {token}"))],
            (Some(_), ..) => return wrong(
                "dns_cloudflare_email and dns_cloudflare_api_key are not needed when using an API \
                 Token",
            ),
            (None, Some(email), Some(key)) => vec![("X-Auth-Email", email), ("X-Auth-Key", key)],
            (None, Some(_), None) => {
                return wrong(&format!(
                "dns_cloudflare_api_key is required when using a Global API Key. (see {TOKENS})"
            ))
            }
            (None, None, Some(_)) => return wrong(
                "dns_cloudflare_email is required when using a Global API Key. (should be email \
                 address associated with Cloudflare account)",
            ),
            (None, None, None) => {
                return wrong(&format!(
                    "Either dns_cloudflare_api_token (recommended), or dns_cloudflare_email and \
                 dns_cloudflare_api_key are required. (see {TOKENS})"
                ))
            }
        };
    Ok(Box::new(of(api)))
}
pub fn of(api: Api) -> Cloudflare {
    Cloudflare {
        api,
        zones: BTreeMap::new(),
        records: BTreeMap::new(),
    }
}

impl Cloudflare<'_> {
    /// Ask, and get the result, or what Cloudflare has against it.
    fn ask(
        &mut self,
        method: &str,
        path: &str,
        body: Option<&Json>,
    ) -> Result<Result<Json, Trouble>, Failure> {
        let answer = self.api.send(method, path, body)?;
        let json = self.api.json(&answer)?;
        if matches!(at(&json, "success"), Some(Json::Bool(true))) {
            let result = at(&json, "result").cloned();
            return Ok(Ok(result.unwrap_or(Json::Null)));
        }
        let first = match at(&json, "errors") {
            Some(Json::Array(all)) => all.first(),
            _ => None,
        };
        let code = first.and_then(|own| match at(own, "code") {
            Some(Json::Number(code)) => code.parse().ok(),
            _ => None,
        });
        let words = first.and_then(|own| field(own, "message"));
        let words = words.unwrap_or_else(|| format!("status {}", answer.status));
        Ok(Err(Trouble(code.unwrap_or(0), clean(&words))))
    }
    fn zone(&mut self, name: &str) -> Result<String, Failure> {
        // The record itself is in the zone of its domain.
        let domain = name.split_once('.').map_or(name, |(_, rest)| rest);
        if let Some(zone) = self.zones.get(domain) {
            return Ok(zone.clone());
        }
        for zone in above(domain) {
            let path = format!("/zones?name={}&per_page=1", escape(zone));
            let found = self.ask("GET", &path, None)?.map_err(|Trouble(code, why)| {
                let hint = match code {
                    6003 => " (Did you copy your entire API token/key?)",
                    9103 => " (Did you enter the correct email address and Global key?)",
                    9109 => " (Did you enter a valid Cloudflare Token?)",
                    _ => "",
                };
                Failure::Plain(format!(
                    "Error determining zone_id: {code} {why}. Please confirm that you have supplied \
                     valid Cloudflare API credentials.{hint}"
                ))
            })?;
            let id = match &found {
                Json::Array(all) => all.first().and_then(|own| field(own, "id")),
                _ => None,
            };
            if let Some(id) = id {
                self.zones.insert(domain.into(), id.clone());
                return Ok(id);
            }
        }
        Err(Failure::Plain(format!(
            "Unable to determine zone_id for {domain} using zone names: {}. Please confirm that the \
             domain name has been entered correctly and is already associated with the supplied \
             Cloudflare account.",
            listed(domain)
        )))
    }
}
impl Provider for Cloudflare<'_> {
    fn add(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        let zone = self.zone(name)?;
        let record = Json::object([
            ("type", "TXT".into()),
            ("name", name.into()),
            ("content", text.into()),
            ("ttl", Json::number(120)),
        ]);
        let path = format!("/zones/{}/dns_records", escape(&zone));
        let made = self.ask("POST", &path, Some(&record))?;
        let made = made.map_err(|Trouble(code, why)| {
            Failure::Plain(format!(
                "Error communicating with the Cloudflare API: {code} {why}"
            ))
        })?;
        if let Some(id) = field(&made, "id") {
            self.records.insert((name.into(), text.into()), id);
        }
        Ok(())
    }
    fn remove(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        let failed = |Trouble(code, why): Trouble| {
            Failure::Plain(format!("Cloudflare does not delete it: {code} {why}"))
        };
        let zone = self.zone(name)?;
        let records = format!("/zones/{}/dns_records", escape(&zone));
        let known = self.records.remove(&(name.into(), text.into()));
        let id = match known {
            Some(id) => Some(id),
            None => {
                let (name, text) = (escape(name), escape(text));
                let path = format!("{records}?type=TXT&name={name}&content={text}&per_page=1");
                match self.ask("GET", &path, None)?.map_err(failed)? {
                    Json::Array(all) => all.first().and_then(|own| field(own, "id")),
                    _ => None,
                }
            }
        };
        let Some(id) = id else {
            return Ok(());
        };
        let path = format!("{records}/{}", escape(&id));
        self.ask("DELETE", &path, None)?.map_err(failed)?;
        Ok(())
    }
}
