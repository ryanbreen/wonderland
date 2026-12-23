#!/usr/bin/env bash
# Asks the Wayback Machine for the snapshot of one address nearest to its save date.
# Prints a line: snapshot timestamp (or "none"), snapshot status, address.
# Prints nothing if the Wayback Machine does not answer, so the address is tried again on the next run.
url="$1"
stamp=$(date -u -d "@$2" +%Y%m%d 2>/dev/null || echo 20171231)
for try in 1 2 3; do
  body=$(curl -s -m 40 -A "bookmark-link-check/1.0" -G "https://archive.org/wayback/available" \
    --data-urlencode "url=$url" --data-urlencode "timestamp=$stamp" -w '\n%{http_code}' 2>/dev/null)
  code="${body##*$'\n'}"
  json="${body%$'\n'*}"
  if [ "$code" = "200" ] && [[ "$json" == *archived_snapshots* ]]; then
    # A snapshot timestamp has 14 digits; the 8-digit one is only the date we asked for, echoed back.
    snap=$(grep -o '"timestamp": *"[0-9]\{14\}"' <<<"$json" | grep -o '[0-9]\{14\}' | head -1)
    status=$(grep -o '"status": *"[0-9]*"' <<<"$json" | grep -o '[0-9]\{3\}' | head -1)
    printf '%s\t%s\t%s\n' "${snap:-none}" "${status:--}" "$url"
    sleep 0.7
    exit 0
  fi
  sleep $((try * 20))   # asked too fast, or the service is busy: wait and try again
done
