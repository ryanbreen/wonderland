<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/waxseal.1. Do not edit it by hand. -->

# waxseal

Get, renew, and revoke certificates for web sites, compatible with Certbot.

Compared with **Certbot 4.0.0**, the version in Debian 13, in all of its [91 test cases](../../userland/waxseal/suite).

> [!NOTE]
> See [Limits](#limits) and [Differences](#differences) for what is missing or different.

> [!WARNING]
> This program has had no outside audit. It writes no key to a log. The names of the files that it puts below the webroot come from the server, and it takes only letters, digits, hyphens, and underscores in them. The owner of the webroot can change it while root runs waxseal, so nothing that is there gets another owner or another mode. A certificate whose names are not those that were asked for is refused.
>
> What a hook does, it does with the rights of waxseal. Only root should be able to write to `/etc/letsencrypt`.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Subcommands](#subcommands) · [Web servers](#web-servers-1) · [When a certificate is due](#when-a-certificate-is-due) · [Files](#files) · [Environment](#environment) · [Exit status](#exit-status) · [Limits](#limits) · [Differences](#differences) · [Related](#related)

## Examples

Get a certificate for a site of nginx or teapot, install it, and send everybody to HTTPS:

```sh
waxseal --nginx -d example.com -d www.example.com
```

Try it with the test server, and then get a certificate for a site whose files are in /srv/www:

```sh
waxseal certonly --dry-run --webroot -w /srv/www \
    -d example.com -d www.example.com
waxseal certonly --webroot -w /srv/www \
    -d example.com -d www.example.com \
    --deploy-hook '/usr/sbin/teapot -s reload'
```

Renew what is due, twice a day, with a line in the crontab(5) of root:

```
17 5,17 * * * waxseal renew -q
```

Get one where no web server runs, without a question:

```sh
waxseal certonly -n --standalone --agree-tos -m webmaster@example.com \
    -d example.com
```

## Usage

```
waxseal {--nginx|--apache} -d NAME ...
waxseal certonly {--webroot -w FOLDER | --standalone} -d NAME ...
waxseal renew [-q]
waxseal SUBCOMMAND [OPTION]...
```

waxseal is a drop-in clean-room reimplementation, compatible with the configuration and commands of Certbot: the Wonderland equivalent of Certbot. Certbot is a trademark of the Electronic Frontier Foundation, and Wonderland is not affiliated with the foundation or endorsed by it.

waxseal gets certificates from an authority that speaks ACME (RFC 8555), such as Let's Encrypt, and renews them before they end. The authority gives one to whoever controls the names in it. To see that, it asks each name for a file at port 80, at `http://NAME/.well-known/acme-challenge/TOKEN`, and waxseal sees to it that the right answer is there. So every name has to lead to this machine from the internet. The other way is a TXT record at `_acme-challenge.NAME` in the DNS. For that, the machine need not be reachable, and it is the only way to a certificate for all names below one, as `*.example.com`.

A web server that already runs can give the answer with `--webroot`, and where none runs, `--standalone` starts a small one that ends with the command. The certificate is then in `/etc/letsencrypt/live/NAME/fullchain.pem` and its key in `/etc/letsencrypt/live/NAME/privkey.pem`, for the settings of the web server.

With `--nginx` or `--apache`, waxseal does all of it: the web server that runs answers the challenges, and its settings get the certificate and a redirect from HTTP to HTTPS. See [Web servers](#web-servers-1).

waxseal remembers how it got each certificate, so that "waxseal renew" can do it again. Its folders and settings are those of the original, and either program can go on with what the other made.

Where scripts call it certbot, make a link of that name: ln `-s` waxseal certbot, or `--original-names` of scripts/install.sh. What begins with the name of the command, and the commands in its advice, then say certbot, and `--version` prints "certbot: waxseal (Wonderland) VERSION, compatible with certbot 4.0.0". Messages say Certbot where those of the original do: that a second run is not possible, that there is no web server that it could configure, that names were not authenticated, and where more details are. Help, what is said of a missing option, and other messages of this program's own say waxseal.

## Options

### General options

- **`-h`**, **`--help [TOPIC]`**\
  Show help: all of it with "all", or what there is on a subcommand or a group of options.

- **`--version`**\
  Show the version.

- **`-c`**, **`--config FILE`**\
  Read this settings file too. See [Files](#files).

- **`-v`**, **`--verbose`**\
  Say more. With `-vv`, show what is sent and received.

- **`-q`**, **`--quiet`**\
  Say nothing but errors, and ask nothing.

- **`-n`**, **`--non-interactive`**\
  Ask nothing. If an answer is missing, the error names the option that gives it.

- **`--force-interactive`**\
  Ask even if standard input is not a terminal.

- **`--max-log-backups N`**\
  Keep N older logs (default 1000). With 0, each run adds to one log.

- **`--preconfigured-renewal`**\
  Say that renewals run by themselves here. It is for the settings of a system that sees to it.

### What to ask for

- **`-d`**, **`--domain`**, **`--domains NAMES`**\
  Names for the certificate, with commas between them. The option can be there several times. The first name also names the certificate here.

- **`--cert-name NAME`**\
  The name of the certificate here, which is not a part of it. A new one cannot begin with a dot.

- **`--key-type TYPE`**\
  ecdsa, which is the default, or rsa.

- **`--elliptic-curve CURVE`**\
  secp256r1, which is the default, secp384r1, or secp521r1.

- **`--rsa-key-size BITS`**\
  The size of an RSA key (default 2048), from 2048 to 8192 in steps of 8. The original also makes larger ones.

- **`--reuse-key`**, **`--no-reuse-key`**, **`--new-key`**\
  Keep the private key at each renewal, make a new one each time, which is the default, or make a new one this time.

- **`--csr FILE`**\
  Ask for a certificate with this request, in PEM or DER, and put it where `--cert-path`, `--chain-path`, and `--fullchain-path` say. A file that is there already stays, and the new one gets a name with a number beside it, such as `0000_cert.pem`. So to replace a certificate, move the old files away first. The new one gets no place in `/etc/letsencrypt`, and renew does not renew it.

- **`--must-staple`**\
  Ask for the extension that makes a stapled OCSP answer necessary (RFC 7633).

- **`--preferred-chain NAME`**\
  If the authority has several chains, take the one whose last certificate NAME signed.

- **`--preferred-profile NAME`**, **`--required-profile NAME`**\
  Ask for a kind of certificate that the authority offers. If it does not list that kind, the first goes on without, and the second fails before anything is ordered.

- **`--duplicate`**\
  Make another certificate for the same names, with a number at the end of its name, or with the name of `--cert-name`. If there is a certificate with that name already, the option does nothing.

- **`--allow-subset-of-names`**\
  Go on without the names that fail their challenge. It is refused with a name that has \*.

### When to renew

- **`--keep-until-expiring`**, **`--keep`**, **`--reinstall`**\
  Keep a certificate for the same names that is not due, without a question.

- **`--expand`**\
  Replace a certificate that has only some of the names, without a question.

- **`--renew-with-new-domains`**\
  Replace the certificate of `--cert-name` if it has other names, without a question.

- **`--force-renewal`**, **`--renew-by-default`**\
  Renew also what is not due. The authority limits how often it does that.

- **`--no-random-sleep-on-renew`**\
  Begin at once. Without a terminal, renew waits up to 8 minutes, so that not all machines ask at the same moment.

- **`--no-autorenew`**\
  Leave this certificate out when renew runs.

- **`--disable-renew-updates`**\
  Leave out the next step of `--auto-hsts` at a renewal. The server that the certificate was installed in reads it again all the same.

### How to answer the challenges

- **`--webroot`**, **`-w FOLDER`**, **`--webroot-path FOLDER`**\
  Put the answers in FOLDER, from which a running web server serves the names of the `-d` options that follow. Another `-w` begins a new folder. The files and their folders go away afterwards. Until then they belong to the user who runs waxseal, and all can read them. If `.well-known` or acme-challenge is a link, waxseal follows it only if it and the folder that it is in belong to root or to that user, and nobody else can write to that folder.

- **`--webroot-map JSON`**\
  Names with their folders, as in {"a.example,b.example": "/srv/www"}. They count as names of `-d`, so reconfigure refuses the option, as the original does. Give it `-w`, which is then the folder for all names, or use renew with the map.

- **`--standalone`**\
  Answer with a web server of its own, on port 80, which must be free and which only root can open on most systems.

- **`--http-01-port PORT`**, **`--http-01-address ADDRESS`**\
  Where that server listens. The authority always asks at port 80, so another port is for what hands requests on.

- **`-a`**, **`--authenticator NAME`**\
  What answers, by its name: nginx, apache, webroot, standalone, manual, or one of those whose names begin with dns, below.

- **`--preferred-challenges KINDS`**\
  The kinds of challenge to take, the best first, with commas between them: http, dns, or both. manual can do both, and takes http if nothing is said.

- **`--debug-challenges`**\
  Wait for Enter once the answers are in place. With `-v`, show them.

- **`--authenticators`**, **`--installers`**\
  What plugins lists.

### Challenges by hand

- **`--manual`**\
  Show each file or record that has to be there, and wait for Enter until you have put it there. A certificate that was made so is not renewed by itself, as nobody is there to do it.

- **`--manual-auth-hook COMMAND`**\
  Run COMMAND in a shell for each challenge in place of the question, so that renew can do it alone. It finds the name in `CERTBOT_DOMAIN` and the text in `CERTBOT_VALIDATION`. For a file, `CERTBOT_TOKEN` has its name. `CERTBOT_REMAINING_CHALLENGES` says how many more come, and `CERTBOT_ALL_DOMAINS` has all names, with commas between them. The authority looks once the last COMMAND has ended, so that one has to wait until the servers of the DNS have the record.

- **`--manual-cleanup-hook COMMAND`**\
  Run COMMAND for each challenge afterwards. It has the same variables, and in `CERTBOT_AUTH_OUTPUT` what the other one printed.

### Challenges in the DNS

Each of these puts the TXT records there, waits, and takes them away again. It takes away what it has added, and no other record.

- **`--dns-rfc2136`**, **`--dns-rfc2136-credentials FILE`**\
  Updates of a name server such as BIND, Knot, or PowerDNS (RFC 2136), signed with a key that it knows (RFC 8945). FILE has the address of the server in `dns_rfc2136_server`, the name of the key in `dns_rfc2136_name`, and the key itself in `dns_rfc2136_secret`. `dns_rfc2136_algorithm` says the kind of the key (default HMAC-MD5; use HMAC-SHA256 or HMAC-SHA512), `dns_rfc2136_port` the port (default 53), and `"dns_rfc2136_sign_query = true"` signs also the questions for the zone.

- **`--dns-cloudflare`**, **`--dns-cloudflare-credentials FILE`**\
  Cloudflare. FILE has `dns_cloudflare_api_token`, a token with the permission Zone:DNS:Edit for the zones, or `dns_cloudflare_email` and `dns_cloudflare_api_key`, which can do everything in the account.

- **`--dns-route53`**\
  Amazon Route 53. The credentials come from `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, and `AWS_SESSION_TOKEN`, then from the profile of `AWS_PROFILE` in `~/.aws/credentials` and `~/.aws/config`, and then from the role of the container or the machine. They need the permissions route53:ListHostedZones, route53:ListResourceRecordSets, route53:ChangeResourceRecordSets, and route53:GetChange. The records of a name change together there, so waxseal reads them first, and those of others stay.

- **`--dns-google`**, **`--dns-google-credentials FILE`**, **`--dns-google-project ID`**\
  Google Cloud DNS. FILE is the JSON file of a service account. Without it, `GOOGLE_APPLICATION_CREDENTIALS` names one, then comes that of gcloud in `~/.config/gcloud`, and then the service account of the machine. ID is the project with the zones, if it is another one. The account needs the role DNS Administrator, or the permissions dns.managedZones.list, dns.changes.create, dns.changes.get, and those to list, create, update, and delete dns.resourceRecordSets.

- **`--dns-desec`**, **`--dns-desec-credentials FILE`**\
  deSEC. FILE has `dns_desec_token`. If that token has policies, they have to let it write the TXT records of these names.

- **`--dns-infomaniak`**, **`--dns-infomaniak-credentials FILE`**\
  Infomaniak. FILE has `dns_infomaniak_token`.

- **`--dns-digitalocean`**, **`--dns-digitalocean-credentials FILE`**\
  DigitalOcean. FILE has `dns_digitalocean_token`, a token that can read domains, and create and delete their records.

- **`--dns-dnsimple`**, **`--dns-dnsimple-credentials FILE`**\
  DNSimple. FILE has `dns_dnsimple_token`, the token of an account or of a user.

- **`--dns-dnsmadeeasy`**, **`--dns-dnsmadeeasy-credentials FILE`**\
  DNS Made Easy. FILE has `dns_dnsmadeeasy_api_key` and `dns_dnsmadeeasy_secret_key`. The clock of this machine has to be right to within 30 seconds, as each request has the time in it.

- **`--dns-gehirn`**, **`--dns-gehirn-credentials FILE`**\
  Gehirn Infrastructure Services. FILE has `dns_gehirn_api_token` and `dns_gehirn_api_secret`. The records go into the version of the zone that is in use.

- **`--dns-linode`**, **`--dns-linode-credentials FILE`**\
  Linode. FILE has `dns_linode_key`, a token that can read and write domains.

- **`--dns-luadns`**, **`--dns-luadns-credentials FILE`**\
  LuaDNS. FILE has `dns_luadns_email` and `dns_luadns_token`.

- **`--dns-nsone`**, **`--dns-nsone-credentials FILE`**\
  NS1. FILE has `dns_nsone_api_key`, a key that can manage zones.

- **`--dns-ovh`**, **`--dns-ovh-credentials FILE`**\
  OVH. FILE has `dns_ovh_endpoint`, `dns_ovh_application_key`, `dns_ovh_application_secret`, and `dns_ovh_consumer_key`. The endpoint is ovh-eu, ovh-ca, ovh-us, soyoustart-eu, soyoustart-ca, kimsufi-eu, or kimsufi-ca. The consumer key has to allow GET, POST, and DELETE below /domain/zone/.

- **`--dns-sakuracloud`**, **`--dns-sakuracloud-credentials FILE`**\
  Sakura Cloud. FILE has `dns_sakuracloud_api_token` and `dns_sakuracloud_api_secret`.

- **`--dns-standalone`**\
  A small name server of waxseal's own, on port 53, that runs until the authority has asked. An NS record has to lead there: with `"_acme-challenge.example.com. NS this-machine.example.com."` the rest of the zone can stay where it is.

- **`--dns-standalone-address ADDRESS`**, **`--dns-standalone-ipv6-address ADDRESS`**, **`--dns-standalone-port PORT`**\
  Where that server listens (default 0.0.0.0, ::, and 53).

- **`--dns-PROVIDER-propagation-seconds SECONDS`**\
  Wait this long before the authority looks, so that all name servers of the provider have the record. The default is 10 for cloudflare and digitalocean, 30 for dnsimple, gehirn, luadns, nsone, and ovh, 60 for dnsmadeeasy, google, and rfc2136, 80 for desec, 90 for sakuracloud, 120 for infomaniak and linode, and 0 for standalone. Route 53 says when it is done, and then waxseal goes on.

FILE has lines such as `"dns_cloudflare_api_token = TEXT"`. Whoever reads it can change your zones, so give it mode 600. waxseal warns if others can read it, and never shows what is in it. Its path goes into the settings of the certificate, and what is in it does not.

### Web servers

- **`--nginx`**, **`--apache`**\
  Answer the challenges through this web server and install the certificate there. With certonly, only the first.

- **`-i`**, **`--installer NAME`**\
  Install the certificate in apache or nginx, when something else answers the challenges, as in `"-a dns-rfc2136 -i nginx"`.

- **`--configurator NAME`**\
  The same as `--NAME`: one plug-in for both.

- **`--redirect`**, **`--no-redirect`**\
  Send whoever asks for HTTP to HTTPS, or do not. run and install do so if neither is there, and enhance does not.

- **`--hsts`**\
  Add the header Strict-Transport-Security with a time of one year. Browsers then use only HTTPS for the site, so be sure that it stays there.

- **`--auto-hsts`**\
  The same header, for Apache only, with a time that begins with one minute, so that a mistake is over soon. Each renew that comes two days or more after the last step makes it longer, without a new certificate too: 5 minutes, 15 minutes, 1 hour, 6 hours, 12 hours, and 1 day. The first new certificate behind the last of them makes it a year. The time grows only while the certificate renews itself: not with `--no-autorenew`, not after a renewal that failed, and not where one was due and did not happen. Where a virtual host was changed by hand and no longer has the header, the others go on, and renew ends with a failure that names it. A comment in the virtual host and the file `.pluginstorage.json` of the configuration folder hold the state, as those of the original do. Where the header is there already, or together with `--hsts`, this is an error.

- **`--uir`**\
  Add the header "Content-Security-Policy: upgrade-insecure-requests", for Apache only.

- **`--staple-ocsp`**\
  Have the server send along what the authority's OCSP server says about the certificate.

- **`--https-port PORT`**\
  The port that a site without TLS gets for it (default 443).

- **`--checkpoints N`**\
  How many changes rollback takes back (default 1). run makes one for the certificate, and one for each thing that it adds.

- **`--nginx-ctl PROGRAM`**, **`--nginx-server-root FOLDER`**, **`--nginx-sleep-seconds N`**\
  The program (default nginx, or teapot where nginx is not there), the folder with nginx.conf (default `/etc/nginx`), and how long the server has to take new settings before waxseal goes on (default 1).

- **`--apache-ctl PROGRAM`**, **`--apache-server-root FOLDER`**\
  The control program (default apache2ctl, or else apachectl), and the folder with the settings (default `/etc/apache2`).

- **`--apache-vhost-root FOLDER`**, **`--apache-le-vhost-ext TEXT`**\
  Where the files of new sites go (default beside the old ones), and how their names end (default `-le-ssl.conf`).

- **`--apache-handle-modules YES`**, **`--apache-handle-sites YES`**\
  Whether waxseal turns on the modules that it needs and the sites that it makes, with links as a2enmod(8) and a2ensite(8) make them (default true). Without the first, a module that is missing is an error. Without the second, a new site goes into the file of the old one.

- **`--apache-challenge-location FOLDER`**\
  Accepted. What a challenge needs goes into the files of the sites, and nowhere else.

### Hooks

- **`--pre-hook COMMAND`**\
  Run COMMAND in a shell before the first certificate of the run is asked for, for example to stop a web server. It runs only if one is due.

- **`--post-hook COMMAND`**\
  Run COMMAND after the last one, also if that failed or a signal ended the run.

- **`--deploy-hook COMMAND`**\
  Run COMMAND for each new certificate. `RENEWED_LINEAGE` has its folder, such as `/etc/letsencrypt/live/example.com`, and `RENEWED_DOMAINS` its names, with spaces between them. A web server needs this to take on the new certificate. Name a program by its whole path: a renewal from [cron(8)](cron.md) looks for it only in the folders of cron's PATH, which often lacks `/usr/sbin`, and with `-q` only the log says that it was not found.

- **`--renew-hook COMMAND`**\
  The same, but a certificate that is new here does not run COMMAND. Only its renewals do. Both options set the same hook, so they cannot name two commands.

- **`--run-deploy-hooks`**\
  Run the deploy hooks also with `--dry-run` and reconfigure, for a certificate that is there already.

- **`--no-directory-hooks`**\
  Leave out the hooks in the folder renewal-hooks.

- **`--disable-hook-validation`**\
  Do not look whether the commands exist.

The hooks go into the settings of the certificate. A hook that fails is reported, and the certificate stays. A command that is not in PATH is also looked for in `/usr/sbin`, `/usr/local/bin`, and `/usr/local/sbin`, but only in the run that has the option. A later renewal by [cron(8)](cron.md) has the short PATH of cron, so give a command there with its whole path.

### The account

- **`--agree-tos`**\
  Agree to the terms of the authority.

- **`-m`**, **`--email ADDRESSES`**\
  Where the authority can reach you, with commas between them. It goes to the authority alone.

- **`--register-unsafely-without-email`**\
  Make an account without an address.

- **`--no-eff-email`**\
  Give the address to nobody else. waxseal never does.

- **`--account ID`**\
  Use this account if there are several.

- **`--eab-kid ID`**, **`--eab-hmac-key KEY`**\
  Tie the new account to one that you have with the authority. Both are needed.

### The server

- **`--server URL`**\
  The directory of the ACME server (default `https://acme-v02.api.letsencrypt.org/directory`). An address that begins with http:// has to be on this machine.

- **`--staging`**, **`--test-cert`**\
  Use the test server of Let's Encrypt. Browsers do not trust its certificates.

- **`--dry-run`**\
  Go through certonly or renew with the test server of Let's Encrypt, and save nothing. Try this first, because the real server limits failures. A certificate of another authority is tested there too unless `--server` names its own, so give that option if Let's Encrypt is not to see the names.

- **`--break-my-certs`**\
  Let a test server replace a real certificate.

- **`--no-verify-ssl`**\
  Do not check the certificate of the server, or that of a proxy.

- **`--issuance-timeout SECONDS`**\
  How long to wait for the certificate once all challenges are done (default 90). For the challenges, waxseal waits up to 90 seconds more.

- **`--user-agent TEXT`**, **`--user-agent-comment TEXT`**\
  What to call this program in its requests, or what to add to the usual name.

### How to revoke

- **`--reason REASON`**\
  unspecified, keycompromise, affiliationchanged, superseded, or cessationofoperation.

- **`--delete-after-revoke`**, **`--no-delete-after-revoke`**\
  Delete the files afterwards, or keep them, without a question.

### Files and folders

- **`--config-dir FOLDER`**, **`--work-dir FOLDER`**, **`--logs-dir FOLDER`**\
  Use these in place of `/etc/letsencrypt`, `/var/lib/letsencrypt`, and `/var/log/letsencrypt`. With all three, no rights of root are needed for them.

- **`--cert-path FILE`**, **`--key-path FILE`**\
  The certificate to revoke, and its key, which can revoke it in place of the account.

- **`--chain-path FILE`**, **`--fullchain-path FILE`**\
  With `--csr`, where the other files go.

- **`--strict-permissions`**\
  Stop if one of the three folders belongs to somebody else, or if others can write to it.

## Subcommands

- **`run`**\
  Get a certificate, or take the one that is there and not due, and install it in a web server. This is what waxseal does without a subcommand.

- **`install`**\
  Install the certificate of `--cert-name`. With `--key-path` and `--fullchain-path`, install these files for the names of `-d` instead.

- **`enhance`**\
  Add what `--redirect`, `--hsts`, `--auto-hsts`, `--uir`, and `--staple-ocsp` ask for to the sites that have the certificate of `--cert-name`.

- **`rollback`**\
  Take the last change of the settings of a web server back, or the last ones with `--checkpoints`.

- **`certonly`**\
  Get a certificate for the names of `-d`. If there is one for the same names, ask whether to renew it.

- **`renew`**\
  Renew each certificate that is due, with the settings that it was made with, or only the one of `--cert-name`. Options given here also go into the settings of what is renewed.

- **`certificates`**\
  List the certificates, their names, and when they end.

- **`delete`**\
  Delete the certificate of `--cert-name` with its key and its settings. Without the option, ask which. Files that waxseal did not make stay with their folder, and so does a folder that another certificate uses.

- **`revoke`**\
  Tell the authority that the certificate of `--cert-name` or `--cert-path` is not to be trusted any more, and offer to delete it.

- **`reconfigure`**\
  Change how the certificate of `--cert-name` is renewed: its plug-in, its folders, its hooks, and the kind of its key. A renewal that saves nothing shows first whether the new settings work. It goes to the authority that the certificate is from, and for one of Let's Encrypt to that authority's test server.

- **`register`**, **`update_account`**, **`show_account`**, **`unregister`**\
  Make an account with the authority, change its address for mail, show it, or end it. certonly makes an account by itself if there is none.

- **`plugins`**\
  List what can answer the challenges and install certificates.

## Web servers

A site gets a certificate by its names: `server_name` in nginx and teapot, ServerName and ServerAlias in Apache. waxseal finds the site as the server does for a request with that name. A name that starts with \*. is for each site with a name that it covers. Without `-d`, waxseal shows all names of the sites and asks.

In nginx and teapot, a server without TLS gets an address for it, the two files of the certificate, and the settings of options-ssl-nginx.conf. If it has settings for TLS of its own, these stay, and it gets none of that file. For a redirect, its address for HTTP moves to a server of its own behind it. Where a server also has names that the certificate is not for, they are answered as before. A name without a server gets a copy of the server that has `default_server`, if there is one.

In Apache, a virtual host without TLS stays, and gets a copy with TLS and the settings of options-ssl-apache.conf, in a file beside its own. A redirect in the old host that sends everybody to HTTPS is left out of the copy. Then the old host sends everybody to the new one, after its own rewrites. Where it has rules for rewrites that do not run, as with "RewriteEngine off", the redirect comes ahead of them, and they still do not run. A virtual host that does not say whether its rules run goes by the RewriteEngine outside of all virtual hosts, as Apache itself has it. The new file has the mode, the owner, and the group of the old one.

A file that is there already, and gets text of another one, keeps its owner and its group. If fewer users may read that other file, its mode is made as strict, and stays so when the change is taken back. If it belongs to another user, who may not read that text, the run stops and says so.

What waxseal adds to nginx ends with "# managed by Certbot", as with the original, so each of the two knows what the other wrote. All else in the files stays as it is, with its comments and its blanks. A file that a server includes stays too: if something in it has to change, the server gets its contents instead, so nothing changes for others that include it.

The two files with settings for TLS are in `/etc/letsencrypt`. They allow TLS 1.2 and 1.3, with the ciphers that Mozilla recommends for most sites. waxseal writes each once, and never changes it afterwards.

Each change is made so that a mistake cannot stop the server. First, the server checks the settings as they are, and an error there ends the run. Then waxseal copies the files that it is about to change, changes them, has the server check them, and has it read them. If the server refuses them, the old files come back. So they do after a challenge, and at the next run if one was cut off. The copies are in `/var/lib/letsencrypt/changes`, and rollback goes back to them. It takes back the changes of waxseal and not those of the original. The copies go once the server has taken the old settings. If it does not take them, the new ones come back.

Beside each copy is a checksum of what waxseal wrote. A file that somebody changed or deleted since stays as it is, whatever is taken back. The copy of what was there before stays too, in a folder whose name begins with "left-", and a message names both.

## When a certificate is due

A certificate is due once 30 days are left, or a third of its life, or half of a life of at most 10 days, whichever comes first. Before that, renew asks the authority whether it wants the certificate renewed early (RFC 9773), for example because it has to revoke it. The line `renew_before_expiry` in its settings, such as `"renew_before_expiry = 10 days"`, takes the place of the 30 days. A certificate that lives for less than 30 days needs that line, or each run renews it.

Have [cron(8)](cron.md) or another service run `"waxseal renew -q"` once or twice a day. It ends without a word if nothing is due.

## Files

In `/etc/letsencrypt`:

- **`cli.ini`**\
  Options for each run: a line "key-type = rsa" or "agree-tos = true" for each, without the hyphens in front. The command line wins, then the file of `-c`, then letsencrypt/cli.ini in `$XDG_CONFIG_HOME` or `~/.config`, and then this file.

- **`live/NAME/`**\
  privkey.pem, the key; cert.pem, the certificate; chain.pem, those of the authority; and fullchain.pem, both together. They are links to the newest files in archive/NAME, where the older ones stay.

- **`renewal/NAME.conf`**\
  The settings of a certificate.

- **`options-ssl-nginx.conf`**, **`options-ssl-apache.conf`**\
  The settings for TLS of the sites that got a certificate.

- **`renewal-hooks/pre/`**, **`deploy/`**, **`post/`**\
  Programs that renew runs like those of the options, in the order of their names. They need the right to be executed.

- **`accounts/`**\
  The accounts and their keys, for each server.

Other users can go into none of accounts, archive, and live. The keys have mode 600. To let another user read a key, give a group the right to these folders and to the key. A renewal keeps the group and the mode of the key. If waxseal has no right to give a file to that group, the new key has mode 600.

The log is `/var/log/letsencrypt/letsencrypt.log`. It has what was sent and received, but no keys.

A new certificate is complete on the disk before the links change, and they change together, so a run that is cut off at any moment leaves the old certificate in use, or the new one. Only one run at a time works in the same folders. A second one ends with an error.

## Environment

- **`REQUESTS_CA_BUNDLE`**, **`CURL_CA_BUNDLE`**\
  A file or a folder with the certificates to trust, in place of the system's. An authority inside of a company may need it.

- **`https_proxy`**, **`http_proxy`**, **`all_proxy`**, **`no_proxy`**\
  The proxy for requests to the authority, as `http://NAME:PASSWORD@HOST:PORT`. With https:// in front, waxseal speaks TLS to the proxy too, and checks its certificate before it sends the password. Another kind of proxy is an error.

## Exit status

0 if all went well or nothing was due, 1 for an error, and 2 for a mistake in the options.

## Limits

The plug-ins for DigitalOcean, DNSimple, DNS Made Easy, Gehirn, Linode, LuaDNS, NS1, OVH, and Sakura Cloud follow what each of these providers says about its interface. They have been tested with a stand-in for each, and not yet with the providers themselves. For any other provider, `--manual-auth-hook` can run a command of yours. `--dns-route53` cannot take on a role, sign in with SSO, or run a `credential_process` by itself: put the credentials into the environment with "aws configure export-credentials". Where the TXT records of a name have a routing policy, or are an alias of another name, it changes none of them and stops. `--dns-google` takes those of a service account, of a user, and of a machine of Google's, and none of another cloud.

In Apache, a virtual host whose own rewrites are off can take those from outside of it with InheritBefore or InheritDownBefore. These would begin to run with a rule of waxseal's, ahead of everything that could stop them, so there it stops too, and says what to change.

Route 53, Google, and Sakura Cloud refuse a change if the records of the name are no longer those that waxseal read, and it reads them again. deSEC, Gehirn, and NS1 have no such condition: waxseal looks whether its own record is there after each change, but if somebody else changes the TXT records of the same name in the very moment between its question and its change, that other change can be lost. With Gehirn and NS1, it reads the records again right before a change, and looks behind it whether all that was there before still is, and puts back once what is missing. Even so, a change by somebody else in the same second can be lost.

Refused are `--apache-enmod`, `--apache-dismod`, `--apache-bin`, `--apache-logs-root`, `--debug`, `--init`, `--prepare`, and `--eff-email`.

Where no virtual host of Apache has a name, waxseal does not ask which one to take. Give one of them a ServerName or a ServerAlias. The settings of virtual hosts that a macro makes are not looked at.

certificates shows when a certificate ends. It does not check that the authority's certificate signed it or that the key fits, as the original does. It does not ask the authority whether it was revoked.

In a file in renewal/, %(NAME)s in a value stands for the value of the setting NAME in the original. Here it is only text. So a certificate whose paths are written that way counts as broken: certificates reports its file, renew leaves it out and fails, and the original lists and renews it.

## Differences

waxseal calls itself waxseal in its requests. It asks whether to renew early, which the original 4.0.0 does not. If the server is busy and names a short wait, it tries again by itself, and at a limit it says when to come back.

The links of a certificate change at once, by an exchange of folders. Then the old folder gets the new links too and comes back, so that a container that has live/NAME mounted finds them there. Where the system has no such exchange, or where the folder has other files, they change one after another, and the next renewal mends what a run that was cut off left.

delete takes away only what waxseal made. Settings whose `archive_dir` is not the folder of the files in use are reported as broken.

`--csr` leaves a file that is there and puts the new one beside it, under a name with a number.

revoke `--cert-path` takes any certificate, also one that is not in use here, and offers to delete only one that is.

If the settings of a renewal name no size or curve, the new key is like the last one.

INT, TERM, and HUP end a run after it has taken its files away and run its post-hooks.

A certificate name with a slash in it is refused before anything is sent.

Of two `--preferred-challenges`, only the last one is checked. A deploy hook in the settings of a certificate gives way to a `--renew-hook` on the command line. `--issuance-timeout` 0 counts as one second.

In the settings of nginx, waxseal writes no blank lines, no ipv6only, and no `ssl_dhparam`: its settings for TLS have no cipher that needs it. rollback needs no option that names the web server, and saved changes are in a folder of its own.

`--dns-desec`, `--dns-infomaniak`, and `--dns-standalone` are options here. The original has these plug-ins as `"-a dns-desec"` and so on, which works here too.

## Related

[teapot(8)](teapot.md), [teapot.conf(5)](teapot.conf.5.md), [cron(8)](cron.md), crontab(5), [curl(1)](curl.md)

[Manual page](../../userland/man/pages/man1/waxseal.1) · [All commands](README.md)
