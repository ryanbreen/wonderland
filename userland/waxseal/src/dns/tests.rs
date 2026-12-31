//! Each provider with a stand-in on loopback that has a list of what it expects and what it
//! answers. What it expects was recorded from the original where that asks the same.
use super::*;
use crate::options::Options;
use crate::talk::Talk;
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::thread::JoinHandle;

const NAME: &str = "_acme-challenge.a.zone.test";

/// A request as `METHOD PATH`, with its body after a space, and the answer with its status.
type Step = (&'static str, u16, &'static str);

/// Answer these requests, in this order.
fn expect(steps: Vec<Step>) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let work = std::thread::spawn(move || {
        let mut steps = steps.into_iter().peekable();
        while steps.peek().is_some() {
            let mut stream = BufReader::new(listener.accept().unwrap().0);
            while let Some((expected, status, answer)) = steps.peek() {
                let Some(request) = read(&mut stream) else {
                    break;
                };
                assert_eq!(request, *expected);
                let head = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\n\r\n{answer}",
                    answer.len()
                );
                stream.get_mut().write_all(head.as_bytes()).unwrap();
                steps.next();
            }
        }
    });
    (base, work)
}
fn read(stream: &mut impl BufRead) -> Option<String> {
    let mut line = String::new();
    stream.read_line(&mut line).ok()?;
    let mut request = line.rsplit_once(' ')?.0.to_string();
    let mut length = 0;
    loop {
        line.clear();
        stream.read_line(&mut line).ok()?;
        let Some((name, value)) = line.trim_end().split_once(": ") else {
            break;
        };
        if name.eq_ignore_ascii_case("Content-Length") {
            length = value.parse().ok()?;
        }
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body).ok()?;
    if length > 0 {
        request += &format!(" {}", String::from_utf8(body).ok()?);
    }
    Some(request)
}
fn talk() -> Talk {
    let mut options = Options::default();
    options.set("quiet", Value::On(true));
    Talk::new(&options)
}
fn all_well(done: Result<(), Failure>) {
    assert!(done.is_ok(), "{done:?}");
}

#[test]
fn cloudflare_adds_a_record_and_deletes_it_by_its_number() {
    const ZONE: &str = r#"{"success":true,"errors":[],"result":[{"id":"z1","name":"zone.test"}]}"#;
    const NONE: &str = r#"{"success":true,"errors":[],"result":[]}"#;
    let (base, server) = expect(vec![
        ("GET /zones?name=a.zone.test&per_page=1", 200, NONE),
        ("GET /zones?name=zone.test&per_page=1", 200, ZONE),
        (
            r#"POST /zones/z1/dns_records {"content":"text","name":"_acme-challenge.a.zone.test","ttl":120,"type":"TXT"}"#,
            200,
            r#"{"success":true,"result":{"id":"r1"}}"#,
        ),
        ("DELETE /zones/z1/dns_records/r1", 200, r#"{"success":true,"result":{"id":"r1"}}"#),
        (
            "GET /zones/z1/dns_records?type=TXT&name=_acme-challenge.a.zone.test&content=old&per_page=1",
            200,
            NONE,
        ),
        ("GET /zones?name=b.test&per_page=1", 403, r#"{"success":false,"errors":[{"code":9109,"message":"Invalid access token"}]}"#),
    ]);
    let talk = talk();
    let mut own = cloudflare::of(Api::new(&talk, "Cloudflare", &base).unwrap());
    all_well(own.add(NAME, "text"));
    all_well(own.remove(NAME, "text"));
    // One that this run does not know, and that is not there.
    all_well(own.remove(NAME, "old"));
    let why = own.add("_acme-challenge.b.test", "x").unwrap_err().text();
    assert!(why.contains("9109 Invalid access token") && why.contains("valid Cloudflare Token?"));
    server.join().unwrap();
}

#[test]
fn desec_keeps_what_others_put_there() {
    let (base, server) = expect(vec![
        (
            "GET /domains/?owns_qname=_acme-challenge.a.zone.test",
            200,
            r#"[{"name":"zone.test","minimum_ttl":3600}]"#,
        ),
        (
            "GET /domains/zone.test/rrsets/_acme-challenge.a/TXT/",
            404,
            "{}",
        ),
        (
            r#"PATCH /domains/zone.test/rrsets/ [{"records":["\"text\""],"subname":"_acme-challenge.a","ttl":3600,"type":"TXT"}]"#,
            200,
            "[]",
        ),
        // Somebody else wrote what was there before.
        (
            "GET /domains/zone.test/rrsets/_acme-challenge.a/TXT/",
            200,
            r#"{"ttl":7200,"records":["\"other\""]}"#,
        ),
        (
            r#"PATCH /domains/zone.test/rrsets/ [{"records":["\"other\"","\"text\""],"subname":"_acme-challenge.a","ttl":7200,"type":"TXT"}]"#,
            200,
            "[]",
        ),
        (
            "GET /domains/zone.test/rrsets/_acme-challenge.a/TXT/",
            200,
            r#"{"ttl":7200,"records":["\"text\"","\"other\""]}"#,
        ),
        (
            "GET /domains/zone.test/rrsets/_acme-challenge.a/TXT/",
            200,
            r#"{"ttl":7200,"records":["\"text\"","\"other\""]}"#,
        ),
        (
            r#"PATCH /domains/zone.test/rrsets/ [{"records":["\"other\""],"subname":"_acme-challenge.a","ttl":7200,"type":"TXT"}]"#,
            200,
            "[]",
        ),
        (
            "GET /domains/zone.test/rrsets/_acme-challenge.a/TXT/",
            200,
            r#"{"ttl":7200,"records":["\"other\""]}"#,
        ),
        ("GET /domains/?owns_qname=_acme-challenge.b.test", 200, "[]"),
    ]);
    let talk = talk();
    let mut own = desec::of(Api::new(&talk, "deSEC", &base).unwrap());
    all_well(own.add(NAME, "text"));
    all_well(own.remove(NAME, "text"));
    let why = own.add("_acme-challenge.b.test", "x").unwrap_err().text();
    assert!(
        why.contains("no domain that _acme-challenge.b.test is in"),
        "{why}"
    );
    server.join().unwrap();
}

#[test]
fn google_changes_a_name_as_a_whole() {
    const HAS: &str = r#"{"rrsets":[{"name":"_acme-challenge.a.zone.test.","rrdatas":["\"other\""],"ttl":30,"type":"TXT"}]}"#;
    const LIST: &str =
        "GET /projects/p/managedZones/out/rrsets?name=_acme-challenge.a.zone.test.&type=TXT";
    let (base, server) = expect(vec![
        (
            "GET /projects/p/managedZones?dnsName=a.zone.test.",
            200,
            "{}",
        ),
        (
            "GET /projects/p/managedZones?dnsName=zone.test.",
            200,
            r#"{"managedZones":[{"name":"in","visibility":"private"},{"name":"out","visibility":"public"}]}"#,
        ),
        (LIST, 200, r#"{"rrsets":[]}"#),
        // The records of others came in between.
        (
            r#"POST /projects/p/managedZones/out/changes {"additions":[{"name":"_acme-challenge.a.zone.test.","rrdatas":["\"text\""],"ttl":60,"type":"TXT"}],"deletions":[]}"#,
            409,
            r#"{"error":{"code":409,"message":"Already there"}}"#,
        ),
        (LIST, 200, HAS),
        (
            r#"POST /projects/p/managedZones/out/changes {"additions":[{"name":"_acme-challenge.a.zone.test.","rrdatas":["\"other\"","\"text\""],"ttl":30,"type":"TXT"}],"deletions":[{"name":"_acme-challenge.a.zone.test.","rrdatas":["\"other\""],"ttl":30,"type":"TXT"}]}"#,
            200,
            r#"{"id":"9","status":"pending"}"#,
        ),
        (
            "GET /projects/p/managedZones/out/changes/9",
            200,
            r#"{"id":"9","status":"done"}"#,
        ),
        (
            LIST,
            200,
            r#"{"rrsets":[{"name":"_acme-challenge.a.zone.test.","rrdatas":["\"text\""],"ttl":60,"type":"TXT"}]}"#,
        ),
        (
            r#"POST /projects/p/managedZones/out/changes {"additions":[],"deletions":[{"name":"_acme-challenge.a.zone.test.","rrdatas":["\"text\""],"ttl":60,"type":"TXT"}]}"#,
            403,
            r#"{"error":{"code":403,"message":"Forbidden"}}"#,
        ),
    ]);
    let talk = talk();
    let mut own = google::of(Api::new(&talk, "Google", &base).unwrap(), "p");
    all_well(own.add(NAME, "text"));
    assert!(!own.settle().unwrap());
    let why = own.remove(NAME, "text").unwrap_err().text();
    assert_eq!(why, "Google Cloud DNS answered with status 403: Forbidden");
    server.join().unwrap();
}

/// Route 53 changes the records of a name together, so those of others go along with ours, in the
/// words that AWS has for them, and are there when ours is gone.
#[test]
fn route53_keeps_what_others_put_there() {
    const LIST: &str =
        "GET /2013-04-01/hostedzone/Z1/rrset?maxitems=1&name=_acme-challenge.a.zone.test.&type=TXT";
    let set = |life: u32, values: &[&str]| {
        let values: String = values
            .iter()
            .map(|own| format!("<ResourceRecord><Value>{own}</Value></ResourceRecord>"))
            .collect();
        format!(
            "<Name>_acme-challenge.a.zone.test.</Name><Type>TXT</Type><TTL>{life}</TTL>\
             <ResourceRecords>{values}</ResourceRecords>"
        )
    };
    let has = |set: &str| {
        let set = format!(
            "<?xml version=\"1.0\"?><R><ResourceRecordSets><ResourceRecordSet>{set}\
             </ResourceRecordSet></ResourceRecordSets><IsTruncated>true</IsTruncated></R>"
        );
        &*set.leak()
    };
    let post = |changes: &[(&str, &str)]| {
        let changes: String = changes
            .iter()
            .map(|(action, set)| {
                format!(
                    "<Change><Action>{action}</Action><ResourceRecordSet>{set}</ResourceRecordSet>\
                     </Change>"
                )
            })
            .collect();
        let own = format!(
            "POST /2013-04-01/hostedzone/Z1/rrset/ <ChangeResourceRecordSetsRequest \
             xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\"><ChangeBatch>\
             <Comment>waxseal certificate validation</Comment><Changes>{changes}</Changes>\
             </ChangeBatch></ChangeResourceRecordSetsRequest>"
        );
        &*own.leak()
    };
    const DONE: &str = "<R><Id>/change/C1</Id><Status>PENDING</Status></R>";
    const OTHER: &str = "&quot;of &amp; others&quot;";
    const ALIAS: &str = "<Name>_acme-challenge.a.zone.test.</Name><Type>TXT</Type><AliasTarget>\
                         <HostedZoneId>Z1</HostedZoneId><DNSName>b.zone.test.</DNSName>\
                         <EvaluateTargetHealth>false</EvaluateTargetHealth></AliasTarget>";
    let (ours, theirs) = (set(10, &["\"text\""]), set(300, &[OTHER]));
    let both = set(300, &[OTHER, "\"text\""]);
    let next = set(300, &[OTHER, "&quot;text&quot;", "\"new\""]);
    let rest = set(300, &[OTHER, "\"new\""]);
    let (base, server) = expect(vec![
        (
            "GET /2013-04-01/hostedzone",
            200,
            "<HostedZone><Id>/hostedzone/Z1</Id><Name>zone.test.</Name></HostedZone>",
        ),
        // What is behind the name is none of its records.
        (
            LIST,
            200,
            "<ResourceRecordSet><Name>b.zone.test.</Name><Type>TXT</Type></ResourceRecordSet>",
        ),
        // Others put theirs there in between.
        (
            post(&[("CREATE", &ours)]),
            400,
            "<E><Code>InvalidChangeBatch</Code><Message>it already exists</Message></E>",
        ),
        (LIST, 200, "<R/>"),
        // The other form of the same.
        (
            post(&[("CREATE", &ours)]),
            400,
            "<InvalidChangeBatch xmlns=\"x\"><Messages><Message>it already exists</Message>\
             </Messages></InvalidChangeBatch>",
        ),
        (LIST, 200, has(&theirs)),
        (post(&[("DELETE", &theirs), ("CREATE", &both)]), 200, DONE),
        ("GET /2013-04-01/change/C1", 200, "<Status>INSYNC</Status>"),
        // At the end only ours goes.
        (LIST, 200, has(&next)),
        (post(&[("DELETE", &next), ("CREATE", &rest)]), 200, DONE),
        // Another run, with a name that has no other records.
        (LIST, 200, has(&ours)),
        (post(&[("DELETE", &ours)]), 200, DONE),
        (LIST, 200, "<R/>"),
        // One that is no text but an alias is not ours to change.
        (LIST, 200, has(ALIAS)),
        (LIST, 200, has(ALIAS)),
        (
            LIST,
            403,
            "<E><Code>AccessDenied</Code><Message>no</Message></E>",
        ),
    ]);
    let talk = talk();
    let web = Web::new(&talk, "x".into(), true).unwrap();
    let mut own = route53::of(web, &base, route53::Keys::new("id", "secret"));
    all_well(own.add(NAME, "text"));
    assert!(own.settle().unwrap());
    all_well(own.remove(NAME, "text"));
    all_well(own.remove(NAME, "text"));
    all_well(own.remove(NAME, "text"));
    for goes in [false, true] {
        let done = if goes {
            own.remove(NAME, "text")
        } else {
            own.add(NAME, "text")
        };
        let why = done.unwrap_err().text();
        assert!(why.contains(NAME) && why.contains("alias"), "{why}");
    }
    let why = own.add(NAME, "text").unwrap_err().text();
    assert!(
        why.contains("(AccessDenied) when calling the ListResourceRecordSets")
            && why.contains("route53:ListResourceRecordSets"),
        "{why}"
    );
    server.join().unwrap();
}

/// Whatever a provider answers, there is an error or none, and an end.
#[test]
fn damaged_answers() {
    let good = r#"{"success":true,"result":"success","data":[{"id":7,"customer_name":"zone.test"}],"name":"zone.test","managedZones":[{"name":"z"}],"rrsets":[{"rrdatas":["x"]}],"records":["a"],"id":"1","status":"done","errors":[{"code":1}]}"#;
    let mut seed = 7u32;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize
    };
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = BufReader::new(stream);
            while read(&mut stream).is_some() {
                let mut bad = good.as_bytes().to_vec();
                for _ in 0..random() % 3 {
                    let at = random() % bad.len();
                    bad[at] = b"[]{}\",: 0\xff"[random() % 10];
                }
                let status = [200, 200, 200, 404, 500][random() % 5];
                let head = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\n\r\n",
                    bad.len()
                );
                let whole = [head.as_bytes(), &bad].concat();
                if stream.get_mut().write_all(&whole).is_err() {
                    break;
                }
            }
        }
    });
    let talk = talk();
    let api = || Api::new(&talk, "x", &base).unwrap();
    for _ in 0..100 {
        let all: [Box<dyn Provider + '_>; 4] = [
            Box::new(cloudflare::of(api())),
            Box::new(desec::of(api())),
            Box::new(google::of(api(), "p")),
            Box::new(infomaniak::of(api())),
        ];
        for mut own in all {
            let _ = own.add(NAME, "text");
            let _ = own.settle();
            let _ = own.remove(NAME, "text");
        }
    }
}
