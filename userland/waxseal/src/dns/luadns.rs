//! Records at LuaDNS, over version 1 of its interface.
use super::numbered::{Numbered, Service};
use super::{basic, escape, number, Api, Credentials, Plugin, Provider, Zone};
use crate::acme::{at, text as field};
use crate::{Failure, Run};
use bu_json::Json;

const BASE: &str = "https://api.luadns.com/v1";

pub struct LuaDns<'r>(Api<'r>);
pub fn begin<'r>(run: &'r Run<'r>, plugin: &Plugin) -> Result<Box<dyn Provider + 'r>, Failure> {
    let own = Credentials::read(run, plugin)?;
    let [email, token] = own.all([
        ("email", "the address of your account at LuaDNS"),
        ("token", "the token that goes with it"),
    ])?;
    let mut api = Api::new(run.talk, "LuaDNS", BASE)?;
    api.fields = vec![basic(&email, &token), ("Accept", "application/json".into())];
    Ok(Box::new(of(api)))
}
pub fn of(api: Api) -> Numbered<LuaDns> {
    Numbered::new(LuaDns(api))
}

impl LuaDns<'_> {
    /// All of a list.
    fn all(&mut self, path: &str) -> Result<Vec<Json>, Failure> {
        super::pages(|page| {
            let path = format!("{path}limit=500&page={page}");
            let answer = self.0.patiently("GET", &path, None)?;
            let last = answer.header("X-Total-Pages");
            Ok(match self.0.good(&answer)? {
                Some(Json::Array(all)) => (all, last),
                _ => (Vec::new(), None),
            })
        })
    }
}
impl Service for LuaDns<'_> {
    const OWNER: &'static str = "LuaDNS";
    fn zone(&mut self, name: &str) -> Result<Option<String>, Failure> {
        // This finds also those that have it as a part.
        let all = self.all(&format!("/zones?query={}&", escape(name)))?;
        let mut all = all.iter();
        let own = all.find(|own| field(own, "name").as_deref() == Some(name));
        Ok(own.and_then(|own| number(at(own, "id")?)))
    }
    fn make(&mut self, zone: &Zone, name: &str, text: &str) -> Result<Option<String>, Failure> {
        let record = Json::object([
            ("name", format!("{name}.").into()),
            ("type", "TXT".into()),
            ("content", text.into()),
            ("ttl", Json::number(300)),
        ]);
        let path = format!("/zones/{}/records", escape(&zone.id));
        let made = self.0.write("POST", &path, &record)?;
        Ok(at(&made, "id").and_then(number))
    }
    fn find(&mut self, zone: &Zone, name: &str) -> Result<Vec<(String, String)>, Failure> {
        let mut all = self.all(&format!("/zones/{}/records?", escape(&zone.id)))?;
        all.retain(|own| {
            field(own, "type").as_deref() == Some("TXT")
                && field(own, "name").is_some_and(|own| own.trim_end_matches('.') == name)
        });
        Ok(super::records(&all, "content"))
    }
    fn delete(&mut self, zone: &Zone, id: &str) -> Result<(), Failure> {
        let path = format!("/zones/{}/records/{}", escape(&zone.id), escape(id));
        self.0.ask("DELETE", &path, None).map(|_| ())
    }
}
