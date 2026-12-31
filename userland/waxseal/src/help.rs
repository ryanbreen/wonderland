//! What --help says.
use crate::options::{Take, SPECS};
use std::fmt::Write;

pub fn usage() -> String {
    format!(
        "usage: {} [SUBCOMMAND] [options] [-d DOMAIN] [-d DOMAIN] ...",
        crate::called()
    )
}

/// The subcommands, with the groups of options that matter for each.
const ABOUT: &[(&str, &str, &[&str])] = &[
    (
        "certonly",
        "get a certificate, or renew the one with the same names",
        &[
            "certificate",
            "renewal",
            "plugins",
            "dns",
            "hooks",
            "account",
            "server",
            "paths",
        ],
    ),
    (
        "run",
        "get a certificate and install it in a web server, which is what happens without a \
         subcommand",
        &[
            "install",
            "certificate",
            "renewal",
            "plugins",
            "dns",
            "hooks",
            "account",
            "server",
            "paths",
        ],
    ),
    (
        "install",
        "install a certificate that is there in a web server (--cert-name)",
        &["install", "paths"],
    ),
    (
        "enhance",
        "add --redirect, --hsts, --uir, or --staple-ocsp to a site (--cert-name)",
        &["install"],
    ),
    (
        "rollback",
        "take the last changes to the settings of web servers back",
        &["install"],
    ),
    (
        "renew",
        "renew every certificate that is due",
        &["renewal", "hooks", "plugins", "dns", "server"],
    ),
    ("certificates", "list the certificates", &["paths"]),
    ("delete", "delete a certificate (--cert-name)", &["paths"]),
    (
        "revoke",
        "end a certificate before its time (--cert-name or --cert-path)",
        &["revoke", "server"],
    ),
    (
        "reconfigure",
        "change the settings that a certificate is renewed with (--cert-name)",
        &["plugins", "dns", "hooks", "renewal"],
    ),
    (
        "register",
        "make an account with the authority",
        &["account", "server"],
    ),
    (
        "update_account",
        "change the address that the authority has",
        &["account", "server"],
    ),
    (
        "show_account",
        "show what the authority has",
        &["account", "server"],
    ),
    ("unregister", "end the account", &["account", "server"]),
    (
        "plugins",
        "list what can answer the challenges and install certificates",
        &["plugins", "dns", "install"],
    ),
];
const GROUPS: &[(&str, &str)] = &[
    ("general", "General options"),
    ("certificate", "What to ask for"),
    ("renewal", "When to renew"),
    ("plugins", "How to answer the challenges"),
    ("dns", "How to answer them in the DNS"),
    ("install", "Web servers and their settings"),
    ("hooks", "Commands to run"),
    ("account", "The account with the authority"),
    ("server", "The server"),
    ("revoke", "How to revoke"),
    ("paths", "Files and folders"),
];

fn short() -> String {
    let (name, called) = (crate::NAME, crate::called());
    format!(
        "\
{name} gets certificates for the names of a web site from an authority that speaks ACME,
such as Let's Encrypt, and renews them in time.

  {called} certonly --webroot -w /srv/www -d example.com -d www.example.com
                        while a web server serves files from /srv/www
  {called} certonly --standalone -d example.com
                        where no web server runs
  {called} --nginx -d example.com
                        and install it in nginx; --apache does so for Apache
  {renew:<22}for cron(8), once or twice a day

The certificate is in /etc/letsencrypt/live/NAME/fullchain.pem and its key in
/etc/letsencrypt/live/NAME/privkey.pem. Try --dry-run first.
",
        renew = format!("{called} renew")
    )
}
fn more() -> String {
    let (name, called) = (crate::NAME, crate::called());
    format!(
        "
{called} --help all shows every option, and {called} --help SUBCOMMAND those that matter
for it. The manual page, {name}(1), says more.
"
    )
}

fn verbs(out: &mut String) {
    out.push_str("\nSubcommands:\n");
    for (name, about, _) in ABOUT {
        let _ = writeln!(out, "  {name:<20}  {about}");
    }
}
fn group(out: &mut String, name: &str) {
    let title = GROUPS
        .iter()
        .find(|(own, _)| *own == name)
        .map_or(name, |(_, title)| title);
    let _ = writeln!(out, "\n{title}:");
    for spec in SPECS
        .iter()
        .filter(|spec| spec.group == name && !spec.help.is_empty())
    {
        let names = spec.names.join(", ");
        let names = format!("  {names} {}", spec.value);
        let _ = writeln!(out, "{}", names.trim_end());
        for line in crate::talk::wrap(spec.help).lines() {
            let _ = writeln!(out, "        {line}");
        }
    }
}
/// What there is no such thing as here.
fn missing(out: &mut String) {
    let names = SPECS.iter().filter(|spec| {
        spec.help.is_empty() && matches!(spec.take, Take::Refused(_) | Take::Plugin(_))
    });
    let names: Vec<_> = names.map(|spec| spec.names[spec.names.len() - 1]).collect();
    let _ = writeln!(
        out,
        "\nThese options of the original are not supported:\n{}",
        crate::talk::wrap(&names.join(" "))
    );
}

/// The help on a subject. None if there is none on it.
pub fn text(topic: Option<&str>) -> Option<String> {
    let mut out = format!("{}\n\n", usage());
    let Some(topic) = topic else {
        out.push_str(&short());
        verbs(&mut out);
        group(&mut out, "general");
        out.push_str(&more());
        return Some(out);
    };
    if topic == "all" {
        out.push_str(&short());
        verbs(&mut out);
        for (name, _) in GROUPS {
            group(&mut out, name);
        }
        missing(&mut out);
        return Some(out);
    }
    if let Some((_, about, groups)) = ABOUT.iter().find(|(name, ..)| *name == topic) {
        let _ = writeln!(out, "{} {topic}: {about}", crate::called());
        for name in *groups {
            group(&mut out, name);
        }
        return Some(out);
    }
    if GROUPS.iter().any(|(name, _)| *name == topic) {
        group(&mut out, topic);
        return Some(out);
    }
    if crate::obtain::plugins().any(|(name, _)| name == topic) {
        group(
            &mut out,
            match topic {
                "apache" | "nginx" => "install",
                topic if topic.starts_with("dns-") => "dns",
                _ => "plugins",
            },
        );
        return Some(out);
    }
    None
}

#[test]
fn every_subcommand_has_help() {
    for verb in crate::options::VERBS {
        assert!(text(Some(verb)).is_some(), "{verb}");
    }
}
