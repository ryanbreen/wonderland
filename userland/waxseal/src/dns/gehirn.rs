//! Records in the DNS of Gehirn Infrastructure Services, over version 1 of its interface.
use super::{
    altered, basic, change, escape, Api, Credentials, Others, Plugin, Provider, Zone, Zones,
};
use crate::acme::{at, list, text as field};
use crate::{Failure, Run};
use bu_json::Json;

const BASE: &str = "https://api.gis.gehirn.jp/dns/v1";
const OWNER: &str = "Gehirn";

pub struct Gehirn<'r> {
    api: Api<'r>,
    zones: Zones,
    /// The name of each zone of the account, with the address of the version that is in use.
    all: Option<Vec<(String, String)>>,
}
pub fn begin<'r>(run: &'r Run<'r>, plugin: &Plugin) -> Result<Box<dyn Provider + 'r>, Failure> {
    let own = Credentials::read(run, plugin)?;
    let [token, secret] = own.all([
        ("api_token", "the API token of your account at Gehirn"),
        ("api_secret", "the secret that goes with it"),
    ])?;
    let mut api = Api::new(run.talk, OWNER, BASE)?;
    api.fields = vec![basic(&token, &secret)];
    Ok(Box::new(of(api)))
}
pub fn of(api: Api) -> Gehirn {
    Gehirn {
        api,
        zones: Zones::new(OWNER),
        all: None,
    }
}

impl Gehirn<'_> {
    fn zone(&mut self, name: &str) -> Result<Zone, Failure> {
        if self.all.is_none() {
            let all = self.api.ask("GET", "/zones", None)?;
            let read = |own: &Json| {
                let (id, version) = (field(own, "id")?, field(own, "current_version_id")?);
                let place = format!("/zones/{}/versions/{}", escape(&id), escape(&version));
                Some((field(own, "name")?, place))
            };
            let all = match &all {
                Some(Json::Array(all)) => all.iter().filter_map(read).collect(),
                _ => Vec::new(),
            };
            self.all = Some(all);
        }
        let all = self.all.iter().flatten();
        self.zones.of(name, |zone| {
            let own = all
                .clone()
                .find(|(own, _)| own.trim_end_matches('.') == zone);
            Ok(own.map(|(_, place)| place.clone()))
        })
    }
    /// Give a name one text more or one less. True means that it was so already. The provider
    /// takes all records of a name together, and no condition along with them, so a second look
    /// shows whether somebody else wrote them at the same time.
    fn change(
        &mut self,
        name: &str,
        text: &str,
        goes: bool,
        others: &mut Others,
    ) -> Result<bool, Failure> {
        let zone = self.zone(name)?;
        let path = format!("{}/records/{}./IN/TXT", zone.id, escape(name));
        let old = self.api.ask("GET", &path, None)?;
        let (alias, mut texts) = match &old {
            Some(old) => (
                matches!(at(old, "enable_alias"), Some(Json::Bool(true))),
                list(old, "records").to_vec(),
            ),
            None => (false, Vec::new()),
        };
        let own = Json::object([("data", text.into())]);
        let is = |own: &Json| field(own, "data").is_some_and(|own| own.trim_matches('"') == text);
        let same = |one: &Json, other: &Json| field(one, "data") == field(other, "data");
        let is_less = others.put_back(&mut texts, same);
        let theirs = texts.iter().filter(|own| !is(own)).cloned().collect();
        let texts = match altered(texts.clone(), goes, own, is) {
            Some(texts) => texts,
            None if is_less => texts,
            None => return Ok(true),
        };
        if !is_less {
            others.0 = theirs;
        }
        if alias {
            return Err(Failure::Plain(format!(
                "{name} is an alias of another name at Gehirn, so it takes no text of its own"
            )));
        }
        if texts.is_empty() {
            self.api.ask("DELETE", &path, None)?;
            return Ok(false);
        }
        let mut new = match old {
            Some(Json::Object(old)) => old,
            _ => [
                ("name".into(), format!("{name}.").into()),
                ("type".into(), "TXT".into()),
                ("enable_alias".into(), Json::Bool(false)),
                ("ttl".into(), Json::number(60)),
            ]
            .into(),
        };
        new.insert("records".into(), Json::Array(texts));
        self.api.write("PUT", &path, &Json::Object(new))?;
        Ok(false)
    }
}
impl Provider for Gehirn<'_> {
    fn add(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        let mut others = Others::default();
        change(name, || self.change(name, text, false, &mut others))
    }
    fn remove(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        let mut others = Others::default();
        change(name, || self.change(name, text, true, &mut others))
    }
}
