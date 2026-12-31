use super::*;

/// Settings with these servers in a file that is included.
fn nginx(servers: &str) -> Nginx {
    let (main, site) = (PathBuf::from("/x/nginx.conf"), PathBuf::from("/x/site"));
    let mut own = Nginx {
        main: main.clone(),
        texts: Texts::default(),
        port: 80,
        tls: 443,
        options: "/x/options".into(),
        http: Http::default(),
    };
    let text = "http {\n    include site;\n}\n";
    own.texts.write(&main, text.into());
    own.texts.write(&site, servers.into());
    own.read().unwrap();
    own
}
fn site(own: &Nginx) -> String {
    String::from_utf8(own.texts.text(Path::new("/x/site")).to_vec()).unwrap()
}
fn files() -> Files {
    Files {
        key: "/c/key".into(),
        chain: "/c/chain".into(),
        whole: "/c/whole".into(),
    }
}
/// The places of the servers that a name gets to at port 80, by their order.
fn found(own: &Nginx, name: &str) -> Vec<usize> {
    let keys = own.answering(name, |own| own.port == 80).0;
    let place = |key: &Key| own.http.servers.iter().position(|own| own.key() == *key);
    keys.iter().filter_map(place).collect()
}

#[test]
fn the_best_name_wins() {
    let own = nginx(
        "server { server_name ~^w; }\nserver { listen 80; server_name www.*; }\n\
         server { listen *:80; server_name *.a.test; }\nserver { server_name .b.a.test; }\n\
         server { server_name WWW.a.test; }\nserver { listen 127.0.0.1:80; server_name *.test; }\n\
         server { listen 8080; server_name c.a.test; }\n",
    );
    // At all addresses, and at the one that has a server for itself.
    assert_eq!(found(&own, "www.a.test"), [5, 4]);
    assert_eq!(found(&own, "x.a.test"), [5, 2]);
    assert_eq!(found(&own, "x.b.a.test"), [5, 3]);
    assert_eq!(found(&own, "b.a.test"), [5, 3]);
    assert_eq!(found(&own, "www.example"), [1]);
    assert_eq!(found(&own, "w.example"), [0]);
    assert!(found(&own, "a.example").is_empty());
}

#[test]
fn a_certificate_and_a_redirect() {
    let text =
        "server {\n  listen 80; # note\n  listen [::]:80;\n  server_name a.test;\n  root /r;\n}\n";
    let mut own = nginx(text);
    let names = ["a.test".to_string()];
    let placed = own.deploy("a.test", &files()).unwrap();
    assert_eq!(placed, [PathBuf::from("/x/site")]);
    own.enhance(&names, Extra::Redirect, &files()).unwrap();
    let want = "server {\n  server_name a.test;\n  root /r;\n  listen 443 ssl; # managed by Certbot\n  \
                listen [::]:443 ssl; # managed by Certbot\n  \
                ssl_certificate /c/whole; # managed by Certbot\n  \
                ssl_certificate_key /c/key; # managed by Certbot\n  \
                include /x/options; # managed by Certbot\n}\nserver {\n    if ($host = a.test) {\n        \
                return 301 https://$host$request_uri;\n    } # managed by Certbot\n    listen 80;\n    \
                listen [::]:80;\n    server_name a.test;\n    return 404; # managed by Certbot\n}\n";
    assert_eq!(site(&own), want);
    // Once more changes nothing.
    own.deploy("a.test", &files()).unwrap();
    own.enhance(&names, Extra::Redirect, &files()).unwrap();
    assert_eq!(site(&own), want);
}

#[test]
fn other_names_of_a_server_stay_as_they_are() {
    let mut own = nginx("server { listen 80; server_name a.test b.test; root /r; }\n");
    own.deploy("a.test", &files()).unwrap();
    own.enhance(&["a.test".into()], Extra::Redirect, &files())
        .unwrap();
    let plain = &own.http.servers[1];
    assert!(plain.listens().iter().all(Listen::plain));
    assert!(plain.all("root").next().is_some() && plain.all("ssl_certificate").next().is_none());
    assert!(own.sends(plain, "a.test") && !own.sends(plain, "b.test"));
}

#[test]
fn an_answer_is_in_each_server_of_the_name() {
    let mut own = nginx("server { server_name a.test; return 301 https://x; }\n");
    let wanted = |name| Wanted {
        kind: crate::answer::Kind::Http,
        name: String::from(name),
        token: "tok".into(),
        text: "tok.print".into(),
    };
    own.answer(&[wanted("a.test"), wanted("b.test")]).unwrap();
    let own = site(&own);
    let first = own.find("rewrite ^(/.well-known/acme-challenge/.*) $1 break;");
    assert!(first < own.find("return 301"), "{own}");
    assert!(
        own.contains("location = /.well-known/acme-challenge/tok {"),
        "{own}"
    );
}

#[test]
fn damaged_settings() {
    let good = "server {\n listen 80 default_server;\n server_name a.test *.b.test ~^c;\n if ($x) { return 1; }\n}\n\
                server { listen [::1]:443 ssl; server_name \"a.test\"; ssl_certificate x; ssl_certificate y; }\n";
    bu_damage::run("nginx-servers", 5_000, 16 << 20, &[good.into()], |text| {
        let mut own = nginx("");
        own.texts.write(Path::new("/x/site"), text.to_vec());
        if own.read().is_err() {
            return;
        }
        let names = own.names().unwrap();
        if own.deploy("a.test", &files()).is_ok() {
            let _ = own.enhance(&["a.test".into()], Extra::Redirect, &files());
            // What comes of it is still a file of settings.
            assert!(names.len() < 100 && words::read(own.texts.text(Path::new("/x/site"))).is_ok());
        }
    });
}
