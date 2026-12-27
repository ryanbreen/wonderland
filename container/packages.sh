#!/bin/sh
# packages.sh TABLE: the packages of Debian that have the originals, one per line, from
# scripts/debian-stable.tsv. Runs while the image is built.
set -eu

# Two packages of the table cannot be installed beside another one of it. install.py unpacks them
# without installing them, for the names in brackets: cronie beside cron (crond and cronnext), and
# iputils-ping beside inetutils-ping (ping6). sudo-ldap is sudo once more, and publicsuffix is data.
awk -F '\t' '
    $1 == "package" && $3 !~ /^(cronie|iputils-ping|sudo-ldap|publicsuffix)$/ { print $3 }
' "$1"
