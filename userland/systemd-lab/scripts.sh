#!/bin/sh
# Scripts of System V's init, for service.
w() { cat > "/etc/init.d/$1"; chmod 755 "/etc/init.d/$1"; }
w sv-words <<'E'
#!/bin/sh
echo "$0 has $# words"; for word; do echo "[$word]"; done
pwd; env | cut -d= -f1 | sort
E
w sv-stopped <<'E'
#!/bin/sh
echo "sv-stopped $1"; [ "$1" = status ] && exit 3; exit 0
E
w sv-usage <<'E'
#!/bin/sh
echo "Usage: sv-usage {start|stop}"; exit 2
E
w sv-fails <<'E'
#!/bin/sh
echo "sv-fails $1"; exit 5
E
w sv-line <<'E'
echo "no first line that names a shell: $1"
E
printf '[Service]\nExecStart=/bin/sleep 9999\nExecReload=/bin/true\n' > /etc/systemd/system/sv-unit.service
systemctl daemon-reload
