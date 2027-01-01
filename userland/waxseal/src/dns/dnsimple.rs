//! Records at DNSimple, over version 2 of its interface.
use super::numbered::{Numbered, Service};
use super::{escape, number, Api, Credentials, Plugin, Provider, Zone};
use crate::acme::{at, list};
use crate::{Failure, Run};
use bu_json::Json;

const BASE: &str = "https://api.dnsimple.com/v2";

pub struct Dnsimple<'r> {
    api: Api<'r>,
    /// The accounts that the token is good for, once they are known.
    accounts: Option<Vec<String>>,
}
pub fn begin<'r>(run: &'r Run<'r>, plugin: &Plugin) -> Result<Box<dyn Provider + 'r>, Failure> {
    let own = Credentials::read(run, plugin)?;
    let [token] = own.all([("token", "a token of your account at DNSimple")])?;
    let mut api = Api::new(run.talk, "DNSimple", BASE)?;
    api.fields = vec![("Authorization", format!("Bearer {token}"))];
    Ok(Box::new(of(api)))
}
pub fn of(api: Api) -> Numbered<Dnsimple> {
    Numbered::new(Dnsimple {
        api,
        accounts: None,
    })
}

/// The number of something in an answer.
fn id(own: &Json) -> Option<String> {
    number(at(own, "id")?)
}
impl Dnsimple<'_> {
    fn accounts(&mut self) -> Result<Vec<String>, Failure> {
        if let Some(own) = &self.accounts {
            return Ok(own.clone());
        }
        let who = self.api.ask("GET", "/whoami", None)?;
        let own = who.and_then(|who| id(at(at(&who, "data")?, "account")?));
        let all = match own {
            Some(own) => vec![own],
            // The token of a user, who can be in many of them.
            None => {
                let all = self.api.ask("GET", "/accounts", None)?;
                let all = all.unwrap_or(Json::Null);
                list(&all, "data").iter().filter_map(id).collect()
            }
        };
        self.accounts = Some(all.clone());
        Ok(all)
    }
}
impl Service for Dnsimple<'_> {
    const OWNER: &'static str = "DNSimple";
    /// The number is what addresses begin with: the account and the zone.
    fn zone(&mut self, name: &str) -> Result<Option<String>, Failure> {
        for account in self.accounts()? {
            let place = format!("/{}/zones/{}", escape(&account), escape(name));
            if self.api.ask("GET", &place, None)?.is_some() {
                return Ok(Some(place));
            }
        }
        Ok(None)
    }
    fn make(&mut self, zone: &Zone, name: &str, text: &str) -> Result<Option<String>, Failure> {
        let record = Json::object([
            ("name", zone.below(name).into()),
            ("type", "TXT".into()),
            ("content", text.into()),
            ("ttl", Json::number(60)),
        ]);
        let path = format!("{}/records", zone.id);
        let made = self.api.write("POST", &path, &record)?;
        Ok(at(&made, "data").and_then(id))
    }
    fn find(&mut self, zone: &Zone, name: &str) -> Result<Vec<(String, String)>, Failure> {
        let below = escape(zone.below(name));
        let path = format!("{}/records?name={below}&type=TXT&per_page=100", zone.id);
        let found = self.api.ask("GET", &path, None)?.unwrap_or(Json::Null);
        Ok(super::records(list(&found, "data"), "content"))
    }
    fn delete(&mut self, zone: &Zone, id: &str) -> Result<(), Failure> {
        let path = format!("{}/records/{}", zone.id, escape(id));
        self.api.ask("DELETE", &path, None).map(|_| ())
    }
}
