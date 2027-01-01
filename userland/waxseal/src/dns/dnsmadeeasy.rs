//! Records at DNS Made Easy, over version 2.0 of its interface.
use super::numbered::{Numbered, Service};
use super::{escape, hex, number, pages, Api, Credentials, Plugin, Provider, Zone};
use crate::acme::{at, list, text as field};
use crate::{clock, Failure, Run};
use bu_cipher::hmac;
use bu_json::Json;

const BASE: &str = "https://api.dnsmadeeasy.com/V2.0";

pub struct DnsMadeEasy<'r> {
    api: Api<'r>,
    /// The names and numbers of all domains of the account, once they are known.
    domains: Option<Vec<(String, String)>>,
}
pub fn begin<'r>(run: &'r Run<'r>, plugin: &Plugin) -> Result<Box<dyn Provider + 'r>, Failure> {
    let own = Credentials::read(run, plugin)?;
    let [key, secret] = own.all([
        ("api_key", "the API key of your account at DNS Made Easy"),
        ("secret_key", "the secret key that goes with it"),
    ])?;
    let mut api = Api::new(run.talk, "DNS Made Easy", BASE)?;
    api.fields = vec![("x-dnsme-apiKey", key)];
    api.sign = Some(Box::new(move |_, _, _| signed(&secret, clock::now())));
    Ok(Box::new(of(api)))
}
pub fn of(api: Api) -> Numbered<DnsMadeEasy> {
    Numbered::new(DnsMadeEasy { api, domains: None })
}
/// The date of a request, and its HMAC with the secret key. The server takes it for 30 seconds.
pub fn signed(secret: &str, now: i64) -> Vec<(&'static str, String)> {
    let date = bu_http::date::format(now);
    let mac = hex(&hmac(160, secret.as_bytes(), date.as_bytes()));
    vec![("x-dnsme-requestDate", date), ("x-dnsme-hmac", mac)]
}

impl Service for DnsMadeEasy<'_> {
    const OWNER: &'static str = "DNS Made Easy";
    fn zone(&mut self, name: &str) -> Result<Option<String>, Failure> {
        if self.domains.is_none() {
            let all = pages(|page| {
                let more = if page > 1 {
                    // It counts them from 0.
                    format!("?page={}", page - 1)
                } else {
                    String::new()
                };
                let path = format!("/dns/managed/{more}");
                let found = self.api.ask("GET", &path, None)?.unwrap_or(Json::Null);
                let last = at(&found, "totalPages").and_then(number);
                Ok((list(&found, "data").to_vec(), last))
            })?;
            let read = |own: &Json| Some((field(own, "name")?, number(at(own, "id")?)?));
            self.domains = Some(all.iter().filter_map(read).collect());
        }
        let mut all = self.domains.iter().flatten();
        let own = all.find(|(own, _)| own.eq_ignore_ascii_case(name));
        Ok(own.map(|(_, id)| id.clone()))
    }
    fn make(&mut self, zone: &Zone, name: &str, text: &str) -> Result<Option<String>, Failure> {
        let record = Json::object([
            ("name", zone.below(name).into()),
            ("type", "TXT".into()),
            ("value", text.into()),
            ("gtdLocation", "DEFAULT".into()),
            ("ttl", Json::number(60)),
        ]);
        let path = format!("/dns/managed/{}/records/", escape(&zone.id));
        let made = self.api.write("POST", &path, &record)?;
        Ok(at(&made, "id").and_then(number))
    }
    fn find(&mut self, zone: &Zone, name: &str) -> Result<Vec<(String, String)>, Failure> {
        let path = format!(
            "/dns/managed/{}/records?recordName={}&type=TXT",
            escape(&zone.id),
            escape(zone.below(name))
        );
        let found = self.api.ask("GET", &path, None)?.unwrap_or(Json::Null);
        Ok(super::records(list(&found, "data"), "value"))
    }
    fn delete(&mut self, zone: &Zone, id: &str) -> Result<(), Failure> {
        let path = format!("/dns/managed/{}/records/{}", escape(&zone.id), escape(id));
        self.api.ask("DELETE", &path, None).map(|_| ())
    }
}
