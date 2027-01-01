//! Records at DigitalOcean, over version 2 of its interface.
use super::numbered::{Numbered, Service};
use super::{escape, number, Api, Credentials, Plugin, Provider, Zone};
use crate::acme::{at, list, text as field};
use crate::{Failure, Run};
use bu_json::Json;

const BASE: &str = "https://api.digitalocean.com/v2";

pub struct DigitalOcean<'r>(Api<'r>);
pub fn begin<'r>(run: &'r Run<'r>, plugin: &Plugin) -> Result<Box<dyn Provider + 'r>, Failure> {
    let own = Credentials::read(run, plugin)?;
    let [token] = own.all([("token", "a token of your account at DigitalOcean")])?;
    let mut api = Api::new(run.talk, "DigitalOcean", BASE)?;
    api.fields = vec![("Authorization", format!("Bearer {token}"))];
    Ok(Box::new(of(api)))
}
pub fn of(api: Api) -> Numbered<DigitalOcean> {
    Numbered::new(DigitalOcean(api))
}

impl Service for DigitalOcean<'_> {
    const OWNER: &'static str = "DigitalOcean";
    fn zone(&mut self, name: &str) -> Result<Option<String>, Failure> {
        // A domain has no number, only its name.
        let path = format!("/domains/{}", escape(name));
        let found = self.0.ask("GET", &path, None)?;
        Ok(found.and_then(|own| field(at(&own, "domain")?, "name")))
    }
    fn make(&mut self, zone: &Zone, name: &str, text: &str) -> Result<Option<String>, Failure> {
        let below = zone.below(name);
        let record = Json::object([
            ("type", "TXT".into()),
            ("name", if below.is_empty() { "@" } else { below }.into()),
            ("data", text.into()),
            ("ttl", Json::number(60)),
        ]);
        let path = format!("/domains/{}/records", escape(&zone.id));
        let made = self.0.write("POST", &path, &record)?;
        Ok(at(&made, "domain_record").and_then(|own| number(at(own, "id")?)))
    }
    fn find(&mut self, zone: &Zone, name: &str) -> Result<Vec<(String, String)>, Failure> {
        let path = format!(
            "/domains/{}/records?type=TXT&name={}&per_page=200",
            escape(&zone.id),
            escape(name)
        );
        let found = self.0.ask("GET", &path, None)?.unwrap_or(Json::Null);
        Ok(super::records(list(&found, "domain_records"), "data"))
    }
    fn delete(&mut self, zone: &Zone, id: &str) -> Result<(), Failure> {
        let path = format!("/domains/{}/records/{}", escape(&zone.id), escape(id));
        self.0.ask("DELETE", &path, None).map(|_| ())
    }
}
