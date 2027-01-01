# waxseal cases

waxseal is our Certbot. The reference is certbot 4.0.0 of Debian 13 (`tools/bcapture/linux.Dockerfile`), and its
documentation is at [eff-certbot.readthedocs.io](https://eff-certbot.readthedocs.io/).

## The authority

A case whose name begins with `acme-` has a small authority beside it, on port 29494 of
loopback. It is `userland/crates/bu-fixture/src/acme.rs`, and no case goes anywhere else. It
checks each signature, nonce, and address as RFC 8555 asks, and issues certificates whose
dates are fixed: those for names that begin with `old` ended in 2020, and all others end in 2049.
The first word of a name also says what goes wrong. Challenges of `--standalone` are answered on port 29495,
and those of `--dns-standalone` on port 29496.

The fixtures `account`, `store`, `broken`, `half`, and `hooks` are folders that the reference made
with this authority. Their paths were made relative, the README files of the original were taken out, and
some parts were broken on purpose. The keys in them are for tests only, and no
real authority knows them.

In the fixture `web`, a script stands for the control program of nginx, and another for that of
Apache. They say that all is well, and Apache's tells which files and modules there are.

Keys, account names, and logs differ in each run, so the trees that the cases record are the links
in `live`, whose numbers tell which version is in use.

## Messages

The messages are the reference's own, on standard error and in its form, without the name of
the command in front. Whoever looks one up finds the same answers for both programs. Where the
reference calls itself Certbot, ours says waxseal. `userland/renamed.tsv` tells breplay so, and the goldens
keep what the reference wrote.

The cases written by hand have the words that differ, and `golden/ORACLE` says how: a usage text and
advice of our own, a log in `/tmp` that the reference names before it has its real one, and no appeal
for donations.

## Web servers and DNS providers

What waxseal writes into the settings of nginx and Apache was compared with what the original writes, in a container
with both servers, both programs, and an authority of our own: one server for several names,
several for one, redirects, `--hsts`, each step of `--auto-hsts`, `--uir`, stapling, and settings that end in an error. The
requests to each DNS provider went to a stand-in on loopback, which wrote them down, and the keys were
made up. Those to DigitalOcean, DNSimple, DNS Made Easy, Gehirn, Linode, LuaDNS, NS1, OVH, and Sakura
Cloud follow what each of them publishes about its interface, as Debian has no plug-in for these. No case
goes to a provider.

## Host tests

`cargo test -p waxseal` covers what neither shows: the example of RFC 7638, certificate
requests, settings files with quotes and comments, spans of time, the modes of all files,
the answers below a webroot and that they go away again, links in a webroot, what deletion and
revocation leave alone, settings that a renewal has to follow, a proxy that is reached over TLS,
and the advice at a limit. It also covers hooks that answer the challenges, the requests to each DNS provider with their signatures, the
settings of nginx and Apache before and after each change, what `rollback` puts back, a change that was
cut off, and settings that were damaged at random.
