//! Records at NS1, over version 1 of its interface.
use super::{altered, change, escape, Api, Credentials, Plugin, Provider, Zones};
use crate::acme::{at, list};
use crate::{Failure, Run};
use bu_json::Json;

const BASE: &str = "https://api.nsone.net/v1";
const OWNER: &str = "NS1";

pub struct Nsone<'r> {
    api: Api<'r>,
    zones: Zones,
}
pub fn begin<'r>(run: &'r Run<'r>, plugin: &Plugin) -> Result<Box<dyn Provider + 'r>, Failure> {
    let own = Credentials::read(run, plugin)?;
    let [key] = own.all([("api_key", "an API key of your account at NS1")])?;
    let mut api = Api::new(run.talk, OWNER, BASE)?;
    api.fields = vec![("X-NSONE-Key", key)];
    Ok(Box::new(of(api)))
}
pub fn of(api: Api) -> Nsone {
    Nsone {
        api,
        zones: Zones::new(OWNER),
    }
}

impl Nsone<'_> {
    /// Give a name one text more or one less. True means that it was so already. The provider
    /// takes no condition along with a change, so a second look shows whether somebody else wrote
    /// the answers at the same time.
    fn change(&mut self, name: &str, text: &str, goes: bool) -> Result<bool, Failure> {
        let zone = self.zones.of(name, |zone| {
            // A zone goes by its name.
            let found = self
                .api
                .ask("GET", &format!("/zones/{}", escape(zone)), None)?;
            Ok(found.map(|_| zone.into()))
        })?;
        let path = format!("/zones/{}/{}/TXT", escape(&zone.id), escape(name));
        let old = self.api.ask("GET", &path, None)?;
        let answers = old.as_ref().map(|old| list(old, "answers").to_vec());
        let own = Json::object([("answer", Json::Array(vec![text.into()]))]);
        let is = |own: &Json| match list(own, "answer") {
            [Json::String(own)] => own.trim_matches('"') == text,
            _ => false,
        };
        let Some(answers) = altered(answers.unwrap_or_default(), goes, own, is) else {
            return Ok(true);
        };
        if answers.is_empty() {
            self.api.ask("DELETE", &path, None)?;
            return Ok(false);
        }
        let answers = Json::Array(answers);
        if old.is_some() {
            let new = Json::object([("answers", answers)]);
            self.api.write("POST", &path, &new)?;
            return Ok(false);
        }
        let new = Json::object([
            ("zone", zone.id.as_str().into()),
            ("domain", name.into()),
            ("type", "TXT".into()),
            ("ttl", Json::number(60)),
            ("answers", answers),
        ]);
        let Err(failure) = self.api.write("PUT", &path, &new) else {
            return Ok(false);
        };
        // Somebody else may have made it in between.
        let there = self.api.ask("GET", &path, None)?;
        match there.filter(|own| at(own, "answers").is_some()) {
            Some(_) => Ok(false),
            None => Err(failure),
        }
    }
}
impl Provider for Nsone<'_> {
    fn add(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        change(name, || self.change(name, text, false))
    }
    fn remove(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        change(name, || self.change(name, text, true))
    }
}
