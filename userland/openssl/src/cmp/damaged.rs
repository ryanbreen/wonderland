//! Messages of a stranger that are damaged: none ends the client or the server, runs on, or takes
//! much memory.
use super::{
    client,
    guard::{Way, ROOM},
    message::{self as cmp, Kind, Message},
    mock::Mock,
    Talk, TABLES,
};
use crate::args::{Args, Asked, Rest};
use bu_cipher::{
    der::{sequence, value, Der},
    pem,
    private::Private,
};
use bu_damage::run;
use bu_sys::measure;
use bu_tls::x509::View;
use std::{ffi::OsString, fs};

const MEMORY: usize = 1 << 21;

fn files(names: &[&str]) -> Vec<Vec<u8>> {
    crate::damaged::of(include_str!("../../suite/fixtures/cmpfiles.json"), names)
}
/// The server for tests with these options, and with files of the suite behind those that name one.
fn server(name: &str, words: &[&str], paths: &[(&str, &str)]) -> Mock {
    let place = format!("openssl-cmp-{name}-{}", std::process::id());
    let dir = std::env::temp_dir().join(place);
    fs::create_dir(&dir).unwrap();
    let mut args: Vec<OsString> = words.iter().map(OsString::from).collect();
    for (option, file) in paths {
        let path = dir.join(file);
        fs::write(&path, &files(&[file])[0]).unwrap();
        args.extend([option.into(), path.into()]);
    }
    let Ok(Asked::Run(own)) = Args::read("cmp", TABLES, Rest::None, 0, &args) else {
        panic!("the options are wrong");
    };
    let talk = Talk {
        level: 0,
        serves: true,
    };
    let own = Mock::read(&own, talk).ok().unwrap();
    fs::remove_dir_all(&dir).unwrap();
    own
}
const REQUESTS: &[&str] = &[
    "ir.der",
    "conf.der",
    "key-q1.der",
    "kpw-q1.der",
    "kur-q1.der",
    "p10-q1.der",
    "wait-q2.der",
    "rr-q1.der",
    "cas-q1.der",
    "crl-q1.der",
    "root-q1.der",
];
const ANSWERS: &[&str] = &[
    "ip.der",
    "ok.der",
    "key-p1.der",
    "kpw-p1.der",
    "kur-p1.der",
    "p10-p1.der",
    "wait-p1.der",
    "wait-p2.der",
    "rr-p1.der",
    "cas-p1.der",
    "crl-p1.der",
    "root-p1.der",
];

#[test]
fn damaged_messages() {
    let all = files(&[REQUESTS, ANSWERS].concat());
    for raw in &all {
        assert_eq!(&Message::read(raw).unwrap().der(), raw);
    }
    run("messages", 4000, MEMORY, &all, |raw| {
        let Some(own) = Message::read(raw) else {
            return;
        };
        client::refusal(&own);
        client::negative(&own);
        client::awaited(&own, &[0]);
        cmp::wanted(&own.body);
        cmp::read_confirmation(&own.body);
        cmp::read_poll(&own.body);
        cmp::read_infos(&own.body);
        cmp::directory(&own.head.from);
        assert!(Message::read(&own.der()).is_some());
    });
}
#[test]
fn damaged_requests() {
    let words = "-srv_ref 7 -srv_secret pass:abcd -accept_unprotected -unprotected_errors";
    let words: Vec<_> = words.split(' ').collect();
    let paths = [("-rsp_cert", "new.pem"), ("-rsp_key", "new.pem")];
    let mut mock = server("asked", &words, &paths);
    // Without their protection the messages get further, however they are damaged.
    let bare = |raw: Vec<u8>| {
        let mut own = Message::read(&raw).unwrap();
        mock.party.protect(&mut own, Way::Bare).unwrap();
        own.der()
    };
    let all: Vec<_> = files(REQUESTS).into_iter().map(bare).collect();
    let kind = |raw: Option<Vec<u8>>| Message::read(&raw.unwrap()).unwrap().kind;
    assert_eq!(kind(mock.answer_raw(&all[0])), Kind::IR.answer());
    run("requests", 1000, MEMORY, &all, |raw| {
        if let Some(answer) = mock.answer_raw(raw) {
            assert!(Message::read(&answer).is_some());
        }
    });
}
/// A stranger's certificates are not kept, however many come, and those of someone who knows the
/// password have a limit for all of them together.
#[test]
fn certificates_of_strangers() {
    let words = ["-srv_ref", "7", "-srv_secret", "pass:abcd"];
    let mut mock = server("strangers", &words, &[("-rsp_cert", "new.pem")]);
    let first = Message::read(&files(&["ir.der"])[0]).unwrap();
    let certificate = pem::blocks(&files(&["new.pem"])[0]).remove(0).1.unwrap();
    let request = |mock: &Mock, count: u32, right: bool| {
        let mut own = Message::read(&first.der()).unwrap();
        mock.party.protect(&mut own, Way::Password).unwrap();
        // The signature of each is another one, and a large one.
        let mut parts = Der::sequence(&certificate).unwrap();
        let [info, algorithm] = [(); 2].map(|()| parts.element(48).unwrap().0);
        let more = [&[0], &count.to_be_bytes()[..], &[0; 5000]].concat();
        own.extra = vec![sequence(&[info, algorithm, &value(3, &more)])];
        if !right {
            own.protection.as_mut().unwrap()[0] ^= 1;
        }
        own.der()
    };
    let kind = |raw: Option<Vec<u8>>| Message::read(&raw.unwrap()).unwrap().kind;
    let kept = |mock: &Mock| -> usize { mock.party.known.borrow().iter().map(Vec::len).sum() };
    measure::reset();
    for count in 0..2000 {
        let raw = request(&mock, count, false);
        assert_eq!(kind(mock.answer_raw(&raw)), Kind::ERROR);
        assert_eq!(kept(&mock), 0);
    }
    assert!(measure::most() < 1 << 17, "{} bytes", measure::most());
    for count in 0..2000 {
        let raw = request(&mock, count, true);
        assert_eq!(kind(mock.answer_raw(&raw)), Kind::IR.answer());
    }
    assert!((ROOM / 2..=ROOM).contains(&kept(&mock)));
}
/// What a server made for a client, locked and signed.
#[test]
fn damaged_keys() {
    let paths = [
        ("-srv_cert", "srv.pem"),
        ("-srv_key", "srv.pem"),
        ("-srv_trusted", "ca.pem"),
    ];
    let party = server("keys", &["-srv_secret", "pass:abcd"], &paths).party;
    let own = files(&["cl.pem"]);
    let client = pem::blocks(&own[0]);
    let mut client = client.into_iter().filter_map(|(_, own)| own);
    let (certificate, key) = (client.next().unwrap(), client.next().unwrap());
    let key = Private::der(&key).unwrap();
    let open = |raw: &[u8]| client::opened(raw, Some(&key), Some(&certificate), None);
    let inside = |raw: &[u8]| -> Option<Vec<u8>> {
        let key = cmp::responses(&Message::read(raw)?.body)?.1.pop()?.key?;
        Some(bu_cipher::der::Der(&key).read(0xa0)?.to_vec())
    };
    let locked = inside(&files(&["kpw-p1.der"])[0]).unwrap();
    let signed = open(&locked).unwrap();
    let new = files(&["new.pem"]);
    let new = pem::blocks(&new[0]).remove(0).1.unwrap();
    let key = client::signed_key(&signed.0, &[], &party).unwrap();
    assert_eq!(key.public(), View::read(&new).unwrap().info);
    run("locked keys", 200, MEMORY, &[locked], |raw| {
        open(raw);
    });
    // Whatever holds is the same key, as a signature stands behind it.
    run("signed keys", 400, MEMORY, &[signed.0.clone()], |raw| {
        if let Ok(own) = client::signed_key(raw, &[], &party) {
            assert_eq!(own.public(), key.public());
        }
    });
}
