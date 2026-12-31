#!/bin/sh
# A few messages and a service, for journalctl and for the last lines of `systemctl status`.
[ -e /srv/journal-is-there ] && exit
cat > /etc/systemd/system/lab-talks.service <<'E'
[Service]
ExecStart=/bin/sh -c 'for i in $(seq 12); do echo "line $i"; done; echo "<3>it is an error"; printf "two\nlines\n"; exec sleep 9999'
E
systemctl daemon-reload && systemctl start lab-talks
logger -t lab-one -p user.warning 'a warning with an umlaut: ü'
logger -t lab-one -p daemon.err 'an error'
logger -t lab-two -i 'with a PID'
systemd-cat -t lab-two -p debug printf 'debug\n'
journalctl --sync
# What another machine has left here, which only --merge takes, and what has another name below /run.
cat > /srv/others <<'E'
own=$(find /run/log/journal /var/log/journal -name system.journal | head -1)
for place in /run/log/journal /var/log/journal; do
  other=$place/0123456789abcdef0123456789abcdef
  mkdir -p "$other" "$other.elsewhere"
  for n in 1 2 3; do
    cp "$own" "$other/system@0000000000000000000000000000000$n-000000000000000$n-000000000000000$n.journal"
  done
done
E
: > /srv/journal-is-there
