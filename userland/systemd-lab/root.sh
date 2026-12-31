#!/bin/sh
# A system that does not run, for --root.
R=/tmp/r; rm -rf $R; V=$R/usr/lib/systemd/system; E=$R/etc/systemd/system; mkdir -p $V $E $R/run/systemd/system $R/srv $R/etc/systemd/system-preset $R/usr/lib/systemd/system-preset
f() { printf '%b' "$2" > $1; }
S='[Service]\nExecStart=/bin/true\n'
f $V/web.service "[Unit]\nDescription=Web\n\n$S\n[Install]\nWantedBy=multi-user.target\nAlias=www.service http.service\n"
f $V/db.service "$S[Install]\nRequiredBy=web.service\nWantedBy=multi-user.target graphical.target\n"
f $V/up.service "$S[Install]\nUpheldBy=web.service\n"
f $V/plain.service "$S"
f $V/sock.socket "[Socket]\nListenStream=1\n[Install]\nWantedBy=sockets.target\nAlso=sock.service\n"
f $V/sock.service "$S[Install]\nAlso=sock.socket\n"
f $V/tty@.service "$S[Install]\nWantedBy=getty.target\nDefaultInstance=tty1\nAlias=term@.service\n"
f $V/inst@.service "$S[Install]\nWantedBy=getty.target\n"
f $V/user@.service "$S[Install]\nWantedBy=box@.target\n"
f $V/spec@.service "$S[Install]\nWantedBy=dev-%i.device a-%p.target\nAlias=%j-x@%i.service\n"
f $V/badalias.service "$S[Install]\nAlias=other.socket\n"
f $V/badwants.service "$S[Install]\nWantedBy=no_suffix\n"
f $V/quote.service "$S[Install]\nWantedBy=\"multi-user.target\" \\\n  a.target\nWantedBy=\nWantedBy=b.target\n"
f $V/multi-user.target "[Unit]\nDescription=M\n"
f $V/graphical.target "[Unit]\nDescription=G\n"
f $V/two.target "[Install]\nAlias=default.target\n"
f $E/local.service "$S[Install]\nWantedBy=multi-user.target\n"
f $V/local2.service "$S"
f $E/local2.service "$S[Install]\nWantedBy=multi-user.target\n"
f $V/empty.service ""
f $V/notes.txt "x"
ln -s web.service $V/named.service
ln -s /dev/null $V/off.service
ln -s /srv/gone.service $E/gone.service
f $R/srv/ext.service "$S[Install]\nWantedBy=multi-user.target\n"
f $R/srv/noinst.service "$S"
ln -s ../sock.socket $V/x.txt
mkdir -p $V/multi-user.target.wants; ln -s ../plain.service $V/multi-user.target.wants/plain.service
f $V/dropin.service "$S"; mkdir -p $E/dropin.service.d $V/dropin.service.d; f $E/dropin.service.d/a.conf "[Install]\nWantedBy=x.target\n"; f $V/dropin.service.d/a.conf "[Install]\nWantedBy=never.target\n"; f $V/dropin.service.d/b.conf "[Install]\nAlias=dd.service\n"
f $R/usr/lib/systemd/system-preset/50-a.preset "enable web.*\ndisable db.service\nenable inst@.service a b\nignore up.service\n# c\n"
f $R/etc/systemd/system-preset/99-z.preset "disable *\n"
