use super::*;

/// Settings with these sites in a file of their own, and with all modules loaded.
fn apache(sites: &str) -> Apache {
    let files = [
        PathBuf::from("/x/main.conf"),
        PathBuf::from("/x/sites/a.conf"),
    ];
    let modules = ["ssl_module", "rewrite_module", "headers_module"];
    let mut own = Apache {
        root: "/x".into(),
        texts: Texts::default(),
        port: 80,
        tls: 443,
        options: "/x/options".into(),
        answers: "/w/http_challenges".into(),
        sites: None,
        suffix: "-le-ssl.conf".into(),
        links_modules: true,
        links_sites: true,
        files: files.to_vec(),
        modules: modules.map(String::from).into(),
        defined: BTreeMap::new(),
        hosts: Vec::new(),
        listens: BTreeSet::new(),
        includes: Vec::new(),
        rule: None,
        engine: false,
        passes: BTreeSet::new(),
    };
    let main = "Listen 80\n<IfModule ssl_module>\nListen 443\n</IfModule>\nInclude sites/*.conf\n";
    own.texts.write(&files[0], main.into());
    own.texts.write(&files[1], sites.into());
    own.read().unwrap();
    own
}
fn text(own: &Apache, path: &str) -> String {
    String::from_utf8(own.texts.text(Path::new(path)).to_vec()).unwrap()
}
fn files() -> Files {
    Files {
        key: "/c/key".into(),
        chain: "/c/chain".into(),
        whole: "/c/whole".into(),
    }
}

#[test]
fn the_first_host_with_the_name_wins() {
    let own = apache(
        "Define N c.test\n<VirtualHost *:80>\nServerName http://A.test:80\n</VirtualHost>\n\
         <VirtualHost *:80>\nServerAlias a.test *.b.test\n</VirtualHost>\n\
         <IfModule !mod_ssl.c>\n<VirtualHost *:80>\nServerName ${N}\n</VirtualHost>\n</IfModule>\n\
         <VirtualHost 1.2.3.4:80 *:80>\nServerName ${N}\n</VirtualHost>\n",
    );
    let found = |name: &str| {
        let keys = own.answering(name, |own| own.on(80));
        let place = |key: &Key| own.hosts.iter().position(|own| own.key() == *key);
        keys.iter().filter_map(place).collect::<Vec<_>>()
    };
    assert_eq!(found("a.test"), [0]);
    assert_eq!(found("x.b.test"), [1]);
    assert_eq!(found("c.test"), [2]);
    assert!(found("b.test").is_empty());
}

#[test]
fn a_certificate_and_a_redirect() {
    let host =
        "<VirtualHost *:80>\n  ServerName a.test\n  ServerAlias *.a.test\n  RewriteEngine on\n  \
                RewriteCond %{HTTPS} off\n  RewriteRule ^ https://a.test/ [R]\n  \
                DocumentRoot /r\n</VirtualHost>\n";
    let mut own = apache(host);
    let names = ["a.test".to_string()];
    let new = "/x/sites/a-le-ssl.conf";
    for name in ["a.test", "www.a.test"] {
        assert_eq!(own.deploy(name, &files()).unwrap(), [PathBuf::from(new)]);
    }
    let want = "<IfModule mod_ssl.c>\n<VirtualHost *:443>\n  ServerName a.test\n  ServerAlias *.a.test\n  RewriteEngine on\n  \
                DocumentRoot /r\nSSLCertificateFile /c/whole\nSSLCertificateKeyFile /c/key\n\
                Include /x/options\n</VirtualHost>\n</IfModule>\n";
    assert_eq!(text(&own, new), want);
    own.enhance(&names, Extra::Redirect, &files()).unwrap();
    let plain = text(&own, "/x/sites/a.conf");
    let end = "  DocumentRoot /r\nRewriteCond %{SERVER_NAME} =a.test\n\
               RewriteRule ^ https://%{SERVER_NAME}%{REQUEST_URI} [END,NE,R=permanent]\n</VirtualHost>\n";
    assert!(plain.ends_with(end), "{plain}");
    own.enhance(&names, Extra::Redirect, &files()).unwrap();
    assert_eq!(text(&own, "/x/sites/a.conf"), plain);
}

/// Rules that were off stay off, with ours in their place, and ours count.
#[test]
fn rules_that_are_off_do_not_wake() {
    let host = "<VirtualHost *:80>\nServerName a.test\nServerAlias b.test\nRewriteEngine off\n\
                RewriteCond %{SERVER_NAME} =a.test\nRewriteRule ^ /old\n</VirtualHost>\n";
    let ours = |name: &str| format!("RewriteCond %{{SERVER_NAME}} ={name}\n{REDIRECT}\n");
    let (head, rest) = host.split_once('\n').unwrap();
    let rest = rest.strip_suffix("</VirtualHost>\n").unwrap();
    let mut own = apache(host);
    let mut before = format!("{}{STOP}\n", ours("a.test"));
    for (name, more) in [("a.test", ""), ("a.test", ""), ("b.test", &*ours("b.test"))] {
        own.enhance(&[name.into()], Extra::Redirect, &files())
            .unwrap();
        before = format!("{more}{before}");
        assert_eq!(
            text(&own, "/x/sites/a.conf"),
            format!("{head}\n{before}{rest}RewriteEngine on\n</VirtualHost>\n")
        );
    }

    // The same for as long as a challenge takes, also where there is no virtual host.
    let wanted = Wanted::new(crate::answer::Kind::Http, "a.test", "t", "text");
    let place = |text: &str, word: &str| text.find(word).unwrap_or_else(|| panic!("{text}"));
    for (sites, path) in [
        (host, "/x/sites/a.conf"),
        ("RewriteRule ^ /old\n", "/x/sites/a.conf"),
    ] {
        let mut own = apache(sites);
        own.answer(std::slice::from_ref(&wanted)).unwrap();
        let new = text(&own, path);
        assert!(place(&new, "[END]") < place(&new, STOP), "{new}");
        assert!(place(&new, STOP) < place(&new, "/old"), "{new}");
    }
}

/// What a real Apache does with the rules of a virtual host that does not say whether they run: it
/// has the engine from outside, and the rules from there if it asks for them.
#[test]
fn the_engine_outside_counts_for_a_silent_host() {
    let host = |own: &str| format!("<VirtualHost *:80>\nServerName a.test\n{own}</VirtualHost>\n");
    let rule = "RewriteRule ^ /old\n";
    let own = |text: &str| format!("{text}{rule}");
    let outside = format!("RewriteOptions InheritDown\n{rule}");
    for (sites, sleeps) in [
        (format!("RewriteEngine on\n{}", host(rule)), false),
        (format!("{}RewriteEngine on\n", host(rule)), false),
        (
            format!("RewriteEngine on\n{}RewriteEngine off\n", host(rule)),
            true,
        ),
        (host(rule), true),
        (
            format!("RewriteEngine off\n{}", host(&own("RewriteEngine on\n"))),
            false,
        ),
        (
            format!("RewriteEngine on\n{}", host(&own("RewriteEngine off\n"))),
            true,
        ),
        // The rules from outside would wake as well.
        (format!("{rule}{}", host("RewriteOptions Inherit\n")), true),
        (format!("{outside}{}", host("")), true),
        (
            format!("{outside}{}", host("RewriteOptions IgnoreInherit\n")),
            false,
        ),
        (format!("{rule}{}", host("")), false),
    ] {
        let mut own = apache(&sites);
        let runs = own.rewrites(&own.hosts[0]);
        assert_eq!(own.sleeps(&own.hosts[0]), Ok(sleeps), "{sites}");
        own.enhance(&["a.test".into()], Extra::Redirect, &files())
            .unwrap();
        let new = text(&own, "/x/sites/a.conf");
        assert_eq!(new.contains(STOP), sleeps, "{new}");
        let count = |text: &str| text.matches("RewriteEngine on").count();
        assert_eq!(count(&new), count(&sites) + usize::from(!runs), "{new}");
    }
    // Nothing in the virtual host is ahead of these.
    let sites = format!("{rule}{}", host("RewriteOptions InheritBefore\n"));
    let why = apache(&sites).enhance(&["a.test".into()], Extra::Redirect, &files());
    assert!(why.unwrap_err().contains("InheritBefore"));
}

/// The new file of a site is for those who may read the old one.
#[test]
fn a_new_site_is_made_out_of_the_old_one() {
    use crate::saved::New;
    let mut own = apache("<VirtualHost *:80>\nServerName a.test\n</VirtualHost>\n");
    own.deploy("a.test", &files()).unwrap();
    let changes = own.texts.changes();
    let new = &changes[Path::new("/x/sites/a-le-ssl.conf")];
    let old = Path::new("/x/sites/a.conf");
    assert!(
        matches!(new, New::Made(_, from) if *from == [old]),
        "{new:?}"
    );
}

#[test]
fn damaged_settings() {
    let good = "<VirtualHost *:80>\nServerName a.test\nServerAlias *.b.test \\\n c\nRewriteCond a b\n\
                RewriteRule ^ https://x\n</VirtualHost>\n<IfModule mod_ssl.c>\n<VirtualHost [::1]:443>\n\
                ServerName a.test\nSSLEngine on\nSSLCertificateFile x\n</VirtualHost>\n</IfModule>\n";
    bu_damage::run("apache-sites", 5_000, 16 << 20, &[good.into()], |sites| {
        let mut own = apache("");
        let path = Path::new("/x/sites/a.conf");
        own.texts.write(path, sites.to_vec());
        if own.read().is_err() || own.deploy("a.test", &files()).is_err() {
            return;
        }
        let _ = own.enhance(&["a.test".into()], Extra::Redirect, &files());
        assert!(words::read(own.texts.text(path)).is_ok());
    });
}
