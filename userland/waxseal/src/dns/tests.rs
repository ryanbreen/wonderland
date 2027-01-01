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
        if name == "X-Filter" {
            request += &format!(" {value}");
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
        ("GET /zones?name=_acme-challenge.a.zone.test&per_page=1", 200, NONE),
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
        ("GET /zones?name=_acme-challenge.b.test&per_page=1", 403, r#"{"success":false,"errors":[{"code":9109,"message":"Invalid access token"}]}"#),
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
            "GET /projects/p/managedZones?dnsName=_acme-challenge.a.zone.test.",
            200,
            "{}",
        ),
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

/// Add a record, delete it by its number, look for one that is not there, and look for one that is
/// there from another run. Then there is a name that the account does not have.
fn numbered(steps: Vec<Step>, of: impl for<'r> Fn(Api<'r>) -> Box<dyn Provider + 'r>) -> String {
    let (base, server) = expect(steps);
    let talk = talk();
    let mut own = of(Api::new(&talk, "X", &base).unwrap());
    all_well(own.add(NAME, "text"));
    all_well(own.remove(NAME, "text"));
    all_well(own.remove(NAME, "old"));
    all_well(own.remove(NAME, "left"));
    let why = own.add("_acme-challenge.b.test", "x").unwrap_err().text();
    server.join().unwrap();
    why
}
#[test]
fn digitalocean_goes_by_the_number_of_a_record() {
    const LIST: &str =
        "GET /domains/zone.test/records?type=TXT&name=_acme-challenge.a.zone.test&per_page=200";
    const HAS: &str =
        r#"{"domain_records":[{"id":7,"data":"other"},{"id":8,"data":"left"}],"links":{}}"#;
    let steps = vec![
        ("GET /domains/_acme-challenge.a.zone.test", 404, "{}"),
        (
            "GET /domains/a.zone.test",
            404,
            r#"{"id":"not_found","message":"no"}"#,
        ),
        (
            "GET /domains/zone.test",
            200,
            r#"{"domain":{"name":"zone.test","ttl":1800}}"#,
        ),
        (
            r#"POST /domains/zone.test/records {"data":"text","name":"_acme-challenge.a","ttl":60,"type":"TXT"}"#,
            201,
            r#"{"domain_record":{"id":28448433,"type":"TXT"}}"#,
        ),
        ("DELETE /domains/zone.test/records/28448433", 204, ""),
        (LIST, 200, HAS),
        (LIST, 200, HAS),
        ("DELETE /domains/zone.test/records/8", 204, ""),
        ("GET /domains/_acme-challenge.b.test", 404, "{}"),
        ("GET /domains/b.test", 404, "{}"),
        (
            "GET /domains/test",
            401,
            r#"{"id":"Unauthorized","message":"Unable to authenticate you"}"#,
        ),
    ];
    let why = numbered(steps, |api| Box::new(digitalocean::of(api)));
    assert_eq!(
        why,
        "X answered with status 401: Unable to authenticate you"
    );
}
#[test]
fn dnsimple_finds_the_account_of_a_user() {
    const LIST: &str =
        "GET /2/zones/zone.test/records?name=_acme-challenge.a&type=TXT&per_page=100";
    const HAS: &str = r#"{"data":[{"id":8,"content":"\"left\""}]}"#;
    let steps = vec![
        (
            "GET /whoami",
            200,
            r#"{"data":{"user":{"id":1},"account":null}}"#,
        ),
        ("GET /accounts", 200, r#"{"data":[{"id":1},{"id":2}]}"#),
        ("GET /1/zones/_acme-challenge.a.zone.test", 404, "{}"),
        ("GET /2/zones/_acme-challenge.a.zone.test", 404, "{}"),
        ("GET /1/zones/a.zone.test", 404, "{}"),
        ("GET /2/zones/a.zone.test", 404, "{}"),
        ("GET /1/zones/zone.test", 404, "{}"),
        ("GET /2/zones/zone.test", 200, r#"{"data":{"id":9}}"#),
        (
            r#"POST /2/zones/zone.test/records {"content":"text","name":"_acme-challenge.a","ttl":60,"type":"TXT"}"#,
            201,
            r#"{"data":{"id":5}}"#,
        ),
        ("DELETE /2/zones/zone.test/records/5", 204, ""),
        (LIST, 200, HAS),
        (LIST, 200, HAS),
        ("DELETE /2/zones/zone.test/records/8", 204, ""),
        ("GET /1/zones/_acme-challenge.b.test", 404, "{}"),
        ("GET /2/zones/_acme-challenge.b.test", 404, "{}"),
        ("GET /1/zones/b.test", 404, "{}"),
        ("GET /2/zones/b.test", 404, "{}"),
        ("GET /1/zones/test", 404, "{}"),
        ("GET /2/zones/test", 404, "{}"),
    ];
    let why = numbered(steps, |api| Box::new(dnsimple::of(api)));
    assert_eq!(
        why,
        "The account at DNSimple has no domain for b.test, using the names: \
         ['_acme-challenge.b.test', 'b.test', 'test']."
    );
}
#[test]
fn dnsmadeeasy_signs_the_time() {
    // The example of its documentation.
    let own = dnsmadeeasy::signed("c9b5625f-9834-4ff8-baba-4ed5f32cae55", 1_297_544_344);
    assert_eq!(own[0].1, "Sat, 12 Feb 2011 20:59:04 GMT");
    assert_eq!(own[1].1, "b3502e6116a324f3cf4a8ed693d78bcee8d8fe3c");
    const LIST: &str = "GET /dns/managed/4/records?recordName=_acme-challenge.a&type=TXT";
    const HAS: &str = r#"{"data":[{"id":8,"value":"\"left\""}],"totalPages":1}"#;
    let steps = vec![
        (
            "GET /dns/managed/",
            200,
            r#"{"totalPages":2,"data":[{"name":"x.test","id":3}]}"#,
        ),
        (
            "GET /dns/managed/?page=1",
            200,
            r#"{"totalPages":2,"data":[{"name":"zone.test","id":4}]}"#,
        ),
        (
            r#"POST /dns/managed/4/records/ {"gtdLocation":"DEFAULT","name":"_acme-challenge.a","ttl":60,"type":"TXT","value":"text"}"#,
            201,
            r#"{"id":5}"#,
        ),
        ("DELETE /dns/managed/4/records/5", 200, ""),
        (LIST, 200, HAS),
        (LIST, 200, HAS),
        ("DELETE /dns/managed/4/records/8", 200, ""),
    ];
    let why = numbered(steps, |api| Box::new(dnsmadeeasy::of(api)));
    assert!(why.starts_with("The account at DNS Made Easy has no domain for b.test"));
}
#[test]
fn linode_filters_its_domains() {
    let list = |page: u32| &*format!("GET /domains/4/records?page_size=500&page={page}").leak();
    const ONE: &str =
        r#"{"data":[{"id":7,"type":"A","name":"_acme-challenge.a","target":"left"}],"pages":2}"#;
    const TWO: &str =
        r#"{"data":[{"id":8,"type":"TXT","name":"_acme-challenge.a","target":"left"}],"pages":2}"#;
    let steps = vec![
        (
            r#"GET /domains {"domain":"_acme-challenge.a.zone.test"}"#,
            200,
            r#"{"data":[],"pages":1}"#,
        ),
        (
            r#"GET /domains {"domain":"a.zone.test"}"#,
            200,
            r#"{"data":[],"pages":1}"#,
        ),
        (
            r#"GET /domains {"domain":"zone.test"}"#,
            200,
            r#"{"data":[{"id":4,"domain":"zone.test"}]}"#,
        ),
        (
            r#"POST /domains/4/records {"name":"_acme-challenge.a","target":"text","ttl_sec":300,"type":"TXT"}"#,
            200,
            r#"{"id":5}"#,
        ),
        ("DELETE /domains/4/records/5", 200, "{}"),
        (list(1), 200, ONE),
        (list(2), 200, TWO),
        (list(1), 200, ONE),
        (list(2), 200, TWO),
        ("DELETE /domains/4/records/8", 200, "{}"),
        (
            r#"GET /domains {"domain":"_acme-challenge.b.test"}"#,
            200,
            r#"{"data":[],"pages":1}"#,
        ),
        (
            r#"GET /domains {"domain":"b.test"}"#,
            401,
            r#"{"errors":[{"reason":"Invalid Token"},{"reason":"Try again","field":"x"}]}"#,
        ),
    ];
    let why = numbered(steps, |api| Box::new(linode::of(api)));
    assert_eq!(why, "X answered with status 401: Invalid Token; Try again");
}
#[test]
fn luadns_takes_whole_names() {
    const LIST: &str = "GET /zones/4/records?limit=500&page=1";
    const HAS: &str = r#"[{"id":7,"name":"zone.test.","type":"TXT","content":"left"},{"id":8,"name":"_acme-challenge.a.zone.test.","type":"TXT","content":"left"}]"#;
    let steps = vec![
        (
            "GET /zones?query=_acme-challenge.a.zone.test&limit=500&page=1",
            200,
            "[]",
        ),
        ("GET /zones?query=a.zone.test&limit=500&page=1", 200, "[]"),
        (
            "GET /zones?query=zone.test&limit=500&page=1",
            200,
            r#"[{"id":3,"name":"my-zone.test"},{"id":4,"name":"zone.test"}]"#,
        ),
        (
            r#"POST /zones/4/records {"content":"text","name":"_acme-challenge.a.zone.test.","ttl":300,"type":"TXT"}"#,
            200,
            r#"{"id":5}"#,
        ),
        ("DELETE /zones/4/records/5", 200, r#"{"id":5}"#),
        (LIST, 200, HAS),
        (LIST, 200, HAS),
        ("DELETE /zones/4/records/8", 404, "{}"),
        (
            "GET /zones?query=_acme-challenge.b.test&limit=500&page=1",
            403,
            r#"{"status":"Forbidden","request_id":"1","message":"API key is\nnot valid"}"#,
        ),
    ];
    let why = numbered(steps, |api| Box::new(luadns::of(api)));
    assert_eq!(why, "X answered with status 403: API key is not valid");
    assert_eq!(
        basic("Aladdin", "open sesame").1,
        "Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ=="
    );
}
#[test]
fn ovh_puts_its_changes_into_service() {
    // "secret+consumer+GET+https://eu.api.ovh.com/1.0/me++1366560945", through sha1sum.
    let keys = ("secret".to_string(), "consumer".to_string());
    let own = ovh::signature(
        &keys,
        "GET",
        "https://eu.api.ovh.com/1.0/me",
        "",
        1_366_560_945,
    );
    assert_eq!(own, "$1$6034a744d2c29709d3bb35232f73e16cc77f7246");
    const LIST: &str =
        "GET /domain/zone/zone.test/record?fieldType=TXT&subDomain=_acme-challenge.a";
    const FRESH: Step = ("POST /domain/zone/zone.test/refresh", 200, "null");
    let steps = vec![
        ("GET /auth/time", 200, "1366560945"),
        (
            "GET /domain/zone/_acme-challenge.a.zone.test",
            403,
            r#"{"message":"This call has not been granted"}"#,
        ),
        (
            "GET /domain/zone/a.zone.test",
            404,
            r#"{"message":"This service does not exist"}"#,
        ),
        ("GET /domain/zone/zone.test", 200, r#"{"name":"zone.test"}"#),
        (
            r#"POST /domain/zone/zone.test/record {"fieldType":"TXT","subDomain":"_acme-challenge.a","target":"text","ttl":60}"#,
            200,
            r#"{"id":5}"#,
        ),
        FRESH,
        ("DELETE /domain/zone/zone.test/record/5", 200, "null"),
        FRESH,
        (LIST, 200, "[]"),
        (LIST, 200, "[7,8]"),
        (
            "GET /domain/zone/zone.test/record/7",
            200,
            r#"{"id":7,"target":"other"}"#,
        ),
        (
            "GET /domain/zone/zone.test/record/8",
            200,
            r#"{"id":8,"target":"\"left\""}"#,
        ),
        ("DELETE /domain/zone/zone.test/record/8", 200, "null"),
        FRESH,
        ("GET /domain/zone/_acme-challenge.b.test", 404, "{}"),
        (
            "GET /domain/zone/b.test",
            403,
            r#"{"message":"This call has not been granted"}"#,
        ),
    ];
    let why = numbered(steps, |api| Box::new(ovh::of(api, "secret", "consumer")));
    assert_eq!(
        why,
        "X answered with status 403: This call has not been granted"
    );
}

/// The three that have all texts of a name together: those of others stay.
#[test]
fn gehirn_keeps_what_others_put_there() {
    const SET: &str = "GET /zones/z/versions/v/records/_acme-challenge.a.zone.test./IN/TXT";
    let put = |ttl: u32, texts: &str| {
        &*format!(
            "PUT /zones/z/versions/v/records/_acme-challenge.a.zone.test./IN/TXT \
             {{\"enable_alias\":false,\"name\":\"_acme-challenge.a.zone.test.\",\"records\":[{texts}],\
             \"ttl\":{ttl},\"type\":\"TXT\"}}"
        )
        .leak()
    };
    const OTHER: &str = r#"{"name":"_acme-challenge.a.zone.test.","type":"TXT","enable_alias":false,"ttl":30,"records":[{"data":"other"}]}"#;
    const BOTH: &str = r#"{"name":"_acme-challenge.a.zone.test.","type":"TXT","enable_alias":false,"ttl":30,"records":[{"data":"other"},{"data":"text"}]}"#;
    const OURS: &str = r#"{"name":"_acme-challenge.a.zone.test.","type":"TXT","enable_alias":false,"ttl":60,"records":[{"data":"text"}]}"#;
    let (base, server) = expect(vec![
        (
            "GET /zones",
            200,
            r#"[{"id":"y","name":"b.zone.test","current_version_id":"w"},{"id":"z","name":"zone.test","current_version_id":"v"}]"#,
        ),
        (SET, 404, "{}"),
        (put(60, r#"{"data":"text"}"#), 200, "{}"),
        // Somebody else wrote theirs in the same moment.
        (SET, 200, OTHER),
        (put(30, r#"{"data":"other"},{"data":"text"}"#), 200, "{}"),
        (SET, 200, BOTH),
        (SET, 200, BOTH),
        (put(30, r#"{"data":"other"}"#), 200, "{}"),
        (SET, 200, OTHER),
        // Where ours is the last one, the name has no text anymore.
        (SET, 200, OURS),
        (
            "DELETE /zones/z/versions/v/records/_acme-challenge.a.zone.test./IN/TXT",
            204,
            "",
        ),
        (SET, 404, "{}"),
        (SET, 200, r#"{"enable_alias":true,"alias_to":"b.test."}"#),
    ]);
    let talk = talk();
    let mut own = gehirn::of(Api::new(&talk, "Gehirn", &base).unwrap());
    all_well(own.add(NAME, "text"));
    all_well(own.remove(NAME, "text"));
    all_well(own.remove(NAME, "text"));
    let why = own.add(NAME, "text").unwrap_err().text();
    assert!(why.contains("alias of another name"), "{why}");
    let why = own.add("_acme-challenge.b.test", "x").unwrap_err().text();
    assert!(why.contains("no domain for b.test"), "{why}");
    server.join().unwrap();
}
#[test]
fn nsone_keeps_what_others_put_there() {
    const SET: &str = "GET /zones/zone.test/_acme-challenge.a.zone.test/TXT";
    const NEW: &str = r#"PUT /zones/zone.test/_acme-challenge.a.zone.test/TXT {"answers":[{"answer":["text"]}],"domain":"_acme-challenge.a.zone.test","ttl":60,"type":"TXT","zone":"zone.test"}"#;
    const OTHER: &str = r#"{"answers":[{"answer":["other"],"id":"1","meta":{"up":true}}]}"#;
    const BOTH: &str =
        r#"{"answers":[{"answer":["text"]},{"answer":["other"],"id":"1","meta":{"up":true}}]}"#;
    let (base, server) = expect(vec![
        ("GET /zones/_acme-challenge.a.zone.test", 404, "{}"),
        (
            "GET /zones/a.zone.test",
            404,
            r#"{"message":"zone not found"}"#,
        ),
        ("GET /zones/zone.test", 200, r#"{"zone":"zone.test"}"#),
        (SET, 404, r#"{"message":"record not found"}"#),
        // Somebody else made it in between.
        (NEW, 400, r#"{"message":"record already exists"}"#),
        (SET, 200, OTHER),
        (SET, 200, OTHER),
        (
            r#"POST /zones/zone.test/_acme-challenge.a.zone.test/TXT {"answers":[{"answer":["other"],"id":"1","meta":{"up":true}},{"answer":["text"]}]}"#,
            200,
            "{}",
        ),
        (SET, 200, BOTH),
        (SET, 200, BOTH),
        (
            r#"POST /zones/zone.test/_acme-challenge.a.zone.test/TXT {"answers":[{"answer":["other"],"id":"1","meta":{"up":true}}]}"#,
            200,
            "{}",
        ),
        (SET, 200, OTHER),
        (SET, 200, r#"{"answers":[{"answer":["text"]}]}"#),
        (
            "DELETE /zones/zone.test/_acme-challenge.a.zone.test/TXT",
            200,
            "{}",
        ),
        (SET, 404, "{}"),
        (SET, 404, "{}"),
        (NEW, 403, r#"{"message":"no permission"}"#),
        (SET, 404, "{}"),
    ]);
    let talk = talk();
    let mut own = nsone::of(Api::new(&talk, "NS1", &base).unwrap());
    all_well(own.add(NAME, "text"));
    all_well(own.remove(NAME, "text"));
    all_well(own.remove(NAME, "text"));
    let why = own.add(NAME, "text").unwrap_err().text();
    assert_eq!(why, "NS1 answered with status 403: no permission");
    server.join().unwrap();
}
#[test]
fn sakuracloud_changes_only_the_zone_that_it_read() {
    const ITEM: &str = "GET /commonserviceitem/11";
    let has = |hash: &str, records: &str| {
        &*format!(
            "{{\"CommonServiceItem\":{{\"ID\":\"11\",\"SettingsHash\":\"{hash}\",\"Settings\":{{\"DNS\":\
             {{\"More\":1,\"ResourceRecordSets\":[{records}]}}}}}}}}"
        )
        .leak()
    };
    let put = |hash: &str, records: &str| {
        &*format!(
            "PUT /commonserviceitem/11 {{\"CommonServiceItem\":{{\"Settings\":{{\"DNS\":\
             {{\"More\":1,\"ResourceRecordSets\":[{records}]}}}}}},\"OriginalSettingsHash\":\"{hash}\"}}"
        )
        .leak()
    };
    const OURS: &str = r#"{"Name":"_acme-challenge.a","RData":"text","TTL":60,"Type":"TXT"}"#;
    const OTHER: &str = r#"{"Name":"www","RData":"192.0.2.1","Type":"A"}"#;
    let both = &*format!("{OTHER},{OURS}").leak();
    let query = r#"{"Count":100,"Filter":{"Provider.Class":"dns"},"From":0}"#;
    let (base, server) = expect(vec![
        (
            format!("GET /commonserviceitem?{}", escape(query)).leak(),
            200,
            r#"{"From":0,"Count":1,"Total":1,"CommonServiceItems":[{"ID":"11","Status":{"Zone":"zone.test"}}]}"#,
        ),
        (ITEM, 200, has("h1", "")),
        (put("h1", OURS), 409, r#"{"error_msg":"changed"}"#),
        (ITEM, 200, has("h2", OTHER)),
        (put("h2", both), 200, "{}"),
        (ITEM, 200, has("h3", both)),
        (put("h3", OTHER), 200, "{}"),
        (ITEM, 200, has("h4", OTHER)),
        (
            put("h4", both),
            401,
            r#"{"error_code":"unauthorized","error_msg":"No."}"#,
        ),
    ]);
    let talk = talk();
    let mut own = sakuracloud::of(Api::new(&talk, "Sakura Cloud", &base).unwrap());
    all_well(own.add(NAME, "text"));
    all_well(own.remove(NAME, "text"));
    let why = own.add(NAME, "text").unwrap_err().text();
    assert_eq!(why, "Sakura Cloud answered with status 401: No.");
    server.join().unwrap();
}

/// Somebody else read the list of a name ahead of our change, and wrote it behind that, or the
/// other way around. What was there before comes back, once.
#[test]
fn what_others_put_there_comes_back() {
    const GEHIRN: &str = "GET /zones/z/versions/v/records/_acme-challenge.a.zone.test./IN/TXT";
    let has = |texts: &str| &*format!(r#"{{"ttl":30,"records":[{texts}]}}"#).leak();
    let put = |texts: &str| {
        &*format!(
            "PUT /zones/z/versions/v/records/_acme-challenge.a.zone.test./IN/TXT \
             {{\"records\":[{texts}],\"ttl\":30}}"
        )
        .leak()
    };
    let (base, server) = expect(vec![
        (
            "GET /zones",
            200,
            r#"[{"id":"z","name":"zone.test","current_version_id":"v"}]"#,
        ),
        (GEHIRN, 200, has(r#"{"data":"one"},{"data":"two"}"#)),
        (
            put(r#"{"data":"one"},{"data":"two"},{"data":"text"}"#),
            200,
            "{}",
        ),
        (GEHIRN, 200, has(r#"{"data":"text"},{"data":"two"}"#)),
        (
            put(r#"{"data":"text"},{"data":"two"},{"data":"one"}"#),
            200,
            "{}",
        ),
        // It is gone again, so somebody wants that.
        (GEHIRN, 200, has(r#"{"data":"text"},{"data":"two"}"#)),
    ]);
    let talk = talk();
    let mut own = gehirn::of(Api::new(&talk, "Gehirn", &base).unwrap());
    all_well(own.add(NAME, "text"));
    server.join().unwrap();

    const NSONE: &str = "GET /zones/zone.test/_acme-challenge.a.zone.test/TXT";
    let (base, server) = expect(vec![
        ("GET /zones/_acme-challenge.a.zone.test", 404, "{}"),
        ("GET /zones/a.zone.test", 404, "{}"),
        ("GET /zones/zone.test", 200, r#"{"zone":"zone.test"}"#),
        (
            NSONE,
            200,
            r#"{"answers":[{"answer":["one"],"id":"1"},{"answer":["text"]}]}"#,
        ),
        (
            r#"POST /zones/zone.test/_acme-challenge.a.zone.test/TXT {"answers":[{"answer":["one"],"id":"1"}]}"#,
            200,
            "{}",
        ),
        (NSONE, 200, r#"{"answers":[{"answer":["new"],"id":"2"}]}"#),
        (
            r#"POST /zones/zone.test/_acme-challenge.a.zone.test/TXT {"answers":[{"answer":["new"],"id":"2"},{"answer":["one"],"id":"1"}]}"#,
            200,
            "{}",
        ),
        (
            NSONE,
            200,
            r#"{"answers":[{"answer":["new"],"id":"2"},{"answer":["one"],"id":"3"}]}"#,
        ),
    ]);
    let mut own = nsone::of(Api::new(&talk, "NS1", &base).unwrap());
    all_well(own.remove(NAME, "text"));
    server.join().unwrap();
}
/// The name of the challenge can be a zone of its own, whose records have no name below it.
#[test]
fn a_challenge_with_a_zone_of_its_own() {
    let zone = |steps: Vec<Step>, of: for<'a> fn(Api<'a>) -> Box<dyn Provider + 'a>| {
        let (base, server) = expect(steps);
        let talk = talk();
        all_well(of(Api::new(&talk, "X", &base).unwrap()).add(NAME, "text"));
        server.join().unwrap();
    };
    zone(
        vec![
            (
                "GET /zones?name=_acme-challenge.a.zone.test&per_page=1",
                200,
                r#"{"success":true,"result":[{"id":"z1"}]}"#,
            ),
            (
                r#"POST /zones/z1/dns_records {"content":"text","name":"_acme-challenge.a.zone.test","ttl":120,"type":"TXT"}"#,
                200,
                r#"{"success":true,"result":{"id":"r1"}}"#,
            ),
        ],
        |api| Box::new(cloudflare::of(api)),
    );
    zone(
        vec![
            (
                "GET /domains/_acme-challenge.a.zone.test",
                200,
                r#"{"domain":{"name":"_acme-challenge.a.zone.test"}}"#,
            ),
            (
                r#"POST /domains/_acme-challenge.a.zone.test/records {"data":"text","name":"@","ttl":60,"type":"TXT"}"#,
                200,
                "{}",
            ),
        ],
        |api| Box::new(digitalocean::of(api)),
    );
    const SET: &str = "GET /domains/_acme-challenge.a.zone.test/rrsets/@/TXT/";
    zone(
        vec![
            (
                "GET /domains/?owns_qname=_acme-challenge.a.zone.test",
                200,
                r#"[{"name":"_acme-challenge.a.zone.test","minimum_ttl":60}]"#,
            ),
            (SET, 404, "{}"),
            (
                r#"PATCH /domains/_acme-challenge.a.zone.test/rrsets/ [{"records":["\"text\""],"subname":"","ttl":60,"type":"TXT"}]"#,
                200,
                "[]",
            ),
            (SET, 200, r#"{"ttl":60,"records":["\"text\""]}"#),
        ],
        |api| Box::new(desec::of(api)),
    );
    zone(
        vec![
            (
                r#"GET /domains {"domain":"_acme-challenge.a.zone.test"}"#,
                200,
                r#"{"data":[{"id":4,"domain":"_acme-challenge.a.zone.test"}]}"#,
            ),
            (
                r#"POST /domains/4/records {"name":"","target":"text","ttl_sec":300,"type":"TXT"}"#,
                200,
                "{}",
            ),
        ],
        |api| Box::new(linode::of(api)),
    );
    let query = r#"{"Count":100,"Filter":{"Provider.Class":"dns"},"From":0}"#;
    zone(
        vec![
            (
                format!("GET /commonserviceitem?{}", escape(query)).leak(),
                200,
                r#"{"CommonServiceItems":[{"ID":"11","Status":{"Zone":"_acme-challenge.a.zone.test"}}]}"#,
            ),
            (
                "GET /commonserviceitem/11",
                200,
                r#"{"CommonServiceItem":{"SettingsHash":"h","Settings":{}}}"#,
            ),
            (
                r#"PUT /commonserviceitem/11 {"CommonServiceItem":{"Settings":{"DNS":{"ResourceRecordSets":[{"Name":"@","RData":"text","TTL":60,"Type":"TXT"}]}}},"OriginalSettingsHash":"h"}"#,
                200,
                "{}",
            ),
        ],
        |api| Box::new(sakuracloud::of(api)),
    );
}

/// Whatever a provider answers, there is an error or none, and an end.
#[test]
fn damaged_answers() {
    let good = r#"{"success":true,"result":"success","data":[{"id":7,"customer_name":"zone.test","name":"zone.test","domain":"zone.test"}],"name":"zone.test","managedZones":[{"name":"z"}],"rrsets":[{"rrdatas":["x"]}],"records":["a",{"data":"text"}],"domain":{"name":"zone.test"},"answers":[{"answer":["text"]}],"totalPages":2,"pages":3,"Total":300,"CommonServiceItems":[{"ID":"5","Status":{"Zone":"zone.test"}}],"CommonServiceItem":{"SettingsHash":"h","Settings":{"DNS":{"ResourceRecordSets":[{"Name":"_acme-challenge.a","Type":"TXT","RData":"text"}]}}},"id":"1","status":"done","errors":[{"code":1}]}"#;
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
        let all: [Box<dyn Provider + '_>; 13] = [
            Box::new(cloudflare::of(api())),
            Box::new(desec::of(api())),
            Box::new(google::of(api(), "p")),
            Box::new(infomaniak::of(api())),
            Box::new(digitalocean::of(api())),
            Box::new(dnsimple::of(api())),
            Box::new(dnsmadeeasy::of(api())),
            Box::new(gehirn::of(api())),
            Box::new(linode::of(api())),
            Box::new(luadns::of(api())),
            Box::new(nsone::of(api())),
            Box::new(ovh::of(api(), "s", "c")),
            Box::new(sakuracloud::of(api())),
        ];
        for mut own in all {
            let _ = own.add(NAME, "text");
            let _ = own.settle();
            let _ = own.remove(NAME, "text");
        }
    }
}
