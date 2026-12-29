use super::{
    answer::{copy, Shown},
    configured, object,
    servers::{choose, question, refers, Choice, Refers},
    split, Limited, Stop,
};
use std::{
    io::{self, Read, Write},
    net::TcpStream,
    time::{Duration, Instant},
};

fn ask(object: &str) -> String {
    match choose(object, None) {
        Choice::Ask(server) => server,
        other => format!("{other:?}"),
    }
}

#[test]
fn numbers_go_to_the_registry_that_has_them() {
    for (object, server) in [
        ("8.8.8.8", "whois.arin.net"),
        ("8.8.8.0/24", "whois.arin.net"),
        ("193.0.6.139", "whois.ripe.net"),
        ("1.1.1.1", "whois.apnic.net"),
        ("200.160.2.3", "whois.lacnic.net"),
        ("196.216.2.1", "whois.afrinic.net"),
        // Recovered space, and a /16 of the legacy blocks that another registry has.
        ("45.65.128.1", "whois.lacnic.net"),
        ("150.254.1.1", "whois.ripe.net"),
        ("10.0.0.1", "whois.iana.org"),
        ("193.in-addr.arpa", "whois.ripe.net"),
        ("8.8.8.in-addr.arpa", "whois.arin.net"),
        ("2001:4860:4860::8888", "whois.arin.net"),
        ("2a00::/13", "whois.ripe.net"),
        ("0.0.7.6.0.1.0.0.2.ip6.arpa", "whois.ripe.net"),
        ("as15169", "whois.arin.net"),
        ("AS 3333", "whois.ripe.net"),
        ("as131072", "whois.apnic.net"),
        ("as15169:as-google", "whois.arin.net"),
        ("224.0.0.1", "Unassigned"),
        ("fe80::1", "Unassigned"),
        ("as64512", "Unassigned"),
        ("as4294967295", "Unassigned"),
        ("foo:bar", "Unknown"),
        ("1.2.3.4/33", "Unknown"),
        ("1.2.3.256", "Unknown"),
        ("256.in-addr.arpa", "Under(\"arpa\")"),
        ("asfoo", "Unknown"),
    ] {
        assert_eq!(ask(object), server, "{object}");
    }
    let inside = |object: &str| match choose(object, None) {
        Choice::Inside(kind, address) => format!("{kind} {address}"),
        other => format!("{other:?}"),
    };
    assert_eq!(inside("2002:808:808::1"), "6to4 8.8.8.8");
    assert_eq!(inside("2001:0:c100:1:0:0:3eff:fffe"), "Teredo 193.0.0.1");
}

#[test]
fn names_go_to_their_registry() {
    for (object, server) in [
        ("example.com", "whois.verisign-grs.com"),
        ("com", "whois.iana.org"),
        ("ip6.arpa", "whois.iana.org"),
        ("in-addr.arpa", "whois.iana.org"),
        ("ip6.com", "whois.verisign-grs.com"),
        ("in-addr.net", "whois.verisign-grs.com"),
        ("ip6.org", "Under(\"org\")"),
        ("example.dev", "Usual(\"whois.nic.dev\", \"dev\")"),
        ("example.org", "Under(\"org\")"),
        ("www.example.co.uk", "Under(\"uk\")"),
        ("uk.com", "whois.verisign-grs.com"),
        ("example.uk.com", "whois.centralnic.net"),
        ("www.example.eu.org", "whois.eu.org"),
        ("4.4.e164.arpa", "whois.ripe.net"),
        ("example.xn--p1ai", "Under(\"xn--p1ai\")"),
        ("example.local", "Unknown"),
        (".com", "Unknown"),
        ("", "Unknown"),
        ("wibble", "Unknown"),
        ("foo@example.net", "Unknown"),
        ("jb1-ripe", "whois.ripe.net"),
        ("jb1-ap", "whois.apnic.net"),
        ("as-foo", "whois.ripe.net"),
        ("net-8-8-8-0-1", "whois.arin.net"),
    ] {
        assert_eq!(ask(object), server, "{object}");
    }
    let usual = |object| choose(object, Some("here.example"));
    assert_eq!(usual("foo-bar"), Choice::Ask("here.example".into()));
    assert_eq!(usual("jb1-ripe"), Choice::Ask("whois.ripe.net".into()));
}

#[test]
fn each_server_is_asked_in_its_form() {
    let ask = |server: &str, object: &str, flags: &[&str]| {
        let flags: Vec<String> = flags.iter().map(|flag| flag.to_string()).collect();
        let text = question(server, object, &flags, true, false);
        text.replace(concat!("-V Wl", env!("CARGO_PKG_VERSION")), "-V")
    };
    for (server, object, flags, line) in [
        ("whois.arin.net", "8.8.8.8", &[][..], "n + 8.8.8.8"),
        ("whois.arin.net", "8.8.8.0/24", &[], "r + = 8.8.8.0/24"),
        ("whois.arin.net", "as15169", &[], "a 15169"),
        ("whois.arin.net", "net-8-8-8-0-1", &[], "net-8-8-8-0-1"),
        ("whois.arin.net", "n foo", &[], "n foo"),
        ("whois.arin.net", "8.8.8.8", &["-r"], "-r n + 8.8.8.8"),
        (
            "whois.ripe.net",
            "as3333",
            &["-r", "-T aut-num"],
            "-V -r -T aut-num --charset UTF-8 as3333",
        ),
        ("whois.apnic.net", "1.1.1.1", &[], "-V 1.1.1.1"),
        ("whois.denic.de", "denic.de", &[], "-T dn,ace denic.de"),
        ("whois.denic.de", "foo", &[], "foo"),
        ("whois.denic.de", "denic.de", &["-r"], "-r denic.de"),
        (
            "whois.punktum.dk",
            "punktum.dk",
            &[],
            "--charset=utf-8 --show-handles punktum.dk",
        ),
        ("whois.jprs.jp", "jprs.jp", &[], "jprs.jp/e"),
        ("whois.nic.ad.jp", "as2497", &[], "AS 2497/e"),
        (
            "whois.verisign-grs.com",
            "example.com",
            &[],
            "domain example.com",
        ),
        (
            "whois.verisign-grs.com",
            "www.example.com",
            &[],
            "www.example.com",
        ),
        ("whois.nic.dev", "example.dev", &[], "example.dev"),
    ] {
        assert_eq!(ask(server, object, flags), line);
    }
    let japanese = question("whois.jprs.jp", "jprs.jp", &[], true, true);
    assert_eq!(japanese, "jprs.jp");
    let named = question("whois.verisign-grs.com", "example.com", &[], false, false);
    assert_eq!(named, "example.com");
}

#[test]
fn an_object_is_its_words() {
    let join = |words: &[&str], utf8| {
        let words: Vec<_> = words.iter().map(|word| word.as_bytes().to_vec()).collect();
        object(&words, utf8)
    };
    assert_eq!(join(&["Foo", "BAR."], true), "Foo bar");
    assert_eq!(join(&["Example.COM.. "], true), "example.com");
    assert_eq!(join(&["MÜNCHEN.de"], true), "xn--mnchen-3ya.de");
    assert_eq!(join(&["münchen.de"], false), "münchen.de");
}

#[test]
fn a_configuration_names_servers() {
    let find = |text: &str, object| match configured(text.as_bytes(), object) {
        Ok(server) => server.unwrap_or_else(|| "none".into()),
        Err(Stop::Say(text, status)) => format!("{text} {status}"),
        Err(Stop::Output(_)) => unreachable!(),
    };
    let text = "# mine\n\n\\.zz$  zz.example\n^as645(1[2-9]|2[0-9])$\tas.example:4343\n";
    assert_eq!(find(text, "foo.zz"), "zz.example");
    assert_eq!(find(text, "as64512"), "as.example:4343");
    assert_eq!(find(text, "foo.com"), "none");
    assert_eq!(find("\\.com$", "x"), "Cannot parse this line: \\.com$ 2");
    let open = find("(\\.com$ foo", "x");
    assert_eq!(
        open,
        "Invalid regular expression '(\\.com$': Unmatched ( or \\( 2"
    );
    assert_eq!(split("a.example:43"), ("a.example", Some("43")));
    assert_eq!(split("[::1]:43"), ("::1", Some("43")));
    assert_eq!(split("::1"), ("::1", None));
}

fn answer(input: &[u8], refers: Refers, hide: bool, utf8: bool) -> (Vec<u8>, Option<String>) {
    let shown = Shown {
        hide,
        utf8,
        japanese: true,
        terminal: false,
    };
    let mut out = Vec::new();
    let found = copy(input, &shown, refers, &mut out).unwrap().unwrap();
    (out, found)
}

#[test]
fn lines_are_text_of_the_terminal() {
    let show = |input: &[u8], utf8| answer(input, Refers::No, false, utf8).0;
    assert_eq!(show(b"a\r\n\r\nb", true), b"a\n\nb\n");
    assert_eq!(show(b"dom\xednio \xc3\n", true), "domínio Ã\n".as_bytes());
    assert_eq!(show("domínio\n".as_bytes(), true), "domínio\n".as_bytes());
    assert_eq!(show(b"dom\xednio\n", false), b"dom\xednio\n");
    assert_eq!(show(b"\x1b$B$\"\x1b(B!\n", true), "あ!\n".as_bytes());
}

#[test]
fn an_answer_does_not_command_the_terminal() {
    let show = |input: &[u8], utf8| {
        let shown = Shown {
            hide: false,
            utf8,
            japanese: false,
            terminal: true,
        };
        let mut out = Vec::new();
        copy(input, &shown, Refers::No, &mut out).unwrap().unwrap();
        out
    };
    let text = "a\tb \x1b[2J \u{9b}31m \x7f é\n";
    let want = "a\tb ^[[2J M-^[31m ^? é\n";
    assert_eq!(show(text.as_bytes(), true), want.as_bytes());
    assert_eq!(show(text.as_bytes(), false), want.as_bytes());
    // One byte of ISO 8859-1, which some terminals obey too.
    assert_eq!(show(b"\x9b31m \xe9\n", true), "M-^[31m é\n".as_bytes());
    assert_eq!(show(b"\x9b31m \xe9\n", false), b"M-^[31m \xe9\n");
}

#[test]
fn a_server_has_one_limit_for_its_whole_answer() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut server, _) = listener.accept().unwrap();
    // Until the client has gone.
    let worker = std::thread::spawn(move || {
        while server.write_all(b"a\n").is_ok() {
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let end = Instant::now() + Duration::from_millis(200);
    let why = Limited(stream, end).read_to_end(&mut Vec::new());
    let late = [io::ErrorKind::TimedOut, io::ErrorKind::WouldBlock];
    assert!(late.contains(&why.unwrap_err().kind()));
    worker.join().unwrap();
}

#[test]
fn answers_name_other_servers() {
    let find = |input: &str, refers| answer(input.as_bytes(), refers, false, true).1;
    let some = |name: &str| Some(name.to_string());
    let text = "   Domain Name: A.COM\r\n   Registrar WHOIS Server: a.example\r\n";
    assert_eq!(find(text, Refers::Registrar), some("a.example"));
    assert_eq!(
        find("   Registrar WHOIS Server: \n", Refers::Registrar),
        some("")
    );
    assert_eq!(find("Whois Server: a.example\n", Refers::Registrar), None);
    let text = "   Registrar WHOIS Server: https://a.example\n";
    assert_eq!(find(text, Refers::Registrar), None);
    let text = "ReferralServer: whois://a.example\nReferralServer:  rwhois://b.example:4321/x\n";
    assert_eq!(find(text, Refers::Registry), some("b.example:4321"));
    assert_eq!(
        find("ReferralServer: https://a.example\n", Refers::Registry),
        None
    );
    assert_eq!(
        find("% x\nrefer:   a.example\n", Refers::Iana),
        some("a.example")
    );
    assert_eq!(find("whois:   a.example\n", Refers::Iana), None);
    assert_eq!(
        find("domain: UK\nwhois:   a.example\n", Refers::Top),
        some("a.example")
    );
    assert_eq!(find("domain: ZZ\nwhois:\n", Refers::Top), None);
    assert_eq!(refers("whois.arin.net", "8.8.8.8", false), Refers::Registry);
    assert_eq!(refers("whois.verisign-grs.com", "a.com", false), Refers::No);
    assert_eq!(refers("whois.iana.org", "nl", false), Refers::Perhaps);
    let text = "Domain Name: a.me\r\nRegistrar WHOIS Server: a.example\r\n";
    assert_eq!(find(text, Refers::Registrar), some("a.example"));
    for (server, object, chosen, want) in [
        ("whois.nic.me", "a.me", true, Refers::Registrar),
        ("whois.nic.me", "a.me", false, Refers::No),
        ("whois.nixiregistry.in", "a.co.in", true, Refers::Registrar),
        ("ccwhois.verisign-grs.com", "a.cc", true, Refers::Registrar),
        ("whois.ripe.net", "a.me", true, Refers::No),
        ("whois.iana.org", "me", true, Refers::Perhaps),
        ("whois.nic.dev", "a.dev", true, Refers::No),
    ] {
        assert_eq!(refers(server, object, chosen), want, "{server} {object}");
    }
}

#[test]
fn notices_can_be_left_out() {
    let hide = |input: &str| answer(input.as_bytes(), Refers::No, true, true).0;
    let last = "a\nTERMS OF USE: You are not authorized to access or query\nb\n\nc\n";
    assert_eq!(hide(last), b"a\n");
    let one = "a\nAccess to CCTLD WHOIS information is provided to assist\nb\n\nc\n";
    assert_eq!(hide(one), b"a\n\nc\n");
    assert_eq!(hide("NOTICE: hello\nb\n"), b"NOTICE: hello\nb\n");
}
