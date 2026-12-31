//! Records in Google Cloud DNS, with the credentials of a service account, of the user, or
//! of the machine.
use super::{above, change, clean, escape, listed, Api, Plugin, Provider};
use crate::acme::{at, text as field};
use crate::web::Call;
use crate::{clock, files, stop, talk::shown, Failure, Run};
use bu_cipher::{pem, private::Private, signature::Algorithm};
use bu_json::Json;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const BASE: &str = "https://dns.googleapis.com/dns/v1";
const SCOPE: &str = "https://www.googleapis.com/auth/ndev.clouddns.readwrite";
const TOKENS: &str = "https://oauth2.googleapis.com/token";
/// What a machine of Google's asks for its own credentials.
const MACHINE: &str = "http://metadata.google.internal/computeMetadata/v1";
/// Others can keep the record this long, in seconds.
const LIFE: u32 = 60;
/// How long a change can take.
const PATIENCE: Duration = Duration::from_secs(120);

pub struct Google<'r> {
    api: Api<'r>,
    /// What each address of the project begins with.
    project: String,
    zones: BTreeMap<String, String>,
    /// The changes that Google has not made yet: their zones and numbers.
    changes: Vec<(String, String)>,
}
pub fn begin<'r>(run: &'r Run<'r>, plugin: &Plugin) -> Result<Box<dyn Provider + 'r>, Failure> {
    let mut api = Api::new(run.talk, "Google", BASE)?;
    let named = run.options.path(&plugin.key("credentials"));
    let (token, own) = match named.map_or_else(usual, |path| Ok(Some(path)))? {
        Some(path) => of_file(&mut api, &path)?,
        None => of_machine(run)?,
    };
    api.fields = vec![("Authorization", format!("Bearer {token}"))];
    let wish = run.options.text(&plugin.key("project")).map(String::from);
    let wish = wish.or(own);
    let project = wish.or_else(|| std::env::var("GOOGLE_CLOUD_PROJECT").ok());
    let project = project.filter(|own| !own.is_empty()).ok_or_else(|| {
        Failure::Plain(
            "The credentials name no project of Google Cloud. Give it with --dns-google-project"
                .into(),
        )
    })?;
    Ok(Box::new(of(api, &project)))
}
pub fn of<'r>(api: Api<'r>, project: &str) -> Google<'r> {
    Google {
        api,
        project: format!("/projects/{}/managedZones", escape(project)),
        zones: BTreeMap::new(),
        changes: Vec::new(),
    }
}

/// Where the credentials of the user are, if there are any.
fn usual() -> Result<Option<PathBuf>, Failure> {
    let named = std::env::var_os("GOOGLE_APPLICATION_CREDENTIALS").filter(|own| !own.is_empty());
    if let Some(path) = named {
        return Ok(Some(path.into()));
    }
    let own = std::env::var_os("CLOUDSDK_CONFIG").map(PathBuf::from);
    let own = own.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config/gcloud")));
    let own = own.map(|folder| folder.join("application_default_credentials.json"));
    Ok(own.filter(|path| path.is_file()))
}
/// An access token for the credentials of a file, and the project that it names.
fn of_file(api: &mut Api, path: &std::path::Path) -> Result<(String, Option<String>), Failure> {
    let place = shown(path);
    let wrong = |why: &str| Failure::Plain(format!("{place}: {why}"));
    let text = files::read(path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => Failure::Plain(format!("File not found: {place}")),
        _ => Failure::io(&place, &error),
    })?;
    let text = String::from_utf8(text).map_err(|_| wrong("not JSON"))?;
    let json = Json::parse(&text).map_err(|_| wrong("not JSON"))?;
    let get = |name: &str| {
        field(&json, name).ok_or_else(|| wrong(&format!("the field {name} is not there")))
    };
    let kind = get("type")?;
    let (server, form) = match kind.as_str() {
        "service_account" => {
            let server = field(&json, "token_uri").unwrap_or_else(|| TOKENS.into());
            let key = Private::read(get("private_key")?.as_bytes(), &mut || None)
                .map_err(|_| wrong("the private key cannot be read"))?;
            let number = field(&json, "private_key_id");
            let own = assertion(&key, number, &get("client_email")?, &server, clock::now());
            let own = own.ok_or_else(|| wrong("the private key cannot sign"))?;
            let form = [
                (
                    "grant_type",
                    "urn:ietf:params:oauth:grant-type:jwt-bearer".into(),
                ),
                ("assertion", own),
            ];
            (server, form.to_vec())
        }
        "authorized_user" => {
            let form = [
                ("grant_type", "refresh_token".into()),
                ("client_id", get("client_id")?),
                ("client_secret", get("client_secret")?),
                ("refresh_token", get("refresh_token")?),
            ];
            (TOKENS.into(), form.to_vec())
        }
        kind => {
            return Err(wrong(&format!(
            "waxseal knows the credentials of a service account and of a user, and not those of \
                 the type {}",
            clean(kind)
        )))
        }
    };
    let body: Vec<_> = form
        .iter()
        .map(|(name, value)| format!("{name}={}", escape(value)))
        .collect();
    let body = body.join("&");
    let call = Call {
        method: "POST",
        kind: "application/x-www-form-urlencoded",
        body: Some(&body),
        ..Call::default()
    };
    let answer = api.web.call(&server, &call)?;
    let json = api.json(&answer)?;
    let token = field(&json, "access_token").ok_or_else(|| {
        let why = field(&json, "error_description").or_else(|| field(&json, "error"));
        let why = why.unwrap_or_else(|| format!("status {}", answer.status));
        Failure::Plain(format!(
            "Google does not take the credentials of {place}: {}",
            clean(&why)
        ))
    })?;
    let own = Json::parse(&text).ok();
    let own = own.and_then(|own| field(&own, "project_id").or(field(&own, "quota_project_id")));
    Ok((token, own))
}
/// The signed statement of a service account that it is itself, which is good for an hour.
fn assertion(
    key: &Private,
    number: Option<String>,
    name: &str,
    server: &str,
    now: i64,
) -> Option<String> {
    let mut header = vec![("alg", "RS256".into()), ("typ", "JWT".into())];
    header.extend(number.map(|number| ("kid", number.into())));
    let header = header
        .into_iter()
        .map(|(name, own)| (name.to_string(), own));
    let claims = Json::object([
        ("iss", name.into()),
        ("scope", SCOPE.into()),
        ("aud", server.into()),
        ("iat", Json::number(now)),
        ("exp", Json::number(now + 3600)),
    ]);
    let part = |json: Json| pem::encode_url(json.to_string().as_bytes());
    let text = format!("{}.{}", part(Json::Object(header.collect())), part(claims));
    let signature = key.sign(Algorithm::Pkcs1(256), text.as_bytes()).ok()??;
    Some(format!("{text}.{}", pem::encode_url(&signature)))
}
/// The access token and the project of the machine that this runs on.
fn of_machine(run: &Run) -> Result<(String, Option<String>), Failure> {
    let mut api = Api::new(run.talk, "Google", MACHINE)?;
    api.web.patience = Duration::from_secs(3);
    let fields = [("Metadata-Flavor", "Google".to_string())];
    let call = Call {
        method: "GET",
        fields: &fields,
        near: true,
        ..Call::default()
    };
    let token = format!("{MACHINE}/instance/service-accounts/default/token");
    let token = api.web.call(&token, &call).ok();
    stop::check()?;
    let token = token.and_then(|answer| field(&api.json(&answer).ok()?, "access_token"));
    let token = token.ok_or_else(|| {
        Failure::Plain(
            "Found no credentials for Google Cloud. Give the file of a service account with \
             --dns-google-credentials, or run: gcloud auth application-default login"
                .into(),
        )
    })?;
    let project = format!("{MACHINE}/project/project-id");
    let project = api.web.call(&project, &call).ok();
    let project = project.filter(|answer| answer.status == 200);
    let project = project.and_then(|answer| String::from_utf8(answer.body).ok());
    Ok((token, project.map(|own| own.trim().into())))
}

fn list<'a>(json: &'a Json, name: &str) -> &'a [Json] {
    match at(json, name) {
        Some(Json::Array(all)) => all,
        _ => &[],
    }
}
impl Google<'_> {
    fn ask(&mut self, path: &str) -> Result<Json, Failure> {
        self.send("GET", path, None)?
            .map_err(|(_, failure)| failure)
    }
    /// Send a request. What Google has against it comes with the status.
    fn send(
        &mut self,
        method: &str,
        path: &str,
        body: Option<&Json>,
    ) -> Result<Result<Json, (u16, Failure)>, Failure> {
        let path = format!("{}{path}", self.project);
        let answer = self.api.send(method, &path, body)?;
        let json = self.api.json(&answer)?;
        if answer.status / 100 == 2 {
            return Ok(Ok(json));
        }
        let why = at(&json, "error").and_then(|error| field(error, "message"));
        let why = why.unwrap_or_else(|| "it does not say why".into());
        let failure = Failure::Plain(format!(
            "Google Cloud DNS answered with status {}: {}",
            answer.status,
            clean(&why)
        ));
        Ok(Err((answer.status, failure)))
    }
    fn zone(&mut self, name: &str) -> Result<String, Failure> {
        let domain = name.split_once('.').map_or(name, |(_, rest)| rest);
        if let Some(zone) = self.zones.get(domain) {
            return Ok(zone.clone());
        }
        for zone in above(domain) {
            let found = self.ask(&format!("?dnsName={}.", escape(zone)))?;
            let public = |own: &&Json| field(own, "visibility").as_deref() != Some("private");
            let own = list(&found, "managedZones").iter().find(public);
            if let Some(id) = own.and_then(|own| field(own, "name")) {
                self.zones.insert(domain.into(), id.clone());
                return Ok(id);
            }
        }
        Err(Failure::Plain(format!(
            "Unable to determine managed zone for {domain} using zone names: {}.",
            listed(domain)
        )))
    }
    /// Give a name the texts that it has with one more or one less, as one change, which names
    /// the records as they were read. If they are no longer the same, Google does nothing. False
    /// means that they have to be read again.
    fn change(&mut self, name: &str, text: &str, goes: bool) -> Result<bool, Failure> {
        let zone = self.zone(name)?;
        let place = format!("/{}", escape(&zone));
        let path = format!("{place}/rrsets?name={}.&type=TXT", escape(name));
        let found = self.ask(&path)?;
        let old = list(&found, "rrsets").first();
        let mut texts: Vec<Json> = old.map_or(Vec::new(), |own| list(own, "rrdatas").to_vec());
        let quoted = format!("\"{text}\"");
        let has = |own: &Json| matches!(own, Json::String(own) if *own == quoted || own == text);
        if texts.iter().any(has) != goes {
            return Ok(true);
        }
        if goes {
            texts.retain(|own| !has(own));
        } else {
            texts.push(quoted.clone().into());
        }
        let life = old.and_then(|own| at(own, "ttl").cloned());
        let new = Json::object([
            ("name", format!("{name}.").into()),
            ("type", "TXT".into()),
            ("ttl", life.unwrap_or_else(|| Json::number(LIFE))),
            ("rrdatas", Json::Array(texts.clone())),
        ]);
        let change = Json::object([
            ("deletions", Json::Array(old.cloned().into_iter().collect())),
            (
                "additions",
                Json::Array(if texts.is_empty() { vec![] } else { vec![new] }),
            ),
        ]);
        let made = match self.send("POST", &format!("{place}/changes"), Some(&change))? {
            Ok(made) => made,
            // Records that this takes away are gone or others, or those that it adds are there.
            Err((404 | 409 | 412, _)) => return Ok(false),
            Err((_, failure)) => return Err(failure),
        };
        if field(&made, "status").as_deref() != Some("done") {
            self.changes
                .extend(field(&made, "id").map(|id| (place, id)));
        }
        Ok(true)
    }
}
impl Provider for Google<'_> {
    fn add(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        change(name, || self.change(name, text, false))
    }
    fn remove(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        change(name, || self.change(name, text, true))
    }
    /// The seconds of the option come after this, as Google says only when it has told its
    /// servers.
    fn settle(&mut self) -> Result<bool, Failure> {
        let end = Instant::now() + PATIENCE;
        for (place, id) in std::mem::take(&mut self.changes) {
            let path = format!("{place}/changes/{}", escape(&id));
            while field(&self.ask(&path)?, "status").as_deref() != Some("done") {
                if Instant::now() >= end {
                    return Err(Failure::Plain(
                        "Google Cloud DNS did not make the records in time".into(),
                    ));
                }
                stop::sleep(Duration::from_secs(1))?;
            }
        }
        Ok(false)
    }
}
