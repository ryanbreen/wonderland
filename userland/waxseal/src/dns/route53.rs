//! Records in Amazon Route 53, with requests that are signed as AWS wants it (Signature
//! Version 4), and with the credentials that AWS's own tools find.
use super::{change, clean, escape, Plugin, Provider};
use crate::acme::text as field;
use crate::web::{Answer, Call, Web};
use crate::{clock, files, stop, talk::shown, Failure, Run};
use bu_cipher::{hash, hmac};
use bu_json::Json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const BASE: &str = "https://route53.amazonaws.com";
const SPACE: &str = "https://route53.amazonaws.com/doc/2013-04-01/";
/// Route 53 has one place for the whole world, which signs as this region.
const REGION: &str = "us-east-1";
/// Others can keep the record only for a moment.
const LIFE: u32 = 10;
/// AWS says that a change takes a minute as a rule.
const PATIENCE: Duration = Duration::from_secs(600);
/// What the original says about credentials ends with where to look.
const HELP: &str = "To use the plug-in dns-route53, give it credentials as other AWS tools find \
                    them, which waxseal(1) lists, with the permissions route53:ListHostedZones, \
                    route53:ListResourceRecordSets, route53:ChangeResourceRecordSets, and \
                    route53:GetChange.";

pub struct Keys {
    id: String,
    secret: String,
    token: Option<String>,
}
pub struct Route53<'r> {
    web: Web<'r>,
    base: String,
    keys: Keys,
    /// The public zones with their numbers.
    zones: Option<Vec<(String, String)>>,
    changes: Vec<String>,
    /// Why the last change was not made.
    last: Option<Failure>,
}
/// Why AWS does not do what it was asked, with the name that it has for that.
struct Trouble {
    code: String,
    failure: Failure,
}
pub fn begin<'r>(run: &'r Run<'r>, _: &Plugin) -> Result<Box<dyn Provider + 'r>, Failure> {
    let agent = || format!("{}/{}", crate::NAME, env!("CARGO_PKG_VERSION"));
    let mut near = Web::new(run.talk, agent(), true)?;
    near.patience = Duration::from_secs(2);
    let keys = Keys::find(&mut near)?;
    let web = Web::new(run.talk, agent(), true)?;
    Ok(Box::new(of(web, BASE, keys)))
}
pub fn of<'r>(web: Web<'r>, base: &str, keys: Keys) -> Route53<'r> {
    Route53 {
        web,
        base: base.into(),
        keys,
        zones: None,
        changes: Vec::new(),
        last: None,
    }
}

fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|own| !own.is_empty())
}
impl Keys {
    #[cfg(test)]
    pub fn new(id: &str, secret: &str) -> Self {
        let [id, secret] = [id, secret].map(String::from);
        let token = None;
        Self { id, secret, token }
    }
    /// In the order of AWS's tools: the environment, the files of the user, and what the
    /// machine that this runs on has.
    fn find(web: &mut Web) -> Result<Self, Failure> {
        let own = (
            variable("AWS_ACCESS_KEY_ID"),
            variable("AWS_SECRET_ACCESS_KEY"),
        );
        if let (Some(id), Some(secret)) = own {
            let token = variable("AWS_SESSION_TOKEN");
            return Ok(Self { id, secret, token });
        }
        if let Some(own) = Self::of_files()? {
            return Ok(own);
        }
        if let Some(own) = Self::of_container(web)? {
            return Ok(own);
        }
        let off = variable("AWS_EC2_METADATA_DISABLED");
        let own = if off.is_some_and(|own| own.eq_ignore_ascii_case("true")) {
            None
        } else {
            Self::of_machine(web)?
        };
        own.ok_or_else(|| Failure::Plain(format!("Unable to locate credentials\n{HELP}")))
    }
    /// The files that `aws configure` writes.
    fn of_files() -> Result<Option<Self>, Failure> {
        let place = |name: &str, usual: &str| {
            let own = variable(name).map(PathBuf::from);
            own.or_else(|| {
                Some(
                    PathBuf::from(std::env::var_os("HOME")?)
                        .join(".aws")
                        .join(usual),
                )
            })
        };
        let named = variable("AWS_PROFILE").or_else(|| variable("AWS_DEFAULT_PROFILE"));
        let name = named.as_deref().unwrap_or("default");
        let mut all = BTreeMap::new();
        // What the file of credentials says counts more, so it comes last.
        for (path, title) in [
            (
                place("AWS_CONFIG_FILE", "config"),
                match name {
                    "default" => name.to_string(),
                    name => format!("profile {name}"),
                },
            ),
            (
                place("AWS_SHARED_CREDENTIALS_FILE", "credentials"),
                name.into(),
            ),
        ] {
            let Some(path) = path else {
                continue;
            };
            match files::read(&path) {
                Ok(text) => all.extend(section(&String::from_utf8_lossy(&text), &title)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(Failure::io(&shown(&path), &error)),
            }
        }
        let get = |all: &mut BTreeMap<String, String>, key: &str| all.remove(key);
        let own = (
            get(&mut all, "aws_access_key_id"),
            get(&mut all, "aws_secret_access_key"),
        );
        if let (Some(id), Some(secret)) = own {
            let token = get(&mut all, "aws_session_token");
            return Ok(Some(Self { id, secret, token }));
        }
        // Other ways to get keys, which need a service or a program in between.
        let other = [
            "role_arn",
            "sso_session",
            "sso_start_url",
            "credential_process",
            "web_identity_token_file",
        ];
        if let Some(key) = other.iter().find(|key| all.contains_key(**key)) {
            return Err(Failure::Plain(format!(
                "The AWS profile {name} gets its credentials by {key}, which waxseal cannot do. Put \
                 the credentials into the environment, as with: aws configure export-credentials \
                 --format env"
            )));
        }
        if named.is_some() && all.is_empty() {
            return Err(Failure::Plain(format!(
                "The AWS profile {name} is in none of the files with settings"
            )));
        }
        Ok(None)
    }
    /// A container of ECS or EKS has an address that knows them.
    fn of_container(web: &mut Web) -> Result<Option<Self>, Failure> {
        let url = match variable("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI") {
            Some(path) => format!("http://169.254.170.2{path}"),
            None => match variable("AWS_CONTAINER_CREDENTIALS_FULL_URI") {
                Some(url) => url,
                None => return Ok(None),
            },
        };
        let mut token = variable("AWS_CONTAINER_AUTHORIZATION_TOKEN");
        if let Some(path) = variable("AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE") {
            let text = files::read(Path::new(&path)).map_err(|error| Failure::io(&path, &error))?;
            token = Some(String::from_utf8_lossy(&text).trim().into());
        }
        // Plain HTTP goes only to the addresses that the host of the container answers.
        let hosts = ["169.254.170.2", "169.254.170.23", "[fd00:ec2::23]"];
        let near = hosts.iter().any(|host| {
            let rest = url.strip_prefix("http://").unwrap_or_default();
            let rest = rest.strip_prefix(host);
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', ':']))
        });
        let fields: Vec<_> = token
            .map(|token| ("Authorization", token))
            .into_iter()
            .collect();
        let call = Call {
            method: "GET",
            fields: &fields,
            near,
            ..Call::default()
        };
        let answer = web.call(&url, &call)?;
        Self::of_answer(&answer)
            .map(Some)
            .ok_or_else(|| Failure::Plain("The container's address has no credentials".into()))
    }
    /// A machine of EC2 has the credentials of its role (version 2 of the service).
    fn of_machine(web: &mut Web) -> Result<Option<Self>, Failure> {
        const HOST: &str = "http://169.254.169.254/latest";
        let mut ask = |method, path: &str, field: (&'static str, String)| {
            let call = Call {
                method,
                fields: &[field],
                near: true,
                ..Call::default()
            };
            let answer = web.call(&format!("{HOST}/{path}"), &call);
            answer.ok().filter(|answer| answer.status == 200)
        };
        let body = |answer: Answer| String::from_utf8_lossy(&answer.body).trim().to_string();
        let life = ("X-aws-ec2-metadata-token-ttl-seconds", "300".to_string());
        // On another machine nobody is there.
        let Some(token) = ask("PUT", "api/token", life).map(body) else {
            return stop::check().map(|()| None);
        };
        let token = || ("X-aws-ec2-metadata-token", token.clone());
        const ROLES: &str = "meta-data/iam/security-credentials/";
        let Some(role) = ask("GET", ROLES, token()).map(body) else {
            return Ok(None);
        };
        let role = role.lines().next().unwrap_or_default();
        let answer = ask("GET", &format!("{ROLES}{}", escape(role)), token());
        Ok(answer.as_ref().and_then(Self::of_answer))
    }
    fn of_answer(answer: &Answer) -> Option<Self> {
        let json = Json::parse(std::str::from_utf8(&answer.body).ok()?).ok()?;
        Some(Self {
            id: field(&json, "AccessKeyId")?,
            secret: field(&json, "SecretAccessKey")?,
            token: field(&json, "Token"),
        })
    }

    /// The fields that sign a request.
    fn sign(
        &self,
        (method, host, path, query): (&str, &str, &str, &str),
        body: &str,
        (region, service): (&str, &str),
        time: i64,
    ) -> Vec<(&'static str, String)> {
        let date = clock::format(time, "%Y%m%dT%H%M%SZ");
        let mut fields = vec![("X-Amz-Date", date.clone())];
        fields.extend(
            self.token
                .iter()
                .map(|own| ("X-Amz-Security-Token", own.clone())),
        );
        let mut names = "host".to_string();
        let mut lines = format!("host:{host}\n");
        for (name, value) in &fields {
            let name = name.to_ascii_lowercase();
            lines += &format!("{name}:{value}\n");
            names += &format!(";{name}");
        }
        let whole = format!(
            "{method}\n{path}\n{query}\n{lines}\n{names}\n{}",
            hex(&hash(256, body.as_bytes()))
        );
        let day = &date[..date.len().min(8)];
        let scope = format!("{day}/{region}/{service}/aws4_request");
        let text = format!(
            "AWS4-HMAC-SHA256\n{date}\n{scope}\n{}",
            hex(&hash(256, whole.as_bytes()))
        );
        let mut key = format!("AWS4{}", self.secret).into_bytes();
        for part in [day, region, service, "aws4_request"] {
            key = hmac(256, &key, part.as_bytes());
        }
        let signature = hex(&hmac(256, &key, text.as_bytes()));
        fields.push((
            "Authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={names}, Signature={signature}",
                self.id
            ),
        ));
        fields
    }
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
/// The settings of one section of a file. Those with others below them have no use here.
fn section(text: &str, title: &str) -> BTreeMap<String, String> {
    let (mut found, mut here) = (BTreeMap::new(), false);
    for line in text.lines() {
        if let Some(name) = line.trim().strip_prefix('[') {
            let name = name.split(']').next().unwrap_or_default();
            here = name.split_whitespace().eq(title.split_whitespace());
            continue;
        }
        if !here || line.starts_with([' ', '\t', '#', ';']) {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let value = value.trim();
            if !value.is_empty() {
                found.insert(key.trim().to_ascii_lowercase(), value.to_string());
            }
        }
    }
    found
}
/// What is between the first tag of this name and its end.
fn tag<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = text.split_once(&format!("<{name}>"))?;
    rest.split_once(&format!("</{name}>")).map(|(own, _)| own)
}

impl Route53<'_> {
    fn ask(&mut self, action: &str, place: (&str, &str)) -> Result<String, Failure> {
        let answer = self.send(action, "GET", place, None)?;
        answer.map_err(|trouble| trouble.failure)
    }
    /// Send a request. The parts of a query have to be in the order of their names, and escaped,
    /// as they are signed.
    fn send(
        &mut self,
        action: &str,
        method: &str,
        (path, query): (&str, &str),
        body: Option<&str>,
    ) -> Result<Result<String, Trouble>, Failure> {
        let host = self.base.split_once("://").map_or("", |(_, host)| host);
        let fields = self.keys.sign(
            (method, host, path, query),
            body.unwrap_or_default(),
            (REGION, "route53"),
            clock::now(),
        );
        let call = Call {
            method,
            kind: "text/xml",
            fields: &fields,
            body,
            ..Call::default()
        };
        let mark = if query.is_empty() { "" } else { "?" };
        let url = format!("{}{path}{mark}{query}", self.base);
        let answer = self.web.call(&url, &call)?;
        let text = String::from_utf8_lossy(&answer.body).into_owned();
        if answer.status / 100 == 2 {
            return Ok(Ok(text));
        }
        let status = answer.status.to_string();
        // Some errors have no code: the element with their messages has it as its name.
        let batch = text
            .contains("<InvalidChangeBatch")
            .then_some("InvalidChangeBatch");
        let code = tag(&text, "Code").or(batch).unwrap_or(&status);
        let why = tag(&text, "Message").unwrap_or("the server does not say why");
        let failure = Failure::Plain(format!(
            "An error occurred ({}) when calling the {action} operation: {}\n{HELP}",
            clean(code),
            clean(why)
        ));
        let code = code.into();
        Ok(Err(Trouble { code, failure }))
    }
    /// The number of the zone that a name is in: the public one with the longest name.
    fn zone(&mut self, name: &str) -> Result<String, Failure> {
        if self.zones.is_none() {
            self.zones = Some(self.list()?);
        }
        let zones = self.zones.iter().flatten();
        let own = zones.filter(|(zone, _)| {
            let rest = name.strip_suffix(zone.as_str());
            rest.is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
        });
        let best = own.max_by_key(|(zone, _)| zone.len());
        best.map(|(_, id)| id.clone()).ok_or_else(|| {
            Failure::Plain(format!("Unable to find a Route53 hosted zone for {name}"))
        })
    }
    fn list(&mut self) -> Result<Vec<(String, String)>, Failure> {
        let mut zones = Vec::new();
        let mut query = String::new();
        loop {
            let place = ("/2013-04-01/hostedzone", &*query);
            let text = self.ask("ListHostedZones", place)?;
            for part in text.split("<HostedZone>").skip(1) {
                let public = tag(part, "PrivateZone") != Some("true");
                let (Some(id), Some(name), true) = (tag(part, "Id"), tag(part, "Name"), public)
                else {
                    continue;
                };
                let id = id.rsplit('/').next().unwrap_or_default();
                let name = name.trim_end_matches('.').to_ascii_lowercase();
                if !id.is_empty() && !name.is_empty() {
                    zones.push((name, id.to_string()));
                }
            }
            let more = tag(&text, "IsTruncated") == Some("true");
            let next = tag(&text, "NextMarker").filter(|_| more).map(escape);
            let next = next.map(|next| format!("marker={next}"));
            match next {
                // The same place again would go on without an end.
                Some(next) if next != query => query = next,
                _ => return Ok(zones),
            }
        }
    }
    /// Give a name one text more or one less, as one change, which takes away the records as they
    /// were read and puts the new ones there. If they are no longer the same, AWS does neither.
    /// False means that they have to be read again.
    fn change(&mut self, name: &str, text: &str, goes: bool) -> Result<bool, Failure> {
        let zone = self.zone(name)?;
        let path = format!("/2013-04-01/hostedzone/{}/rrset", escape(&zone));
        // The answer begins at the name, or behind it if the name has no such record.
        let query = format!("maxitems=1&name={}.&type=TXT", escape(name));
        let found = self.ask("ListResourceRecordSets", (&path, &query))?;
        let old = tag(&found, "ResourceRecordSet").filter(|own| {
            let is_name = tag(own, "Name")
                .is_some_and(|own| own.trim_end_matches('.').eq_ignore_ascii_case(name));
            is_name && tag(own, "Type") == Some("TXT")
        });
        if old.is_some_and(|own| tag(own, "SetIdentifier").is_some()) {
            return Err(Failure::Plain(format!(
                "The TXT records of {name} have a routing policy, and waxseal changes only those \
                 that have none"
            )));
        }
        // An alias, or a kind of set that waxseal does not know. It would go away with ours.
        if old.is_some_and(|own| tag(own, "ResourceRecords").is_none()) {
            return Err(Failure::Plain(format!(
                "The TXT record of {name} is an alias of another name, or has no texts of its own. \
                 It stays as it is, and waxseal can put no other beside it"
            )));
        }
        // What others put there stays in the words that AWS has for it. Nothing in a name or in
        // a text of ours has a meaning in XML.
        let all = old.and_then(|own| tag(own, "ResourceRecords"));
        let mut records: Vec<_> = all.map_or(Vec::new(), |all| {
            let all = all.split("<ResourceRecord>").skip(1);
            all.filter_map(|own| tag(own, "Value")).collect()
        });
        let quoted = format!("\"{text}\"");
        let is_ours = |own: &&str| own.replace("&quot;", "\"") == quoted;
        if records.iter().any(is_ours) != goes {
            return Ok(true);
        }
        if goes {
            records.retain(|own| !is_ours(own));
        } else {
            records.push(&quoted);
        }
        let mut changes = String::new();
        let mut add = |action: &str, set: &str| {
            changes += &format!(
                "<Change><Action>{action}</Action><ResourceRecordSet>{set}</ResourceRecordSet>\
                 </Change>"
            );
        };
        if let Some(old) = old {
            add("DELETE", old);
        }
        if !records.is_empty() {
            let life = old.and_then(|own| tag(own, "TTL"));
            let life = life.map_or(LIFE.to_string(), String::from);
            let records: String = records
                .iter()
                .map(|own| format!("<ResourceRecord><Value>{own}</Value></ResourceRecord>"))
                .collect();
            add(
                "CREATE",
                &format!(
                    "<Name>{name}.</Name><Type>TXT</Type><TTL>{life}</TTL>\
                     <ResourceRecords>{records}</ResourceRecords>"
                ),
            );
        }
        let body = format!(
            "<ChangeResourceRecordSetsRequest xmlns=\"{SPACE}\"><ChangeBatch><Comment>{} certificate \
             validation</Comment><Changes>{changes}</Changes></ChangeBatch>\
             </ChangeResourceRecordSetsRequest>",
            crate::NAME
        );
        let action = "ChangeResourceRecordSets";
        let place = (&*format!("{path}/"), "");
        match self.send(action, "POST", place, Some(&body))? {
            Ok(text) => {
                let id = tag(&text, "Id").and_then(|id| id.rsplit('/').next());
                self.changes.extend(id.map(String::from));
                Ok(true)
            }
            // The first is for records that are not as this change has them. The others say that
            // AWS still has too much to do.
            Err(Trouble { code, failure }) => match code.as_str() {
                "InvalidChangeBatch" | "PriorRequestNotComplete" | "Throttling" => {
                    self.last = Some(failure);
                    Ok(false)
                }
                _ => Err(failure),
            },
        }
    }
    fn change_all(&mut self, name: &str, text: &str, goes: bool) -> Result<(), Failure> {
        self.last = None;
        let done = change(name, || self.change(name, text, goes));
        // What AWS said last is why.
        done.map_err(|failure| self.last.take().unwrap_or(failure))
    }
}
impl Provider for Route53<'_> {
    fn add(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        self.change_all(name, text, false)
    }
    fn remove(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        self.change_all(name, text, true)
    }
    fn settle(&mut self) -> Result<bool, Failure> {
        let end = Instant::now() + PATIENCE;
        for id in std::mem::take(&mut self.changes) {
            let path = format!("/2013-04-01/change/{}", escape(&id));
            loop {
                let text = self.ask("GetChange", (&path, ""))?;
                if tag(&text, "Status") == Some("INSYNC") {
                    break;
                }
                if Instant::now() >= end {
                    return Err(Failure::Plain(
                        "Route 53 did not pass the records on in time".into(),
                    ));
                }
                stop::sleep(Duration::from_secs(5))?;
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first case of AWS's own list for Signature Version 4, and its keys.
    #[test]
    fn a_signature() {
        let keys = Keys::new("AKIDEXAMPLE", "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY");
        let request = ("GET", "example.amazonaws.com", "/", "");
        let fields = keys.sign(request, "", ("us-east-1", "service"), 1_440_938_160);
        assert_eq!(fields[0], ("X-Amz-Date", "20150830T123600Z".into()));
        assert_eq!(
            fields[1].1,
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, \
             SignedHeaders=host;x-amz-date, \
             Signature=5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
        );
    }
    #[test]
    fn a_section_of_the_settings() {
        let text = "[default]\nregion = x\n[profile  two]\n# a = b\naws_access_key_id=ID\ns3 =\n  \
                    max=1\naws_secret_access_key = a/b+c=\n[three]\nregion = y\n";
        let own = section(text, "profile two");
        assert_eq!(own.len(), 2);
        assert_eq!(own["aws_secret_access_key"], "a/b+c=");
        assert!(section(text, "four").is_empty());
    }
    #[test]
    fn parts_of_an_answer() {
        assert_eq!(
            tag("<A><Id>/hostedzone/Z1</Id></A>", "Id"),
            Some("/hostedzone/Z1")
        );
        for bad in ["", "<Id>", "</Id><Id>", "<Id/>"] {
            assert_eq!(tag(bad, "Id"), None, "{bad}");
        }
    }
}
