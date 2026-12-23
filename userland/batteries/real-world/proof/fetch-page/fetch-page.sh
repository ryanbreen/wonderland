#!/bin/sh
# Save a page with its server's date and headers, and say how the transfers went.
set -eu
url=$1
curl -sS -L -R -D headers.txt -o page.html \
    -w '%{http_code} %{content_type} %{size_download} %{num_redirects} %{http_version}\n' "$url"
curl -s -I "$url" | head -n 1
curl -L --compressed -H 'Accept: text/html' -A 'fetch-page/1.0' -o plain.html "$url"
wc -c < plain.html
