<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/waxseal.1. Do not edit it by hand. -->

# waxseal

Get, renew, and revoke certificates for web sites, compatible with Certbot.

Compared with **Certbot 4.0.0**, the version in Debian 13, in all of its [87 test cases](../../userland/waxseal/suite).

> [!NOTE]
> **What's missing:** Plug-ins for nginx, Apache, and DNS, and so certificates for names with `*`. Challenges that you answer by hand (`--manual`). [Limits](#limits) and [Differences](#differences) have more.

> [!WARNING]
> This program has had no outside audit. It writes no key to a log. The names of the files that it puts below the webroot come from the server, and it takes only letters, digits, hyphens, and underscores in them. The owner of the webroot can change it while root runs waxseal, so nothing that is there gets another owner or another mode. A certificate whose names are not those that were asked for is refused.
>
> What a hook does, it does with the rights of waxseal. Only root should be able to write to `/etc/letsencrypt`.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Subcommands](#subcommands) · [When a certificate is due](#when-a-certificate-is-due) · [Files](#files) · [Environment](#environment) · [Exit status](#exit-status) · [Limits](#limits) · [Differences](#differences) · [Related](#related)

## Examples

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
waxseal certonly {--webroot -w FOLDER | --standalone} -d NAME ...
waxseal renew [-q]
waxseal SUBCOMMAND [OPTION]...
```

waxseal is a drop-in clean-room reimplementation, compatible with the configuration and commands of Certbot: the Wonderland equivalent of Certbot. Certbot is a trademark of the Electronic Frontier Foundation, and Wonderland is not affiliated with the foundation or endorsed by it.

waxseal gets certificates from an authority that speaks ACME (RFC 8555), such as Let's Encrypt, and renews them before they end. The authority gives one to whoever controls the names in it. To see that, it asks each name for a file at port 80, at `http://NAME/.well-known/acme-challenge/TOKEN`, and waxseal sees to it that the right answer is there. So every name has to lead to this machine from the internet.

A web server that already runs can give the answer with `--webroot`, and where none runs, `--standalone` starts a small one that ends with the command. The certificate is then in `/etc/letsencrypt/live/NAME/fullchain.pem` and its key in `/etc/letsencrypt/live/NAME/privkey.pem`, for the settings of the web server. waxseal changes no settings of a web server.

waxseal remembers how it got each certificate, so that "waxseal renew" can do it again. Its folders and settings are those of the original, and either program can go on with what the other made.

Where scripts call it certbot, make a link of that name: ln `-s` waxseal certbot, or `--original-names` of scripts/install.sh. What begins with the name of the command, and the commands in its advice, then say certbot, and `--version` prints "certbot: waxseal (Wonderland) VERSION, compatible with certbot 4.0.0". Messages say Certbot where those of the original do: that a second run is not possible, that there is no plug-in for a web server, that names were not authenticated, and where more details are. Help, what is said of a missing option, and other messages of this program's own say waxseal.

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
  Change no settings of a web server at a renewal. waxseal never does.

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
  webroot or standalone.

- **`--preferred-challenges KINDS`**\
  The kinds of challenge to take. http is the only one here.

- **`--debug-challenges`**\
  Wait for Enter once the answers are in place. With `-v`, show them.

- **`--authenticators`**, **`--installers`**\
  What plugins lists.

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
  List what can answer the challenges.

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

There are no plug-ins but webroot and standalone. `--nginx`, `--apache`, `--manual`, `--manual-auth-hook`, `--manual-cleanup-hook`, `--configurator`, `--installer`, and the options that begin with `--dns` are refused. So there are no certificates for names with \*, which need a DNS challenge.

With no plug-in for a web server, run, install, enhance, and rollback only say so, and `--redirect`, `--no-redirect`, `--hsts`, `--auto-hsts`, `--uir`, `--staple-ocsp`, `--https-port`, and `--checkpoints` are refused. So are `--debug`, `--init`, `--prepare`, and `--eff-email`.

certificates shows when a certificate ends. It does not check that the authority's certificate signed it or that the key fits, as the original does. It does not ask the authority whether it was revoked.

In a file in renewal/, %(NAME)s in a value stands for the value of the setting NAME in the original. Here it is only text. So a certificate whose paths are written that way counts as broken: certificates reports its file, renew leaves it out and fails, and the original lists and renews it.

## Differences

waxseal calls itself waxseal in its requests. It asks whether to renew early, which the original 4.0.0 does not. If the server is busy and names a short wait, it tries again by itself, and at a limit it says when to come back.

The links of a certificate change at once, by an exchange of folders. Then the old folder gets the new links too and comes back, so that a container that has live/NAME mounted finds them there. Where the system has no such exchange, or where the folder has other files, they change one after another, and the next renewal mends what a run that was cut off left. In the original, they always change one after another.

delete takes away only what waxseal made. The original deletes the whole folder that `archive_dir` names in the settings, with whatever else is in it. Here, settings whose `archive_dir` is not the folder of the files in use are reported as broken.

`--csr` leaves a file that is there and puts the new one beside it, under a name with a number. The original stops with an error.

revoke `--cert-path` takes any certificate, and offers to delete only one that is in use here. The original refuses a file that is not part of a certificate that it has.

The original gives the settings of a renewal a default size or curve if they name none. Here, the new key is like the last one.

INT, TERM, and HUP end a run after it has taken its files away and run its post-hooks. The original dies of TERM and of HUP.

Its folders are never deleted when a certificate name has a slash in it, because such a name is refused before anything is sent.

Of two `--preferred-challenges`, only the last one is checked. The original checks both. A deploy hook in the settings of a certificate gives way to a `--renew-hook` on the command line, where the original stops with an error. `--issuance-timeout` 0 counts as one second, and always fails in the original.

The original advertises for donations after each new certificate. This program does not.

## Related

[teapot(8)](teapot.md), [cron(8)](cron.md), crontab(5), [curl(1)](curl.md)

[Manual page](../../userland/man/pages/man1/waxseal.1) · [All commands](README.md)
