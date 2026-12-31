use super::*;

fn tables(ways: &str, people: &str, senders: &str) -> Tables {
    let table = |text: &str| Ok(Table::new(text.into()));
    Tables {
        ways: table(ways),
        people: table(people),
        hosts: vec![b"Virt.example".to_vec(), b"all.example".to_vec()],
        senders: table(senders),
        domains: vec![b"gen.example".to_vec(), b"all.example".to_vec()],
        ports: BTreeMap::from([(b"relay".to_vec(), b"587".to_vec())]),
    }
}
fn text(found: Result<Option<Vec<u8>>, Reply>) -> String {
    match found {
        Ok(found) => found.map_or("-".into(), |found| String::from_utf8(found).unwrap()),
        Err(reply) => reply.to_string(),
    }
}

/// What the original answers for the same table.
#[test]
fn whom_an_address_stands_for() {
    let tables = tables(
        "",
        "# people\n\
        info@virt.example\tfoo-info\n\
        Bill@Virt.example ann\n\
        chain@virt.example\tinfo@virt.example\n\
        loop@virt.example\tpool@virt.example\npool@virt.example\tloop@virt.example\n\
        old+*@virt.example\tnew+%2@far.example\n\
        gen++@virt.example\t%2@far.example\ngen@virt.example\tann\n\
        two@virt.example\tann, bob\n\
        prog@virt.example\t|/bin/true\n\
        file@virt.example\t/tmp/x\n\
        pct@virt.example\ta%%b%9@far.example\n\
        no@virt.example\terror:nouser 550 No such user here\n\
        +*@all.example\t%1%3@far.example\nX++@all.example\tZ%3@far.example\n@all.example\t%1%3-%2@far.example\n\
        @own.example\t%1@other.example\n\
        @else.example\tann\n",
        "",
    );
    let own = |name: &[u8]| name.eq_ignore_ascii_case(b"own.example");
    for (address, expected) in [
        ("info@virt.example", "foo-info"),
        ("INFO@VIRT.EXAMPLE", "foo-info"),
        ("\"info\"@virt.example", "foo-info"),
        ("\"in fo\"@virt.example", "-"),
        ("bill@virt.example", "ann"),
        ("bill+x@virt.example", "ann"),
        ("chain@virt.example", "foo-info"),
        ("loop@virt.example", "554 5.3.5 virtusertable leads loop@virt.example in a circle"),
        ("old+a@virt.example", "new+a@far.example"),
        ("old+@virt.example", "new+@far.example"),
        ("old@virt.example", "-"),
        ("gen+a@virt.example", "a@far.example"),
        ("gen+@virt.example", "ann"),
        ("two@virt.example", "553 5.1.3 virtusertable has a wrong address for two@virt.example"),
        ("prog@virt.example", "550 5.7.1 Cannot mail directly to programs"),
        ("file@virt.example", "550 5.7.1 Cannot mail directly to files"),
        ("pct@virt.example", "a%b@far.example"),
        ("no@virt.example", "550 5.0.0 No such user here"),
        ("y+d@all.example", "y+d@far.example"),
        ("y+@all.example", "y+@far.example"),
        ("y@all.example", "y-@far.example"),
        ("X+q@all.example", "Z+q@far.example"),
        ("X+@all.example", "X+@far.example"),
        ("\"a@b\"@all.example", "\"a@b\"-@far.example"),
        ("zed@own.example", "zed@other.example"),
        ("x@sub.virt.example", "-"),
        ("x@else.example", "-"),
        ("info", "-"),
    ] {
        assert_eq!(text(tables.person(address.as_bytes(), own)), expected, "{address}");
    }
}

#[test]
fn the_way_of_a_domain() {
    let tables = tables(
        "mt.example\tesmtp:[192.0.2.3]\n\
        .mt.example\tesmtp:%1.far.example\n\
        Two.Example\trelay:[IPv6:2001:db8::1]:far.example\n\
        loc.example\tlocal:ann\nloch.example\tlocal:\n\
        err.example\terror:5.7.0:550 not that way\n\
        unk.example\tuucp:there\nbad.example\tsmtp:a b\nnone.example\tfar.example\n\
        .\tsmtp:rest.example\n",
        "",
        "",
    );
    let way = |address: &str| match tables.way(address.as_bytes()) {
        Ok(None) => "-".into(),
        Ok(Some(Way::Here(name))) => format!("here {}", shown(&name)),
        Ok(Some(Way::There(there))) => {
            let hosts = there.hosts.iter().map(|(host, records)| format!(" {}{}", shown(host), if *records { "" } else { "!" }));
            format!("{}{}{}", shown(&there.mailer), hosts.collect::<String>(), there.port.map_or(String::new(), |port| format!(" {}", shown(&port))))
        }
        Err(reply) => reply.to_string(),
    };
    for (address, expected) in [
        ("a@MT.example", "esmtp 192.0.2.3!"),
        ("a@x.y.mt.example", "esmtp x.y.far.example"),
        ("a@two.example", "relay 2001:db8::1! far.example 587"),
        ("bob@loc.example", "here ann"),
        ("bob@loch.example", "here bob"),
        ("a@err.example", "550 5.7.0 not that way"),
        ("a@unk.example", "451 4.3.5 mailertable: the mailer uucp is not here for unk.example"),
        ("a@bad.example", "451 4.3.5 mailertable: a wrong host for bad.example"),
        ("a@none.example", "-"),
        ("a@far.example", "smtp rest.example"),
        ("a@[192.0.2.1]", "-"),
        ("ann", "-"),
    ] {
        assert_eq!(way(address), expected, "{address}");
    }
}

#[test]
fn what_senders_are_called() {
    let tables = tables(
        "",
        "",
        "ann\tAnn.Example@big.example\n\
        bob@gen.example\tbob.builder@big.example\nbob\twrong@big.example\n\
        @all.example\t%1@big.example\n\
        old+*@gen.example\tnew+%1@big.example\n\
        plain@gen.example\tplainname\n\
        team+x@gen.example\texact@big.example\n\
        @none.example\tnever@big.example\n",
    );
    for (address, expected) in [
        ("ann", "Ann.Example@big.example"),
        ("bob", "wrong@big.example"),
        ("ann@gen.example", "Ann.Example@big.example"),
        ("BOB@GEN.EXAMPLE", "bob.builder@big.example"),
        ("bob+z@gen.example", "bob.builder@big.example"),
        ("zed+d@all.example", "zed+d@big.example"),
        ("old+a@gen.example", "new+a@big.example"),
        ("old@gen.example", "-"),
        ("plain@gen.example", "plainname@here"),
        ("team+x@gen.example", "exact@big.example"),
        ("team@gen.example", "-"),
        ("x@none.example", "-"),
        ("ann@far.example", "-"),
    ] {
        assert_eq!(text(tables.sender(address.as_bytes(), b"here")), expected, "{address}");
    }
    let mail = b"From: Bob B (the bob) <bob@gen.example>\nSender: bob@gen.example (note, bob@gen.example)\n\
        Reply-To: \"B, <b>\" <bob@gen.example>, ann,\n  zed@all.example\nTo: bob@gen.example\nX-From: bob@gen.example\n\n";
    let mut mail = crate::message::parse(&mut &mail[..], Vec::new(), false, true).unwrap();
    mail.rename(&tables, b"here").unwrap();
    let lines: Vec<_> = mail.headers.iter().map(|line| String::from_utf8_lossy(line)).collect();
    assert_eq!(
        lines,
        [
            "From: Bob B (the bob) <bob.builder@big.example>",
            "Sender: bob.builder@big.example (note, bob@gen.example)",
            "Reply-To: \"B, <b>\" <bob.builder@big.example>, Ann.Example@big.example,\r\n  zed@big.example",
            "To: bob@gen.example",
            "X-From: bob@gen.example",
        ]
    );
}

#[test]
fn the_answer_of_an_error_line() {
    for (value, expected) in [
        ("error:nouser 550 No such user here", "550 5.0.0 No such user here"),
        ("error:5.7.0:550 Address invalid", "550 5.7.0 Address invalid"),
        ("ERROR:5.7.1:550 5.7.9 own status", "550 5.7.9 own status"),
        ("error:tempfail 451 later please", "451 4.0.0 later please"),
        ("error:tempfail later", "451 4.0.0 later"),
        ("error:nohost Nothing known", "550 5.0.0 Nothing known"),
        ("error:550 plain words", "550 5.0.0 plain words"),
        ("error:whatever here", "553 5.3.0 here"),
        ("error:", "553 5.3.0 refused"),
    ] {
        assert_eq!(refusal(value.as_bytes()).unwrap().to_string(), expected, "{value}");
    }
    assert_eq!(refusal(b"errors"), None);
    assert_eq!(refusal("erro\u{e9}:x".as_bytes()), None);
}

/// A table answers the same before and after its lines are put in order.
#[test]
fn a_search_finds_what_the_order_does() {
    let mut seed = 7_u32;
    let mut some = |most: u32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) % most
    };
    let mut hits = 0;
    for _ in 0..3000 {
        let text = |some: &mut dyn FnMut(u32) -> u32, most: u32, from: &[u8]| -> Vec<u8> {
            (0..some(most)).map(|_| from[some(from.len() as u32) as usize]).collect()
        };
        let table = text(&mut some, 60, b"abAB@#. \t\n\n\n\r");
        let keys: Vec<_> = (0..4).map(|_| text(&mut some, 4, b"abAB@#. ")).collect();
        let (new, old) = (Table::new(table.clone()), Table::new(table));
        old.looks.set(LOOKS);
        let found = new.first(&keys);
        assert_eq!(found, old.first(&keys), "{:?} {keys:?}", String::from_utf8_lossy(&new.text));
        hits += u32::from(found.is_some());
    }
    assert!(hits > 500, "{hits}");
}

/// A table that cannot be read keeps the mail that it is about, and no other.
#[test]
fn a_table_that_cannot_be_read() {
    let mut set = Settings::default();
    set.names.names.push(b"own.example".to_vec());
    set.tables[1] = Some(Source::File("/no/such/file".into(), false));
    set.tables[0] = Some(Source::Other("ldap".into()));
    let tables = Tables::read(&set);
    let own = |name: &[u8]| name == b"own.example";
    assert!(tables.person(b"a@own.example", own).unwrap_err().later());
    assert_eq!(tables.person(b"a@far.example", own), Ok(None));
    assert!(tables.way(b"a@far.example").unwrap_err().later());
    set.tables[1] = Some(Source::File("/no/such/file".into(), true));
    assert_eq!(Tables::read(&set).person(b"a@own.example", own), Ok(None));
}
