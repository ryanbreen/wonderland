//! Records in the DNS of Sakura Cloud, over version 1.1 of its interface.
use super::{
    altered, basic, change, escape, number, pages, Api, Credentials, Plugin, Provider, Zones,
};
use crate::acme::{at, list, text as field};
use crate::{Failure, Run};
use bu_json::Json;

/// The DNS is the same in every zone of the cloud, so any of them does.
const BASE: &str = "https://secure.sakura.ad.jp/cloud/zone/is1a/api/cloud/1.1";
const OWNER: &str = "Sakura Cloud";
/// How many things one answer has at most.
const COUNT: u32 = 100;

pub struct Sakura<'r> {
    api: Api<'r>,
    zones: Zones,
    /// The names and numbers of all zones of the account, once they are known.
    all: Option<Vec<(String, String)>>,
}
pub fn begin<'r>(run: &'r Run<'r>, plugin: &Plugin) -> Result<Box<dyn Provider + 'r>, Failure> {
    let own = Credentials::read(run, plugin)?;
    let [token, secret] = own.all([
        ("api_token", "the API token of your account at Sakura Cloud"),
        ("api_secret", "the secret that goes with it"),
    ])?;
    let mut api = Api::new(run.talk, OWNER, BASE)?;
    api.fields = vec![basic(&token, &secret)];
    Ok(Box::new(of(api)))
}
pub fn of(api: Api) -> Sakura {
    Sakura {
        api,
        zones: Zones::new(OWNER),
        all: None,
    }
}

impl Sakura<'_> {
    fn known(&mut self) -> Result<&[(String, String)], Failure> {
        if self.all.is_none() {
            let all = pages(|page| {
                let filter = Json::object([("Provider.Class", "dns".into())]);
                let asked = Json::object([
                    ("From", Json::number((page - 1) * COUNT)),
                    ("Count", Json::number(COUNT)),
                    ("Filter", filter),
                ]);
                let path = format!("/commonserviceitem?{}", escape(&asked.to_string()));
                let found = self.api.ask("GET", &path, None)?.unwrap_or(Json::Null);
                let total = at(&found, "Total").and_then(number);
                let last = total.and_then(|own| Some(own.parse::<u32>().ok()?.div_ceil(COUNT)));
                let last = last.map(|last| last.to_string());
                Ok((list(&found, "CommonServiceItems").to_vec(), last))
            })?;
            let read = |own: &Json| {
                let zone = field(at(own, "Status")?, "Zone")?;
                Some((zone, number(at(own, "ID")?)?))
            };
            self.all = Some(all.iter().filter_map(read).collect());
        }
        Ok(self.all.as_deref().unwrap_or_default())
    }
    /// Give a name one text more or one less. True means that it is so. A zone changes as a
    /// whole, and only if it is still the one that we read.
    fn change(&mut self, name: &str, text: &str, goes: bool) -> Result<bool, Failure> {
        let all = self.known()?.to_vec();
        let zone = self.zones.of(name, |zone| {
            let own = all.iter().find(|(own, _)| own == zone);
            Ok(own.map(|(_, id)| id.clone()))
        })?;
        let path = format!("/commonserviceitem/{}", escape(&zone.id));
        let old = self.api.ask("GET", &path, None)?;
        let item = old.as_ref().and_then(|own| at(own, "CommonServiceItem"));
        let settings = item.and_then(|own| at(own, "Settings")?.clone().into());
        let hash = item.and_then(|own| field(own, "SettingsHash"));
        let (Some(Json::Object(mut settings)), Some(hash)) = (settings, hash) else {
            return Err(Failure::Plain(format!(
                "Sakura Cloud does not say what the zone {} has",
                zone.name
            )));
        };
        let mut dns = match settings.remove("DNS") {
            Some(Json::Object(dns)) => dns,
            _ => Default::default(),
        };
        let records = match dns.remove("ResourceRecordSets") {
            Some(Json::Array(all)) => all,
            _ => Vec::new(),
        };
        let below = Some(zone.below(name)).filter(|below| !below.is_empty());
        let below = below.unwrap_or("@");
        let own = Json::object([
            ("Name", below.into()),
            ("Type", "TXT".into()),
            ("RData", text.into()),
            ("TTL", Json::number(60)),
        ]);
        let is = |own: &Json| {
            field(own, "Type").as_deref() == Some("TXT")
                && field(own, "Name").as_deref() == Some(below)
                && field(own, "RData").is_some_and(|own| own.trim_matches('"') == text)
        };
        let Some(records) = altered(records, goes, own, is) else {
            return Ok(true);
        };
        dns.insert("ResourceRecordSets".into(), Json::Array(records));
        settings.insert("DNS".into(), Json::Object(dns));
        let new = Json::object([
            (
                "CommonServiceItem",
                Json::object([("Settings", Json::Object(settings))]),
            ),
            ("OriginalSettingsHash", hash.into()),
        ]);
        let answer = self.api.patiently("PUT", &path, Some(&new))?;
        if answer.status == 409 {
            return Ok(false);
        }
        match self.api.good(&answer)? {
            Some(_) => Ok(true),
            None => Err(self.api.gone()),
        }
    }
}
impl Provider for Sakura<'_> {
    fn add(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        change(name, || self.change(name, text, false))
    }
    fn remove(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        change(name, || self.change(name, text, true))
    }
}
