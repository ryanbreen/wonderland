#!/bin/sh
# Units for the comparison with systemd. Each shows something that a list, status, or show has to tell.
set -u
# What an earlier list has left.
systemctl stop 'lab*' 'f-*' 'w-*' lab.target w-iso.target
systemctl kill -s KILL 'lab*' 'f-*' 'w-*'
find /etc/systemd /run/systemd/system -name '*.service.d' -prune -o -type l \
  \( -name 'lab*' -o -name 'f-*' -o -name 'w-*' -o -name default.target \) -exec rm -f {} +
rm -rf /etc/systemd/system.control /run/systemd/system.control /home/lab/.config/systemd/user \
  /etc/systemd/system/lab*.d /etc/systemd/system/lab*.service
systemctl daemon-reload
systemctl start graphical.target
systemctl reset-failed
U=/etc/systemd/system
mkdir -p /usr/lib/systemd/system /srv/lab
V=/usr/lib/systemd/system
w() { cat > "$1"; }
w $V/lab-simple.service <<'E'
[Unit]
Description=A lab service
Documentation=man:cron(8) https://example.com/lab

[Service]
ExecStart=/bin/sh -c 'echo started; echo "<3>bad thing" ; exec sleep 100000'
ExecReload=/bin/true
StatusText=x

[Install]
WantedBy=multi-user.target
Alias=lab-alias.service
E
w $V/lab-forking.service <<'E'
[Unit]
Description=Two processes
After=lab-simple.service
Wants=lab-simple.service

[Service]
Type=simple
Environment="A=b c" D=e
ExecStartPre=/bin/true
ExecStart=/bin/sh -c 'sleep 77777 & sleep 88888 & wait'
ExecStop=/bin/echo stopping
ExecStopPost=-/bin/false
Restart=on-failure
MemoryMax=100M
CPUQuota=50%
LimitNOFILE=1000:2000

[Install]
WantedBy=multi-user.target
E
w $V/lab-notify.service <<'E'
[Unit]
Description=It tells its state

[Service]
Type=notify
NotifyAccess=all
ExecStart=/bin/sh -c 'systemd-notify --ready --status="All is well: 3 clients"; exec sleep 99999'
E
w $V/lab-fail.service <<'E'
[Unit]
Description=It fails

[Service]
ExecStart=/bin/sh -c 'echo out; echo err >&2; exit 3'

[Install]
WantedBy=multi-user.target
E
w $V/lab-signal.service <<'E'
[Service]
ExecStart=/bin/sh -c 'kill -9 $$$$'
E
w $V/lab-oneshot.service <<'E'
[Unit]
Description=Once
ConditionPathExists=/nowhere

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/bin/true
ExecStart=/bin/echo two
E
w $V/lab-once.service <<'E'
[Unit]
Description=Once, and done

[Service]
Type=oneshot
ExecStart=/bin/echo done
E
w $V/lab-timed.service <<'E'
[Unit]
Description=What the timer starts

[Service]
Type=oneshot
ExecStart=/bin/echo tick
E
w $V/lab-timed.timer <<'E'
[Unit]
Description=A lab timer

[Timer]
OnCalendar=daily
OnBootSec=3h
Persistent=yes

[Install]
WantedBy=timers.target
E
w $V/lab-sock.socket <<'E'
[Unit]
Description=A lab socket

[Socket]
ListenStream=/run/lab.sock
ListenStream=127.0.0.1:7788
ListenDatagram=/run/lab.dgram

[Install]
WantedBy=sockets.target
E
w $V/lab-sock.service <<'E'
[Service]
ExecStart=/bin/sleep 9999
E
w $V/lab-path.path <<'E'
[Path]
PathExists=/srv/lab/go
DirectoryNotEmpty=/srv/lab/in

[Install]
WantedBy=paths.target
E
w $V/lab-path.service <<'E'
[Service]
Type=oneshot
ExecStart=/bin/true
E
w $V/lab-t@.service <<'E'
[Unit]
Description=Instance %i of %p

[Service]
ExecStart=/bin/sleep 4444%i

[Install]
WantedBy=multi-user.target
DefaultInstance=1
E
w $V/lab-bad.service <<'E'
[Unit]
Description=No start

[Service]
Nonsense=1
E
w $V/lab-also.service <<'E'
[Service]
ExecStart=/bin/sleep 9

[Install]
Also=lab-timed.timer
E
w $V/lab-static.service <<'E'
[Unit]
Description=Nothing to install

[Service]
ExecStart=/bin/sleep 6666
E
w $V/lab.target <<'E'
[Unit]
Description=A lab target
Requires=lab-static.service
AllowIsolate=yes
E
mkdir -p $U/lab-simple.service.d
w $U/lab-simple.service.d/extra.conf <<'E'
[Service]
Nice=5
E
mkdir -p /home/lab/.config/systemd/user
w /home/lab/.config/systemd/user/mine.service <<'E'
[Unit]
Description=A user's own

[Service]
ExecStart=/bin/sleep 12345

[Install]
WantedBy=default.target
E
chown -R lab: /home/lab

# Ways to fail, to wait, and to hang on others.
u() { printf '%b' "$2" > "$V/$1"; }
u() { printf '%b' "$2" > $V/$1; }
u f-exit.service "[Service]\nType=oneshot\nExecStart=/bin/false\n"
u f-pre.service "[Service]\nExecStartPre=/bin/false\nExecStart=/bin/sleep 9\n"
u f-signal.service "[Service]\nType=oneshot\nExecStart=/bin/sh -c 'kill -9 \$\$\$\$'\n"
u f-core.service "[Service]\nType=oneshot\nLimitCORE=0\nExecStart=/bin/sh -c 'kill -ABRT \$\$\$\$'\n"
u f-time.service "[Service]\nType=notify\nTimeoutStartSec=1\nExecStart=/bin/sleep 99\n"
u f-proto.service "[Service]\nType=notify\nExecStart=/bin/true\n"
u f-dep.service "[Unit]\nRequires=f-exit.service\nAfter=f-exit.service\n[Service]\nExecStart=/bin/sleep 9\n"
u f-assert.service "[Unit]\nAssertPathExists=/nowhere\n[Service]\nExecStart=/bin/sleep 9\n"
u f-limit.service "[Unit]\nStartLimitBurst=1\nStartLimitIntervalSec=1h\n[Service]\nType=oneshot\nExecStart=/bin/true\n"
u f-missing.service "[Service]\nType=exec\nExecStart=/nowhere/x\n"
u f-user.service "[Service]\nType=exec\nUser=nobodyhere\nExecStart=/bin/sleep 9\n"
u f-env.service "[Service]\nEnvironmentFile=/nowhere/env\nExecStart=/bin/sleep 9\n"
u f-stop.service "[Service]\nExecStart=/bin/sleep 999\nExecStop=/bin/false\n"
u f-reload.service "[Service]\nExecStart=/bin/sleep 999\nExecReload=/bin/false\n"
u w-short.service "[Service]\nExecStart=/bin/sleep 1\n"
u w-fail.service "[Service]\nExecStart=/bin/sh -c 'sleep 1; exit 4'\n"
u w-manual.service "[Unit]\nRefuseManualStart=yes\nRefuseManualStop=yes\n[Service]\nExecStart=/bin/sleep 9\n"
u w-one.service "[Unit]\nConflicts=w-two.service\nWants=w-short.service\n[Service]\nExecStart=/bin/sleep 999\n"
u w-two.service "[Service]\nExecStart=/bin/sleep 999\n"
u w-slow.service "[Service]\nType=oneshot\nExecStart=/bin/sleep 20\n"
u w-iso.target "[Unit]\nAllowIsolate=yes\n"
u w-timer.timer "[Timer]\nOnActiveSec=1h\n[Install]\nWantedBy=timers.target\n"
u w-timer.service "[Service]\nExecStart=/bin/true\n[Install]\nWantedBy=multi-user.target\n"
u w-dirs.service "[Service]\nType=oneshot\nExecStart=/bin/true\nStateDirectory=w-dirs\nCacheDirectory=w-dirs\n[Install]\nWantedBy=multi-user.target\n"
u w-mounts.service "[Service]\nExecStart=/bin/sleep 9999\nPrivateMounts=yes\n"
u w-bus.service "[Service]\nType=dbus\nBusName=org.freedesktop.locale1\nExecStart=/usr/lib/systemd/systemd-localed\n"
cat > /srv/editor <<'E'
#!/bin/sh
for file; do [ ! -e "$file" ] || sed -i '3i[Service]\nNice=3' "$file"; done
E
chmod 755 /srv/editor
systemctl daemon-reload
systemctl start lab-simple lab-forking lab-notify lab-timed.timer lab-sock.socket lab-path.path lab-t@1 lab-t@2 lab.target
systemctl start lab-fail lab-signal lab-oneshot lab-once
systemctl mask --quiet lab-signal.timer 2>/dev/null
systemctl enable lab-forking lab-t@7
loginctl enable-linger lab
runuser -u lab -- env XDG_RUNTIME_DIR=/run/user/1000 systemctl --user daemon-reload
