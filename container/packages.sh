#!/bin/sh
# packages.sh TABLE: the packages of Debian that have the originals, one per line, from
# scripts/debian-stable.tsv. Runs while the image is built.
set -eu

# cronie cannot be installed beside cron. install.py unpacks it without installing it, for crond and
# cronnext. inetutils-ping and inetutils-traceroute have another ping and traceroute than the ones
# that ours follow, sudo-ldap is sudo once more, and publicsuffix is data.
awk -F '\t' '
    $1 == "package" && $3 !~ /^(cronie|inetutils-ping|inetutils-traceroute|sudo-ldap|publicsuffix)$/ { print $3 }
' "$1"
