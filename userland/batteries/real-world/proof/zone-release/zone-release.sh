#!/bin/bash
# Unpack a time zone release, and count the zones each area file defines.
set -euo pipefail
base=https://data.iana.org/time-zones/releases
curl -fsSL "$base/tzdata$1.tar.gz" | tee release.tar.gz | tar -xzf - africa asia europe NEWS
wget -q "$base/tzdata$1.tar.gz.asc"
sha256sum release.tar.gz
awk '$1 == "Zone" { print FILENAME }' africa asia europe | sort | uniq -c | sort -rn
sed -n 1,3p NEWS
grep -c '^-----' "tzdata$1.tar.gz.asc"
