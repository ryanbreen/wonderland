//! Records at OVH, over version 1.0 of its interface.
use super::numbered::{Numbered, Service};
use super::{escape, hex, number, Api, Credentials, Plugin, Provider, Zone};
use crate::acme::{at, text as field};
use crate::{clock, Failure, Run};
use bu_cipher::hash;
use bu_json::Json;

/// The places of the interface, by the names that OVH gives them.
const PLACES: [(&str, &str); 7] = [
    ("ovh-eu", "https://eu.api.ovh.com/1.0"),
    ("ovh-ca", "https://ca.api.ovh.com/1.0"),
    ("ovh-us", "https://api.us.ovhcloud.com/1.0"),
    ("soyoustart-eu", "https://eu.api.soyoustart.com/1.0"),
    ("soyoustart-ca", "https://ca.api.soyoustart.com/1.0"),
    ("kimsufi-eu", "https://eu.api.kimsufi.com/1.0"),
    ("kimsufi-ca", "https://ca.api.kimsufi.com/1.0"),
];

pub struct Ovh<'r> {
    api: Api<'r>,
    /// What signs the requests, until the time of the server is known.
    keys: Option<(String, String)>,
}
pub fn begin<'r>(run: &'r Run<'r>, plugin: &Plugin) -> Result<Box<dyn Provider + 'r>, Failure> {
    let own = Credentials::read(run, plugin)?;
    let [place, key, secret, consumer] = own.all([
        ("endpoint", "the part of OVH, such as ovh-eu"),
        ("application_key", "the key of your application at OVH"),
        ("application_secret", "the secret of your application"),
        (
            "consumer_key",
            "the key that lets it change your name servers",
        ),
    ])?;
    let base = PLACES.iter().find(|(name, _)| *name == place);
    let (_, base) = base.ok_or_else(|| {
        let names = PLACES.map(|(name, _)| name);
        let (last, names) = names.split_last().expect("there are some");
        own.wrong(&format!(
            "dns_ovh_endpoint has to be {}, or {last}",
            names.join(", ")
        ))
    })?;
    let mut api = Api::new(run.talk, "OVH", base)?;
    api.fields = vec![
        ("X-Ovh-Application", key),
        ("X-Ovh-Consumer", consumer.clone()),
    ];
    Ok(Box::new(of(api, &secret, &consumer)))
}
pub fn of<'r>(api: Api<'r>, secret: &str, consumer: &str) -> Numbered<Ovh<'r>> {
    let keys = Some((secret.into(), consumer.into()));
    Numbered::new(Ovh { api, keys })
}
/// The signature of a request: a hash of both secrets with all that it asks for.
pub fn signature(
    (secret, consumer): &(String, String),
    method: &str,
    address: &str,
    body: &str,
    now: i64,
) -> String {
    let text = format!("{secret}+{consumer}+{method}+{address}+{body}+{now}");
    format!("$1${}", hex(&hash(160, text.as_bytes())))
}

impl Ovh<'_> {
    /// Sign the requests from now on, by the clock of the server.
    fn ready(&mut self) -> Result<(), Failure> {
        let Some(keys) = &self.keys else {
            return Ok(());
        };
        let time = self.api.ask("GET", "/auth/time", None)?;
        let time: Option<i64> = time.and_then(|own| number(&own)?.parse().ok());
        let time = time.ok_or_else(|| Failure::Plain("OVH does not say its time".into()))?;
        let (keys, ahead) = (keys.clone(), time.saturating_sub(clock::now()));
        self.keys = None;
        self.api.sign = Some(Box::new(move |method, address, body| {
            let now = clock::now().saturating_add(ahead);
            vec![
                ("X-Ovh-Timestamp", now.to_string()),
                (
                    "X-Ovh-Signature",
                    signature(&keys, method, address, body, now),
                ),
            ]
        }));
        Ok(())
    }
    /// The name servers get what changed only when they are told to.
    fn refresh(&mut self, zone: &Zone) -> Result<(), Failure> {
        let path = format!("/domain/zone/{}/refresh", escape(&zone.id));
        self.api.ask("POST", &path, None).map(|_| ())
    }
}
impl Service for Ovh<'_> {
    const OWNER: &'static str = "OVH";
    fn zone(&mut self, name: &str) -> Result<Option<String>, Failure> {
        self.ready()?;
        // A zone goes by its name.
        let path = format!("/domain/zone/{}", escape(name));
        let answer = self.api.patiently("GET", &path, None)?;
        // A key can be good for one zone alone, and says no to all others.
        if answer.status == 403 && name.starts_with("_acme-challenge.") {
            return Ok(None);
        }
        let found = self.api.good(&answer)?;
        Ok(found.map(|_| name.into()))
    }
    fn make(&mut self, zone: &Zone, name: &str, text: &str) -> Result<Option<String>, Failure> {
        let record = Json::object([
            ("fieldType", "TXT".into()),
            ("subDomain", zone.below(name).into()),
            ("target", text.into()),
            ("ttl", Json::number(60)),
        ]);
        let path = format!("/domain/zone/{}/record", escape(&zone.id));
        let made = self.api.write("POST", &path, &record)?;
        self.refresh(zone)?;
        Ok(at(&made, "id").and_then(number))
    }
    fn find(&mut self, zone: &Zone, name: &str) -> Result<Vec<(String, String)>, Failure> {
        let place = format!("/domain/zone/{}/record", escape(&zone.id));
        let below = escape(zone.below(name));
        let path = format!("{place}?fieldType=TXT&subDomain={below}");
        let Some(Json::Array(all)) = self.api.ask("GET", &path, None)? else {
            return Ok(Vec::new());
        };
        let mut records = Vec::new();
        for id in all.iter().filter_map(number) {
            let own = self
                .api
                .ask("GET", &format!("{place}/{}", escape(&id)), None)?;
            let text = own.and_then(|own| field(&own, "target"));
            records.extend(text.map(|text| (id, text)));
        }
        Ok(records)
    }
    fn delete(&mut self, zone: &Zone, id: &str) -> Result<(), Failure> {
        let path = format!("/domain/zone/{}/record/{}", escape(&zone.id), escape(id));
        self.api.ask("DELETE", &path, None)?;
        self.refresh(zone)
    }
}
