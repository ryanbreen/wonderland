//! Records at NS1, over version 1 of its interface.
use super::{altered, change, escape, Api, Credentials, Others, Plugin, Provider, Zones};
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
    /// takes all answers of a name together, and no condition along with them, so a second look
    /// shows whether somebody else wrote them at the same time.
    fn change(
        &mut self,
        name: &str,
        text: &str,
        goes: bool,
        others: &mut Others,
    ) -> Result<bool, Failure> {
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
        let mut answers = answers.unwrap_or_default();
        let own = Json::object([("answer", Json::Array(vec![text.into()]))]);
        let is = |own: &Json| match list(own, "answer") {
            [Json::String(own)] => own.trim_matches('"') == text,
            _ => false,
        };
        let words = |own: &Json| at(own, "answer").map(Json::to_string);
        let same = |one: &Json, other: &Json| words(one) == words(other);
        let is_less = others.put_back(&mut answers, same);
        let theirs = answers.iter().filter(|own| !is(own)).cloned().collect();
        let answers = match altered(answers.clone(), goes, own, is) {
            Some(answers) => answers,
            None if is_less => answers,
            None => return Ok(true),
        };
        if !is_less {
            others.0 = theirs;
        }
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
        let mut others = Others::default();
        change(name, || self.change(name, text, false, &mut others))
    }
    fn remove(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        let mut others = Others::default();
        change(name, || self.change(name, text, true, &mut others))
    }
}
