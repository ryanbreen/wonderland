//! The command line and the settings files. Both give the same options, under the names
//! that a file of renewal settings has for them.
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::PathBuf;

/// What an option does with its key.
#[derive(Clone, Copy)]
pub enum Take {
    On,
    Off,
    /// One more each time.
    Count,
    /// The option of a plug-in, which chooses it to answer challenges.
    Plugin(&'static str),
    /// The same for one that installs certificates.
    Installer,
    /// One that does both.
    Server(&'static str),
    Text,
    Number,
    /// One of these.
    Choice(&'static [&'static str]),
    Domains,
    Webroot,
    /// JSON with domains and their folders.
    Map,
    /// The word after it, if there is one.
    Topic,
    /// Why waxseal has no such option.
    Refused(&'static str),
}
use Take::*;

pub struct Spec {
    pub names: &'static [&'static str],
    pub key: &'static str,
    pub take: Take,
    /// The group of the help that has it.
    pub group: &'static str,
    pub value: &'static str,
    pub help: &'static str,
}
const fn spec(
    group: &'static str,
    names: &'static [&'static str],
    key: &'static str,
    take: Take,
    value: &'static str,
    help: &'static str,
) -> Spec {
    Spec {
        names,
        key,
        take,
        group,
        value,
        help,
    }
}

const DEBIAN: &str = "waxseal finds the modules and sites by the folders of the server";
pub const CURVES: &[&str] = &["secp256r1", "secp384r1", "secp521r1"];
pub const REASONS: &[&str] = &[
    "unspecified",
    "keycompromise",
    "affiliationchanged",
    "superseded",
    "cessationofoperation",
];

#[rustfmt::skip]
pub const SPECS: &[Spec] = &[
    spec("general", &["-h", "--help"], "help", Topic, "[TOPIC]", "show help: all, a subcommand, or a group of options"),
    spec("general", &["--version"], "version", On, "", "show the version"),
    spec("general", &["-c", "--config"], "config", Text, "FILE", "read this file too, before cli.ini"),
    spec("general", &["-v", "--verbose"], "verbose", Count, "", "say more; -vv shows what is sent and received"),
    spec("general", &["-q", "--quiet"], "quiet", On, "", "say nothing but errors, and ask nothing"),
    spec("general", &["-n", "--non-interactive", "--noninteractive"], "noninteractive", On, "", "ask nothing; an option that is missing is an error"),
    spec("general", &["--force-interactive"], "force_interactive", On, "", "ask even without a terminal"),
    spec("general", &["--max-log-backups"], "max_log_backups", Number, "N", "keep N older logs (1000); 0 adds to one log"),
    spec("general", &["--preconfigured-renewal"], "preconfigured_renewal", On, "", "\"waxseal renew\" runs by itself here, so say so, for the settings of a system that sees to it"),
    spec("general", &["--debug"], "debug", Refused("there are no tracebacks to show; -vv shows what is sent and received"), "", ""),

    spec("certificate", &["-d", "--domains", "--domain"], "domains", Domains, "NAMES", "domain names for the certificate, with commas between them; can be repeated"),
    spec("certificate", &["--cert-name"], "certname", Text, "NAME", "the name of the certificate here, which is not part of the certificate"),
    spec("certificate", &["--csr"], "csr", Text, "FILE", "ask for a certificate with this request (PEM or DER)"),
    spec("certificate", &["--key-type"], "key_type", Choice(&["rsa", "ecdsa"]), "TYPE", "the kind of the key: ecdsa, which is the default, or rsa"),
    spec("certificate", &["--elliptic-curve"], "elliptic_curve", Choice(CURVES), "CURVE", "secp256r1 (the default), secp384r1, or secp521r1"),
    spec("certificate", &["--rsa-key-size"], "rsa_key_size", Number, "BITS", "the size of an RSA key (2048)"),
    spec("certificate", &["--must-staple"], "must_staple", On, "", "ask for the extension that makes stapled OCSP answers necessary"),
    spec("certificate", &["--reuse-key"], "reuse_key", On, "", "keep the private key at each renewal"),
    spec("certificate", &["--no-reuse-key"], "reuse_key", Off, "", "make a new private key at each renewal, which is the default"),
    spec("certificate", &["--new-key"], "new_key", On, "", "make a new private key this time, even with --reuse-key"),
    spec("certificate", &["--preferred-chain"], "preferred_chain", Text, "NAME", "take the chain whose last certificate this issuer signed"),
    spec("certificate", &["--preferred-profile"], "preferred_profile", Text, "NAME", "ask for this profile if the server has it"),
    spec("certificate", &["--required-profile"], "required_profile", Text, "NAME", "ask for this profile, and fail without it"),
    spec("certificate", &["--duplicate"], "duplicate", On, "", "make another certificate for the same names"),
    spec("certificate", &["--allow-subset-of-names"], "allow_subset_of_names", On, "", "go on without the names that fail their challenge"),

    spec("renewal", &["--keep-until-expiring", "--keep", "--reinstall"], "keep", On, "", "keep a certificate that is not due"),
    spec("renewal", &["--expand"], "expand", On, "", "replace a certificate that has only a part of the names"),
    spec("renewal", &["--force-renewal", "--renew-by-default"], "force_renewal", On, "", "renew also what is not due"),
    spec("renewal", &["--renew-with-new-domains"], "renew_with_new_domains", On, "", "replace the certificate of --cert-name if it has other names"),
    spec("renewal", &["--no-random-sleep-on-renew"], "no_random_sleep_on_renew", On, "", "begin at once; without a terminal, renew waits up to 8 minutes"),
    spec("renewal", &["--no-autorenew"], "autorenew", Off, "", "leave this certificate out when renew runs"),
    spec("renewal", &["--disable-renew-updates"], "disable_renew_updates", On, "", "leave the settings of the web server as they are, without the next step of --auto-hsts"),

    spec("hooks", &["--pre-hook"], "pre_hook", Text, "COMMAND", "run this in a shell before the first certificate is asked for"),
    spec("hooks", &["--post-hook"], "post_hook", Text, "COMMAND", "run this in a shell after the last one"),
    spec("hooks", &["--deploy-hook"], "renew_hook", Text, "COMMAND", "run this in a shell for each new certificate, with its folder in RENEWED_LINEAGE and its names in RENEWED_DOMAINS"),
    spec("hooks", &["--run-deploy-hooks"], "run_deploy_hooks", On, "", "run the deploy hooks also with --dry-run and reconfigure"),
    spec("hooks", &["--no-directory-hooks"], "directory_hooks", Off, "", "leave out the hooks in the folder renewal-hooks"),
    spec("hooks", &["--disable-hook-validation"], "validate_hooks", Off, "", "do not look whether the commands of the hooks exist"),

    spec("account", &["--agree-tos"], "tos", On, "", "agree to the terms of the server"),
    spec("account", &["-m", "--email"], "email", Text, "ADDRESSES", "where the authority can reach you, with commas between them"),
    spec("account", &["--register-unsafely-without-email"], "no_email", On, "", "make an account without an address"),
    spec("account", &["--no-eff-email"], "no_eff_email", On, "", "give the address to nobody else, which waxseal never does"),
    spec("account", &["--eff-email"], "eff_email", Refused("waxseal gives your address to the authority alone; to join the mailing list, visit www.eff.org"), "", ""),
    spec("account", &["--account"], "account", Text, "ID", "use this account, if there are several"),
    spec("account", &["--eab-kid"], "eab_kid", Text, "ID", "the key identifier of an account that you have with the authority"),
    spec("account", &["--eab-hmac-key"], "eab_hmac_key", Text, "KEY", "the key that goes with it, in base64url"),

    spec("server", &["--server"], "server", Text, "URL", "the directory of the ACME server (https://acme-v02.api.letsencrypt.org/directory)"),
    spec("server", &["--test-cert", "--staging"], "staging", On, "", "use the test server of Let's Encrypt, whose certificates nobody trusts"),
    spec("server", &["--dry-run"], "dry_run", On, "", "go through certonly or renew on the test server, and save nothing"),
    spec("server", &["--break-my-certs"], "break_my_certs", On, "", "replace a real certificate by one of a test server"),
    spec("server", &["--no-verify-ssl"], "verify_ssl", Off, "", "do not check the certificate of the ACME server"),
    spec("server", &["--issuance-timeout"], "issuance_timeout", Number, "SECONDS", "wait this long for the certificate (90)"),
    spec("server", &["--user-agent"], "user_agent", Text, "TEXT", "call waxseal this in its requests"),
    spec("server", &["--user-agent-comment"], "user_agent_comment", Text, "TEXT", "add this to the usual name in the requests"),

    spec("plugins", &["-a", "--authenticator"], "authenticator", Plugin(""), "NAME", "the plug-in that answers the challenges; waxseal plugins lists them"),
    spec("plugins", &["--webroot"], "authenticator", Plugin("webroot"), "", "put the files of the challenges in a folder of the running web server"),
    spec("plugins", &["--standalone"], "authenticator", Plugin("standalone"), "", "answer the challenges with a small web server of waxseal's own"),
    spec("plugins", &["-w", "--webroot-path"], "webroot_path", Webroot, "FOLDER", "the folder of the web server for the names in the -d options after it"),
    spec("plugins", &["--webroot-map"], "webroot_map", Map, "JSON", "names and their folders, as in {\"a.example,b.example\": \"/srv/www\"}"),
    spec("plugins", &["--http-01-port"], "http01_port", Number, "PORT", "the port that --standalone listens on (80); the authority always asks at port 80"),
    spec("plugins", &["--http-01-address"], "http01_address", Text, "ADDRESS", "the address that --standalone listens on (all of them)"),
    spec("plugins", &["--preferred-challenges"], "pref_challs", Text, "KINDS", "the kinds of challenge to take, the best first: http or dns"),
    spec("plugins", &["--debug-challenges"], "debug_challenges", On, "", "wait for Enter once the answers are in place; -v shows them"),
    spec("plugins", &["--authenticators"], "authenticators", On, "", "plugins lists what answers challenges"),
    spec("plugins", &["--installers"], "installers", On, "", "plugins lists what installs certificates"),
    spec("plugins", &["--init"], "init", Refused("the plug-ins here need no preparation"), "", ""),
    spec("plugins", &["--prepare"], "prepare", Refused("the plug-ins here need no preparation"), "", ""),
    spec("install", &["-i", "--installer"], "installer", Installer, "NAME", "the plug-in that installs the certificate: apache or nginx"),
    spec("install", &["--configurator"], "configurator", Server(""), "NAME", "the plug-in that does both"),
    spec("install", &["--apache"], "apache", Server("apache"), "", "answer the challenges through Apache, and install the certificate there"),
    spec("install", &["--nginx"], "nginx", Server("nginx"), "", "answer the challenges through nginx or teapot, and install the certificate there"),
    spec("plugins", &["--manual"], "authenticator", Plugin("manual"), "", "show the answers to the challenges, for you or a command of yours to put in place"),
    spec("plugins", &["--manual-auth-hook"], "manual_auth_hook", Text, "COMMAND", "run this in a shell for each challenge, with the name in CERTBOT_DOMAIN and the answer in CERTBOT_VALIDATION"),
    spec("plugins", &["--manual-cleanup-hook"], "manual_cleanup_hook", Text, "COMMAND", "run this for each challenge once the authority has looked, also with what the first hook said in CERTBOT_AUTH_OUTPUT"),
    spec("dns", &["--dns-cloudflare"], "authenticator", Plugin("dns-cloudflare"), "", "answer DNS challenges with records at Cloudflare"),
    spec("dns", &["--dns-cloudflare-credentials"], "dns_cloudflare_credentials", Text, "FILE", "a file with dns_cloudflare_api_token, or with dns_cloudflare_email and dns_cloudflare_api_key"),
    spec("dns", &["--dns-cloudflare-propagation-seconds"], "dns_cloudflare_propagation_seconds", Number, "SECONDS", "give the name servers this long to pass the records on (10)"),
    spec("dns", &["--dns-desec"], "authenticator", Plugin("dns-desec"), "", "answer DNS challenges with records at deSEC"),
    spec("dns", &["--dns-desec-credentials"], "dns_desec_credentials", Text, "FILE", "a file with dns_desec_token"),
    spec("dns", &["--dns-desec-propagation-seconds"], "dns_desec_propagation_seconds", Number, "SECONDS", "give the name servers this long to pass the records on (80)"),
    spec("dns", &["--dns-digitalocean"], "authenticator", Plugin("dns-digitalocean"), "", "answer DNS challenges with records at DigitalOcean"),
    spec("dns", &["--dns-digitalocean-credentials"], "dns_digitalocean_credentials", Text, "FILE", "a file with dns_digitalocean_token"),
    spec("dns", &["--dns-digitalocean-propagation-seconds"], "dns_digitalocean_propagation_seconds", Number, "SECONDS", "give the name servers this long to pass the records on (10)"),
    spec("dns", &["--dns-dnsimple"], "authenticator", Plugin("dns-dnsimple"), "", "answer DNS challenges with records at DNSimple"),
    spec("dns", &["--dns-dnsimple-credentials"], "dns_dnsimple_credentials", Text, "FILE", "a file with dns_dnsimple_token"),
    spec("dns", &["--dns-dnsimple-propagation-seconds"], "dns_dnsimple_propagation_seconds", Number, "SECONDS", "give the name servers this long to pass the records on (30)"),
    spec("dns", &["--dns-dnsmadeeasy"], "authenticator", Plugin("dns-dnsmadeeasy"), "", "answer DNS challenges with records at DNS Made Easy"),
    spec("dns", &["--dns-dnsmadeeasy-credentials"], "dns_dnsmadeeasy_credentials", Text, "FILE", "a file with dns_dnsmadeeasy_api_key and dns_dnsmadeeasy_secret_key"),
    spec("dns", &["--dns-dnsmadeeasy-propagation-seconds"], "dns_dnsmadeeasy_propagation_seconds", Number, "SECONDS", "give the name servers this long to pass the records on (60)"),
    spec("dns", &["--dns-gehirn"], "authenticator", Plugin("dns-gehirn"), "", "answer DNS challenges with records at Gehirn"),
    spec("dns", &["--dns-gehirn-credentials"], "dns_gehirn_credentials", Text, "FILE", "a file with dns_gehirn_api_token and dns_gehirn_api_secret"),
    spec("dns", &["--dns-gehirn-propagation-seconds"], "dns_gehirn_propagation_seconds", Number, "SECONDS", "give the name servers this long to pass the records on (30)"),
    spec("dns", &["--dns-google"], "authenticator", Plugin("dns-google"), "", "answer DNS challenges with records in Google Cloud DNS"),
    spec("dns", &["--dns-google-credentials"], "dns_google_credentials", Text, "FILE", "the JSON file of a service account, in place of the credentials of this user or this machine"),
    spec("dns", &["--dns-google-project"], "dns_google_project", Text, "ID", "the project that has the zones, if it is not the one of the credentials"),
    spec("dns", &["--dns-google-propagation-seconds"], "dns_google_propagation_seconds", Number, "SECONDS", "give the name servers this long to pass the records on (60)"),
    spec("dns", &["--dns-infomaniak"], "authenticator", Plugin("dns-infomaniak"), "", "answer DNS challenges with records at Infomaniak"),
    spec("dns", &["--dns-infomaniak-credentials"], "dns_infomaniak_credentials", Text, "FILE", "a file with dns_infomaniak_token"),
    spec("dns", &["--dns-infomaniak-propagation-seconds"], "dns_infomaniak_propagation_seconds", Number, "SECONDS", "give the name servers this long to pass the records on (120)"),
    spec("dns", &["--dns-linode"], "authenticator", Plugin("dns-linode"), "", "answer DNS challenges with records at Linode"),
    spec("dns", &["--dns-linode-credentials"], "dns_linode_credentials", Text, "FILE", "a file with dns_linode_key"),
    spec("dns", &["--dns-linode-propagation-seconds"], "dns_linode_propagation_seconds", Number, "SECONDS", "give the name servers this long to pass the records on (120)"),
    spec("dns", &["--dns-luadns"], "authenticator", Plugin("dns-luadns"), "", "answer DNS challenges with records at LuaDNS"),
    spec("dns", &["--dns-luadns-credentials"], "dns_luadns_credentials", Text, "FILE", "a file with dns_luadns_email and dns_luadns_token"),
    spec("dns", &["--dns-luadns-propagation-seconds"], "dns_luadns_propagation_seconds", Number, "SECONDS", "give the name servers this long to pass the records on (30)"),
    spec("dns", &["--dns-nsone"], "authenticator", Plugin("dns-nsone"), "", "answer DNS challenges with records at NS1"),
    spec("dns", &["--dns-nsone-credentials"], "dns_nsone_credentials", Text, "FILE", "a file with dns_nsone_api_key"),
    spec("dns", &["--dns-nsone-propagation-seconds"], "dns_nsone_propagation_seconds", Number, "SECONDS", "give the name servers this long to pass the records on (30)"),
    spec("dns", &["--dns-ovh"], "authenticator", Plugin("dns-ovh"), "", "answer DNS challenges with records at OVH"),
    spec("dns", &["--dns-ovh-credentials"], "dns_ovh_credentials", Text, "FILE", "a file with dns_ovh_endpoint, dns_ovh_application_key, dns_ovh_application_secret, and dns_ovh_consumer_key"),
    spec("dns", &["--dns-ovh-propagation-seconds"], "dns_ovh_propagation_seconds", Number, "SECONDS", "give the name servers this long to pass the records on (30)"),
    spec("dns", &["--dns-rfc2136"], "authenticator", Plugin("dns-rfc2136"), "", "answer DNS challenges with signed updates of a name server (RFC 2136)"),
    spec("dns", &["--dns-rfc2136-credentials"], "dns_rfc2136_credentials", Text, "FILE", "a file with dns_rfc2136_server, dns_rfc2136_name, and dns_rfc2136_secret; dns_rfc2136_port, dns_rfc2136_algorithm, and dns_rfc2136_sign_query can be in it"),
    spec("dns", &["--dns-rfc2136-propagation-seconds"], "dns_rfc2136_propagation_seconds", Number, "SECONDS", "give the name servers this long to pass the records on (60)"),
    spec("dns", &["--dns-route53"], "authenticator", Plugin("dns-route53"), "", "answer DNS challenges with records in Amazon Route 53, with the credentials that AWS tools find"),
    spec("dns", &["--dns-sakuracloud"], "authenticator", Plugin("dns-sakuracloud"), "", "answer DNS challenges with records at Sakura Cloud"),
    spec("dns", &["--dns-sakuracloud-credentials"], "dns_sakuracloud_credentials", Text, "FILE", "a file with dns_sakuracloud_api_token and dns_sakuracloud_api_secret"),
    spec("dns", &["--dns-sakuracloud-propagation-seconds"], "dns_sakuracloud_propagation_seconds", Number, "SECONDS", "give the name servers this long to pass the records on (90)"),
    spec("dns", &["--dns-standalone"], "authenticator", Plugin("dns-standalone"), "", "answer DNS challenges with a small name server of waxseal's own"),
    spec("dns", &["--dns-standalone-address"], "dns_standalone_address", Text, "ADDRESS", "the IPv4 address that --dns-standalone listens on (0.0.0.0)"),
    spec("dns", &["--dns-standalone-ipv6-address"], "dns_standalone_ipv6_address", Text, "ADDRESS", "the IPv6 address that --dns-standalone listens on (::)"),
    spec("dns", &["--dns-standalone-port"], "dns_standalone_port", Number, "PORT", "the port that --dns-standalone listens on (53); the authority always asks at port 53"),
    spec("dns", &["--dns-standalone-propagation-seconds"], "dns_standalone_propagation_seconds", Number, "SECONDS", "give the name servers this long to pass the records on (0)"),

    spec("revoke", &["--reason"], "reason", Choice(REASONS), "REASON", "unspecified, keycompromise, affiliationchanged, superseded, or cessationofoperation"),
    spec("revoke", &["--delete-after-revoke"], "delete_after_revoke", On, "", "delete the certificate once it is revoked"),
    spec("revoke", &["--no-delete-after-revoke"], "delete_after_revoke", Off, "", "keep its files"),

    spec("paths", &["--config-dir"], "config_dir", Text, "FOLDER", "accounts, certificates, and settings (/etc/letsencrypt)"),
    spec("paths", &["--work-dir"], "work_dir", Text, "FOLDER", "where a run works (/var/lib/letsencrypt)"),
    spec("paths", &["--logs-dir"], "logs_dir", Text, "FOLDER", "the logs (/var/log/letsencrypt)"),
    spec("paths", &["--cert-path"], "cert_path", Text, "FILE", "the certificate to revoke, or where --csr puts it"),
    spec("paths", &["--key-path"], "key_path", Text, "FILE", "the key of the certificate to revoke, in place of the account's"),
    spec("paths", &["--chain-path"], "chain_path", Text, "FILE", "where --csr puts the chain"),
    spec("paths", &["--fullchain-path"], "fullchain_path", Text, "FILE", "where --csr puts the certificate with its chain"),
    spec("paths", &["--strict-permissions"], "strict_permissions", On, "", "stop if somebody else owns one of the folders"),

    spec("install", &["--redirect"], "redirect", On, "", "send who asks for HTTP to HTTPS, which run and install do unless told otherwise"),
    spec("install", &["--no-redirect"], "redirect", Off, "", "leave HTTP as it is"),
    spec("install", &["--hsts"], "hsts", On, "", "have browsers use only HTTPS for a year (Strict-Transport-Security)"),
    spec("install", &["--uir"], "uir", On, "", "have browsers use HTTPS for all that a page names (Content-Security-Policy); for Apache only"),
    spec("install", &["--staple-ocsp"], "staple", On, "", "have the server send the answer of the authority's OCSP server along"),
    spec("install", &["--auto-hsts"], "auto_hsts", On, "", "the same, with a time that renewals make longer from a minute to a year; for Apache only"),
    spec("install", &["--https-port"], "https_port", Number, "PORT", "the port that a site gets for HTTPS (443)"),
    spec("install", &["--checkpoints"], "checkpoints", Number, "N", "rollback takes the last N changes back (1)"),
    spec("install", &["--nginx-ctl"], "nginx_ctl", Text, "PROGRAM", "the program of nginx (nginx, or else teapot)"),
    spec("install", &["--nginx-server-root"], "nginx_server_root", Text, "FOLDER", "the folder with nginx.conf (/etc/nginx)"),
    spec("install", &["--nginx-sleep-seconds"], "nginx_sleep_seconds", Number, "SECONDS", "give the server this long to take new settings (1)"),
    spec("install", &["--apache-ctl"], "apache_ctl", Text, "PROGRAM", "the control program of Apache (apache2ctl, or else apachectl)"),
    spec("install", &["--apache-server-root"], "apache_server_root", Text, "FOLDER", "the folder with the settings of Apache (/etc/apache2)"),
    spec("install", &["--apache-vhost-root"], "apache_vhost_root", Text, "FOLDER", "where new sites go (beside the old ones)"),
    spec("install", &["--apache-le-vhost-ext"], "apache_le_vhost_ext", Text, "TEXT", "what the file of a new site has at the end of its name (-le-ssl.conf)"),
    spec("install", &["--apache-challenge-location"], "apache_challenge_location", Text, "FOLDER", "accepted; waxseal writes the answers to challenges into the sites themselves"),
    spec("install", &["--apache-handle-modules"], "apache_handle_modules", Text, "YES", "whether waxseal turns on the modules that it needs (true)"),
    spec("install", &["--apache-handle-sites"], "apache_handle_sites", Text, "YES", "whether waxseal turns on the sites that it makes (true)"),
    spec("install", &["--apache-enmod"], "apache_enmod", Refused(DEBIAN), "", ""),
    spec("install", &["--apache-dismod"], "apache_dismod", Refused(DEBIAN), "", ""),
    spec("install", &["--apache-bin"], "apache_bin", Refused("--apache-ctl names the program"), "", ""),
    spec("install", &["--apache-logs-root"], "apache_logs_root", Refused("waxseal has no use for the logs of the server"), "", ""),
];
/// The --deploy-hook of renewals, which the help of the original leaves out.
const RENEW_HOOK: Spec = spec("hooks", &["--renew-hook"], "renew_hook", Text, "", "");
/// Whether the hook came by that name only, so that a first certificate does not run it.
pub const RENEWALS_ONLY: &str = "renewals_only";

pub const VERBS: &[&str] = &[
    "certonly",
    "renew",
    "certificates",
    "delete",
    "revoke",
    "reconfigure",
    "register",
    "update_account",
    "show_account",
    "unregister",
    "plugins",
    "run",
    "install",
    "enhance",
    "rollback",
];

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    On(bool),
    Text(String),
    Number(i64),
}

#[derive(Clone, Default)]
pub struct Options {
    pub verb: String,
    values: BTreeMap<&'static str, Value>,
    /// The names for the certificate, in order and once each.
    pub domains: Vec<String>,
    /// Whether an option gave names, and not only a map with their folders.
    pub named: bool,
    /// Every folder that was given.
    pub webroots: Vec<String>,
    /// The names with their folders.
    pub folders: Vec<(String, String)>,
    /// The subject of the help.
    pub topic: Option<String>,
}

/// Why the options are no good.
pub enum Wrong {
    /// It gets the usage, and status 2.
    Usage(String),
    /// Status 1.
    Plain(String),
}
fn usage<T>(reason: String) -> Result<T, Wrong> {
    Err(Wrong::Usage(reason))
}
fn plain<T>(reason: String) -> Result<T, Wrong> {
    Err(Wrong::Plain(reason))
}

impl Options {
    pub fn on(&self, key: &str) -> bool {
        matches!(self.values.get(key), Some(Value::On(true)))
    }
    /// Whether an option that is on by itself was turned off.
    pub fn off(&self, key: &str) -> bool {
        matches!(self.values.get(key), Some(Value::On(false)))
    }
    pub fn given(&self, key: &str) -> bool {
        self.values.contains_key(key)
    }
    pub fn value(&self, key: &str) -> Option<&Value> {
        self.values.get(key)
    }
    pub fn text(&self, key: &str) -> Option<&str> {
        match self.values.get(key) {
            Some(Value::Text(text)) => Some(text),
            _ => None,
        }
    }
    pub fn number(&self, key: &str) -> Option<i64> {
        match self.values.get(key) {
            Some(Value::Number(number)) => Some(*number),
            _ => None,
        }
    }
    pub fn path(&self, key: &str) -> Option<PathBuf> {
        let path = PathBuf::from(self.text(key)?);
        Some(std::path::absolute(&path).unwrap_or(path))
    }
    pub fn set(&mut self, key: &'static str, value: Value) {
        self.values.insert(key, value);
    }
    /// Choose a plug-in, of which there is one for each purpose.
    fn choose(&mut self, key: &'static str, plugin: &str) -> Result<(), Wrong> {
        if let Some(earlier) = self.text(key).filter(|earlier| *earlier != plugin) {
            return plain(format!(
                "Too many flags setting configurators/installers/authenticators '{earlier}' -> \
                 '{plugin}'"
            ));
        }
        let known = match key {
            "installer" => crate::site::Kind::named(plugin).is_some(),
            _ => crate::obtain::plugins().any(|(own, _)| own == plugin),
        };
        if !known {
            return plain(format!(
                "The requested {plugin} plugin does not appear to be installed"
            ));
        }
        self.set(key, Value::Text(plugin.into()));
        Ok(())
    }
    pub fn unset(&mut self, key: &str) {
        self.values.remove(key);
    }
    /// The folder for a name.
    pub fn folder(&self, name: &str) -> Option<&str> {
        let found = self.folders.iter().find(|(own, _)| own == name);
        found.map(|(_, folder)| folder.as_str())
    }
}

/// One option with its value, in the order in which they came.
struct Found {
    spec: &'static Spec,
    /// The name as it was given.
    name: String,
    value: Option<String>,
}

/// The options with a long name that begins like this one, or that has it.
fn long(name: &str) -> Result<&'static Spec, Wrong> {
    let all = || {
        SPECS.iter().chain([&RENEW_HOOK]).flat_map(|spec| {
            let names = spec.names.iter().filter(|name| name.starts_with("--"));
            names.map(move |name| (*name, spec))
        })
    };
    if let Some((_, spec)) = all().find(|(own, _)| *own == name) {
        return Ok(spec);
    }
    let near: Vec<_> = all().filter(|(own, _)| own.starts_with(name)).collect();
    match near[..] {
        [] => usage(format!("unrecognized arguments: {name}")),
        [(_, spec)] => Ok(spec),
        _ => {
            let names: Vec<_> = near.iter().map(|(own, _)| *own).collect();
            usage(format!(
                "ambiguous option: {name} could match {}",
                names.join(", ")
            ))
        }
    }
}
fn short(letter: char) -> Option<&'static Spec> {
    let own = |name: &&str| name.len() == 2 && name.ends_with(letter);
    SPECS.iter().find(|spec| spec.names.iter().any(own))
}
/// Whether an option takes the word after it.
fn wants(take: Take) -> bool {
    matches!(
        take,
        Text | Number | Choice(_) | Domains | Webroot | Map | Plugin("") | Server("") | Installer
    )
}
/// Whether a word looks like an option, so that it is no value. One with a space is one
/// only if it is an option that we have, with its value in the same word.
fn is_option(word: &str) -> bool {
    let Some(rest) = word.strip_prefix('-') else {
        return false;
    };
    let number = rest.chars().all(|c| c.is_ascii_digit() || c == '.');
    let known = || match word.split_once('=') {
        Some((name, _)) if name.starts_with("--") => {
            !matches!(long(name), Err(Wrong::Usage(reason)) if reason.starts_with("unrecognized"))
        }
        _ => {
            let spec = rest.chars().next().and_then(short);
            spec.is_some_and(|spec| wants(spec.take))
        }
    };
    !rest.is_empty() && !number && (!word.contains(' ') || known())
}
/// "argument -d/--domains/--domain" as in the original.
fn argument(spec: &Spec, reason: String) -> Wrong {
    Wrong::Usage(format!("argument {}: {reason}", spec.names.join("/")))
}

/// Take the command line apart. The rest are the words that are no options.
fn split(args: &[String]) -> Result<(Vec<Found>, Vec<String>), Wrong> {
    let (mut found, mut rest) = (Vec::new(), Vec::new());
    let mut words = args.iter().peekable();
    while let Some(word) = words.next() {
        if word == "--" {
            rest.extend(words.cloned());
            break;
        }
        if !is_option(word) {
            rest.push(word.clone());
            continue;
        }
        // The options of this word: a long one, or a group of letters.
        let mut own = Vec::new();
        if word.starts_with("--") {
            let (name, value) = match word.split_once('=') {
                Some((name, value)) => (name, Some(value.to_string())),
                None => (word.as_str(), None),
            };
            let spec = match long(name) {
                // The whole word is what nobody knows.
                Err(Wrong::Usage(reason)) if reason.starts_with("unrecognized") => {
                    return usage(format!("unrecognized arguments: {word}"));
                }
                spec => spec?,
            };
            own.push((spec, name.to_string(), value));
        } else {
            let mut letters = word[1..].chars();
            while let Some(letter) = letters.next() {
                let Some(spec) = short(letter) else {
                    return usage(format!("unrecognized arguments: {word}"));
                };
                let mut value = None;
                if wants(spec.take) && !letters.as_str().is_empty() {
                    let left = letters.as_str();
                    value = Some(left.strip_prefix('=').unwrap_or(left).to_string());
                    letters = "".chars();
                }
                own.push((spec, format!("-{letter}"), value));
            }
        }
        for (spec, name, mut value) in own {
            if let Refused(reason) = spec.take {
                return usage(format!("argument {name} is not supported: {reason}"));
            }
            if wants(spec.take) && value.is_none() {
                value = words.next_if(|word| !is_option(word)).cloned();
                if value.is_none() {
                    return Err(argument(spec, "expected one argument".into()));
                }
            } else if let Topic = spec.take {
                value = value.or_else(|| words.next_if(|word| !is_option(word)).cloned());
            } else if let (false, Some(value)) = (wants(spec.take), &value) {
                let reason = format!("ignored explicit argument {}", quoted(value));
                return Err(argument(spec, reason));
            }
            found.push(Found { spec, name, value });
        }
    }
    Ok((found, rest))
}
fn quoted(text: &str) -> String {
    format!("'{text}'")
}

/// The options in a settings file: `name = value`, `name: value`, `name value`, or a bare
/// name. Those that `known` has stay as they are, and these join it.
fn settings(
    path: &str,
    text: &str,
    known: &mut BTreeSet<&'static str>,
) -> Result<Vec<Found>, Wrong> {
    let mut found = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';', '[']) || line == "---" {
            continue;
        }
        let end = line.find(|c: char| c == '=' || c == ':' || c.is_whitespace());
        let (name, value) = line.split_at(end.unwrap_or(line.len()));
        let mut value = value.trim();
        if let Some(rest) = value.strip_prefix(['=', ':']) {
            value = rest.trim();
        }
        // A comment can end the line.
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
        match quote.and_then(|quote| value[1..].find(quote)) {
            Some(end) => value = &value[1..=end],
            None => {
                let comment = [" #", " ;", "\t#", "\t;"]
                    .iter()
                    .filter_map(|c| value.find(c))
                    .min();
                value = value[..comment.unwrap_or(value.len())].trim_end();
            }
        }
        let name = name.trim_start_matches('-');
        let dashes = if name.chars().count() == 1 { "-" } else { "--" };
        let name = format!("{dashes}{name}");
        let spec = SPECS
            .iter()
            .chain([&RENEW_HOOK])
            .find(|spec| spec.names.contains(&name.as_str()));
        let Some(spec) = spec else {
            return usage(format!("unrecognized arguments: {name}={value}"));
        };
        if known.contains(spec.key) {
            continue;
        }
        let value = match spec.take {
            Refused(reason) => {
                return usage(format!(
                    "{} in {path} is not supported: {reason}",
                    &name[2..]
                ));
            }
            On | Off | Plugin(_) | Server(_) if !wants(spec.take) => {
                match &*value.to_ascii_lowercase() {
                    "true" | "yes" | "on" | "1" | "" => None,
                    // It takes nothing back that another file turns on.
                    "false" | "no" | "off" | "0" => continue,
                    _ => {
                        return usage(format!(
                        "Unexpected value for {}: '{value}'. Expecting 'true', 'false', 'yes', \
                         'no', 'on', 'off', '1' or '0'",
                        &name[2..]
                    ))
                    }
                }
            }
            Count | Topic => {
                for _ in 1..value.parse::<usize>().unwrap_or(1).min(9) {
                    let name = name.clone();
                    found.push(Found {
                        spec,
                        name,
                        value: None,
                    });
                }
                None
            }
            _ => {
                let list = value.strip_prefix('[').and_then(|v| v.strip_suffix(']'));
                if list.is_some() && !matches!(spec.take, Domains) {
                    return usage(format!("{} cannot be a list: {value}", &name[2..]));
                }
                Some(list.unwrap_or(value).to_string())
            }
        };
        found.push(Found { spec, name, value });
    }
    known.extend(found.iter().map(|found| found.spec.key));
    Ok(found)
}

/// The files that are read each time, the user's own first.
fn usual() -> Vec<PathBuf> {
    let own = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")));
    let own = own.map(|dir| dir.join("letsencrypt/cli.ini"));
    let files = [own, Some("/etc/letsencrypt/cli.ini".into())];
    // Those that this user cannot see count as absent. One that is there has to be readable.
    let there = |path: &PathBuf| std::fs::metadata(path).is_ok();
    files.into_iter().flatten().filter(there).collect()
}

pub fn read(args: impl Iterator<Item = OsString>) -> Result<Options, Wrong> {
    let mut words = Vec::new();
    for arg in args {
        match arg.into_string() {
            Ok(word) => words.push(word),
            Err(arg) => {
                let shown = arg.to_string_lossy().into_owned();
                return usage(format!("argument is not UTF-8: {shown}"));
            }
        }
    }
    let (found, rest) = split(&words)?;
    let mut known: BTreeSet<&str> = found.iter().map(|found| found.spec.key).collect();
    let mut all = Vec::new();
    // Help and the version need no settings, and work without them.
    if !known.contains("help") && !known.contains("version") {
        let named = found.iter().rfind(|found| found.spec.key == "config");
        let named = named.and_then(|found| found.value.clone());
        for path in named.map(PathBuf::from).into_iter().chain(usual()) {
            let shown = path.display().to_string();
            match std::fs::read_to_string(&path) {
                Ok(text) => all.extend(settings(&shown, &text, &mut known)?),
                Err(error) => {
                    let reason = bu_sys::errno::reason(&error);
                    return usage(format!(
                        "Unable to open config file: {shown}. Error: {reason}"
                    ));
                }
            }
        }
    }
    all.extend(found);
    let mut options = Options::default();
    let mut unknown = Vec::new();
    for word in rest {
        if options.verb.is_empty() && VERBS.contains(&word.as_str()) {
            options.verb = word;
        } else {
            unknown.push(word);
        }
    }
    if !unknown.is_empty() {
        return usage(format!("unrecognized arguments: {}", unknown.join(" ")));
    }
    if options.verb.is_empty() {
        options.verb = "run".into();
    }
    gather(all, &mut options)?;
    if !options.on("help") && !options.on("version") {
        check(&options)?;
    }
    Ok(options)
}

/// Give each key its value.
fn gather(all: Vec<Found>, options: &mut Options) -> Result<(), Wrong> {
    let mut maps = Vec::new();
    // Names before the first folder wait for it.
    let mut waiting = Vec::new();
    let mut hook = "";
    let mut deploys = false;
    for Found { spec, name, value } in all {
        let text = value.unwrap_or_default();
        let value = match spec.take {
            On => Value::On(true),
            Off => Value::On(false),
            Count => Value::Number(options.number(spec.key).unwrap_or(0) + 1),
            Topic => {
                options.topic = Some(text).filter(|topic| !topic.is_empty());
                Value::On(true)
            }
            Number => match text.trim().parse() {
                Ok(number) => Value::Number(number),
                Err(_) => {
                    let reason = format!("invalid int value: {}", quoted(&text));
                    return Err(argument(spec, reason));
                }
            },
            Choice(words) if !words.contains(&text.as_str()) => {
                let reason = format!(
                    "invalid choice: {} (choose from {})",
                    quoted(&text),
                    words.join(", ")
                );
                return Err(argument(spec, reason));
            }
            Plugin(own) | Server(own) => {
                let plugin = if own.is_empty() { &text } else { own };
                options.choose("authenticator", plugin)?;
                if matches!(spec.take, Server(_)) {
                    options.choose("installer", plugin)?;
                }
                continue;
            }
            Installer => {
                options.choose("installer", &text)?;
                continue;
            }
            Domains => {
                options.named = true;
                for part in text.split(',') {
                    let domain = domain(part)?;
                    if options.webroots.is_empty() {
                        waiting.push(domain.clone());
                    } else if options.folder(&domain).is_none() {
                        let folder = options.webroots[options.webroots.len() - 1].clone();
                        options.folders.push((domain.clone(), folder));
                    }
                    if !options.domains.contains(&domain) {
                        options.domains.push(domain);
                    }
                }
                continue;
            }
            Webroot => {
                for domain in waiting.drain(..) {
                    options.folders.push((domain, text.clone()));
                }
                options.webroots.push(text);
                continue;
            }
            Map => {
                maps.push((spec, text));
                continue;
            }
            Text | Choice(_) | Refused(_) => {
                if spec.key == "renew_hook" {
                    let earlier = options.text("renew_hook");
                    if !hook.is_empty() && hook != name && earlier != Some(&text) {
                        return Err(argument(spec, "conflicts with --deploy-hook value".into()));
                    }
                    hook = if name.starts_with("--r") {
                        "--renew-hook"
                    } else {
                        deploys = true;
                        "--deploy-hook"
                    };
                }
                Value::Text(text)
            }
        };
        options.set(spec.key, value);
    }
    // --renew-hook alone says nothing about a first certificate.
    if options.given("renew_hook") && !deploys {
        options.set(RENEWALS_ONLY, Value::On(true));
    }
    for (spec, text) in maps {
        for (domain, folder) in map(&text).ok_or_else(|| {
            argument(
                spec,
                format!("expected JSON with names and folders: {}", quoted(&text)),
            )
        })? {
            let domain = self::domain(&domain)?;
            options.folders.retain(|(own, _)| *own != domain);
            options.folders.push((domain.clone(), folder));
            if !options.domains.contains(&domain) {
                options.domains.push(domain);
            }
        }
    }
    Ok(())
}
/// `{"a.example,b.example": "/srv/www"}`
fn map(text: &str) -> Option<Vec<(String, String)>> {
    let bu_json::Json::Object(fields) = bu_json::Json::parse(text).ok()? else {
        return None;
    };
    let mut out = Vec::new();
    for (names, folder) in fields {
        let bu_json::Json::String(folder) = folder else {
            return None;
        };
        for name in names.split(',') {
            out.push((name.trim().to_string(), folder.clone()));
        }
    }
    Some(out)
}

/// A domain name as it goes in a certificate.
pub fn domain(text: &str) -> Result<String, Wrong> {
    let name = text.trim().to_ascii_lowercase();
    let name = name.strip_suffix('.').unwrap_or(&name);
    if !name.is_ascii() {
        return plain(
            "Non-ASCII domain names not supported. To issue for an Internationalized Domain Name, \
             use Punycode."
                .into(),
        );
    }
    for scheme in ["http://", "https://"] {
        if name.starts_with(scheme) {
            return plain(format!(
                "Requested name {name} appears to be a URL, not a FQDN. Try again without the \
                 leading \"{scheme}\"."
            ));
        }
    }
    if name.parse::<std::net::IpAddr>().is_ok() {
        return plain(format!(
            "Requested name {name} is an IP address. The Let's Encrypt certificate authority will \
             not issue certificates for a bare IP address."
        ));
    }
    if name.len() > 253 {
        return plain(format!(
            "Requested domain {name} is not a FQDN because it is too long."
        ));
    }
    for label in name.split('.') {
        let reason = match label.len() {
            0 => "it contains an empty label.".to_string(),
            1..=63 => continue,
            _ => format!("label {label} is too long."),
        };
        return plain(format!(
            "Requested domain {name} is not a FQDN because {reason}"
        ));
    }
    let star = name.strip_prefix("*.").unwrap_or(name);
    if let Some(c) = star
        .chars()
        .find(|c| !(c.is_ascii_alphanumeric() || "-_.".contains(*c)))
    {
        return plain(format!(
            "Requested domain {name} has a character that no name has: {c:?}"
        ));
    }
    Ok(name.into())
}

/// What cannot go together, and what a subcommand does not take.
fn check(options: &Options) -> Result<(), Wrong> {
    let verb = options.verb.as_str();
    if options.on("dry_run") && !matches!(verb, "certonly" | "renew") {
        return plain(format!(
            "--dry-run currently only works with the 'certonly' or 'renew' subcommands ('{verb}')"
        ));
    }
    if options.on("force_interactive") && verb == "renew" {
        return plain("--force-interactive cannot be used with renew".into());
    }
    if options.on("force_interactive") && (options.on("noninteractive") || options.on("quiet")) {
        return plain("Flag for non-interactive mode and --force-interactive conflict".into());
    }
    if options.on("staging") && options.given("server") {
        return plain("--server value conflicts with --staging".into());
    }
    if options.on("hsts") && options.on("auto_hsts") {
        return plain("Parameters --hsts and --auto-hsts cannot be used simultaneously.".into());
    }
    if options.given("csr") {
        if verb != "certonly" {
            return plain(
                "Currently, a CSR file may only be specified when obtaining a new or \
                          replacement via the certonly command."
                    .into(),
            );
        }
        if options.on("allow_subset_of_names") {
            return plain("--allow-subset-of-names cannot be used with --csr".into());
        }
    }
    if options.on("allow_subset_of_names")
        && options.domains.iter().any(|name| name.starts_with("*."))
    {
        return plain(
            "Using --allow-subset-of-names with a wildcard domain is not supported.".into(),
        );
    }
    if let Some(name) = options.text("certname") {
        if name.contains('/') || matches!(name, "" | "." | "..") || name.contains(['\n', '\0']) {
            return plain(
                "The provided certname cannot be used as a lineage name because it contains an \
                 illegal character (i.e. filepath separator)."
                    .into(),
            );
        }
        if name.starts_with('.') && verb == "certonly" {
            return plain(format!(
                "--cert-name {name}: files whose names begin with a dot are not looked at, so no \
                 certificate can have this name"
            ));
        }
    }
    if options.given("eab_kid") != options.given("eab_hmac_key") {
        return plain("--eab-kid and --eab-hmac-key go together: give both".into());
    }
    if let Some(bits) = options.number("rsa_key_size") {
        if !(2048..=8192).contains(&bits) || bits % 8 != 0 {
            return plain(format!(
                "--rsa-key-size {bits}: waxseal makes keys of 2048 to 8192 bits, in steps of 8"
            ));
        }
    }
    if options
        .number("http01_port")
        .is_some_and(|port| !(1..=65535).contains(&port))
    {
        return plain("--http-01-port takes a number from 1 to 65535".into());
    }
    for (key, name) in [
        ("dns_standalone_port", "--dns-standalone-port"),
        ("https_port", "--https-port"),
    ] {
        let port = options.number(key);
        if port.is_some_and(|port| !(1..=65535).contains(&port)) {
            return plain(format!("{name} takes a number from 1 to 65535"));
        }
    }
    if options.number("checkpoints").is_some_and(|count| count < 1) {
        return usage("argument --checkpoints: must be 1 or more".into());
    }
    if options
        .number("issuance_timeout")
        .is_some_and(|time| time < 0)
    {
        return usage("argument --issuance-timeout: value must be non-negative".into());
    }
    if options
        .number("max_log_backups")
        .is_some_and(|count| count < 0)
    {
        return usage("argument --max-log-backups: must be 0 or more".into());
    }
    if let Some(kinds) = options.text("pref_challs") {
        let known = ["", "http", "http-01", "dns", "dns-01", "tls-alpn-01"];
        let kinds = kinds.split(',').map(str::trim);
        let wrong: Vec<_> = kinds.filter(|kind| !known.contains(kind)).collect();
        if !wrong.is_empty() {
            return usage(format!(
                "argument --preferred-challenges: Unrecognized challenges: {}",
                wrong.join(", ")
            ));
        }
    }
    Ok(())
}
