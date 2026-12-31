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
: > /srv/journal-is-there
