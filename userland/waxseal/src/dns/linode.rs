//! Records at Linode, over version 4 of its interface.
use super::numbered::{Numbered, Service};
use super::{escape, number, pages, Api, Credentials, Plugin, Provider, Zone};
use crate::acme::{at, list, text as field};
use crate::{Failure, Run};
use bu_json::Json;

const BASE: &str = "https://api.linode.com/v4";

pub struct Linode<'r>(Api<'r>);
pub fn begin<'r>(run: &'r Run<'r>, plugin: &Plugin) -> Result<Box<dyn Provider + 'r>, Failure> {
    let own = Credentials::read(run, plugin)?;
    let [key] = own.all([("key", "a token of your account at Linode")])?;
    let mut api = Api::new(run.talk, "Linode", BASE)?;
    api.fields = vec![("Authorization", format!("Bearer {key}"))];
    Ok(Box::new(of(api)))
}
pub fn of(api: Api) -> Numbered<Linode> {
    Numbered::new(Linode(api))
}

impl Service for Linode<'_> {
    const OWNER: &'static str = "Linode";
    fn zone(&mut self, name: &str) -> Result<Option<String>, Failure> {
        let filter = Json::object([("domain", name.into())]);
        self.0.fields.push(("X-Filter", filter.to_string()));
        let found = self.0.ask("GET", "/domains", None);
        self.0.fields.pop();
        let found = found?.unwrap_or(Json::Null);
        let mut all = list(&found, "data").iter();
        let own = all.find(|own| field(own, "domain").as_deref() == Some(name));
        Ok(own.and_then(|own| number(at(own, "id")?)))
    }
    fn make(&mut self, zone: &Zone, name: &str, text: &str) -> Result<Option<String>, Failure> {
        let record = Json::object([
            ("type", "TXT".into()),
            ("name", zone.below(name).into()),
            ("target", text.into()),
            ("ttl_sec", Json::number(300)),
        ]);
        let path = format!("/domains/{}/records", escape(&zone.id));
        let made = self.0.write("POST", &path, &record)?;
        Ok(at(&made, "id").and_then(number))
    }
    fn find(&mut self, zone: &Zone, name: &str) -> Result<Vec<(String, String)>, Failure> {
        let place = format!("/domains/{}/records?page_size=500", escape(&zone.id));
        let mut all = pages(|page| {
            let path = format!("{place}&page={page}");
            let found = self.0.ask("GET", &path, None)?.unwrap_or(Json::Null);
            let last = at(&found, "pages").and_then(number);
            Ok((list(&found, "data").to_vec(), last))
        })?;
        let below = zone.below(name);
        all.retain(|own| {
            field(own, "type").as_deref() == Some("TXT")
                && field(own, "name").as_deref() == Some(below)
        });
        Ok(super::records(&all, "target"))
    }
    fn delete(&mut self, zone: &Zone, id: &str) -> Result<(), Failure> {
        let path = format!("/domains/{}/records/{}", escape(&zone.id), escape(id));
        self.0.ask("DELETE", &path, None).map(|_| ())
    }
}
