#!/bin/sh
# Keep a copy of a file up to date, and check one that is not there.
url=$1
wget -N "$url"
wget -N "$url"
wget -S --spider "$url"
wget -q -O - "$url" | wc -l
wget "$url.missing"
echo "the last wget ended with $?"
