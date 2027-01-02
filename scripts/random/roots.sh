# roots.sh ORIGINALS.tar OURS.tar DIR: the two systems for sessions.py, as root on Linux
#
# DIR/t gets Debian with its own commands, and DIR/o the same with ours in their place. Both get the same accounts,
# settings, and times, so that what differs after a session comes from the commands.
set -eu
t=$3/t o=$3/o
mkdir -p "$t" "$o"
tar -C "$t" --xattrs --acls --numeric-owner -xpf "$1"
tar -C "$o" --xattrs --acls --numeric-owner -xpf "$2"
in_t() { chroot "$t" "$@"; }

for r in "$t" "$o"; do
  rm -f "$r/.dockerenv" "$r/etc/hostname" "$r/etc/hosts" "$r/etc/resolv.conf" "$r/etc/mtab"
  echo server > "$r/etc/hostname"
  printf '127.0.0.1\tlocalhost\n127.0.1.1\tserver.example.test\tserver\n::1\tlocalhost ip6-localhost ip6-loopback\n' > "$r/etc/hosts"
  printf 'nameserver 192.0.2.53\nsearch example.test\n' > "$r/etc/resolv.conf"
  ln -s ../proc/self/mounts "$r/etc/mtab"
done

# The accounts are made once, with the originals.
in_t groupadd -g 1100 devs
in_t groupadd -g 1101 ops
in_t groupadd -g 1102 web
in_t useradd -m -u 1000 -c 'Ann Lee' -s /bin/bash -G devs,sudo ann
in_t useradd -m -u 1001 -c 'Bob Ray,Room 4,555-0101,555-0199' -s /bin/bash -G devs,ops bob
in_t useradd -m -u 1002 -s /bin/sh carol
in_t useradd -m -u 1003 -c 'Dan, with a comma' -g web -s /bin/bash dan
in_t useradd -r -d /srv/app -s /usr/sbin/nologin app
printf 'ann:apple\nbob:banana\ncarol:cherry\nroot:radish\n' | in_t chpasswd -c SHA512
in_t chage -d 2026-11-01 ann
in_t chage -d 2026-11-02 -M 90 -W 14 bob
in_t chage -d 2026-10-01 carol
in_t chage -d 2026-09-09 -E 2027-06-30 dan
in_t chage -d 2026-09-09 app
in_t chage -d 2026-09-09 root
printf 'export EDITOR=vi\n' > "$t/home/ann/.bash_aliases"
in_t chown ann:ann /home/ann/.bash_aliases

rm -f "$t/etc/.pwd.lock" "$o/etc/.pwd.lock"
for f in passwd shadow group gshadow subuid subgid; do
  cp -p "$t/etc/$f" "$t/etc/$f-"
  cp -p "$t/etc/$f" "$t/etc/$f-" "$o/etc/"
done
for d in home var/mail var/log; do
  rm -rf "$o/$d"
  cp -a "$t/$d" "$o/$d"
done
for r in "$t" "$o"; do
  mkdir -p "$r/srv/app"
  rm -rf "$r/var/cache/man" "$r/var/log/alternatives.log" "$r/var/lib/apt/lists"/* "$r/var/spool/cron/atjobs/.SEQ"
  for d in etc home srv var root run tmp usr/local; do
    find "$r/$d" -xdev -newermt 2026-12-20 -exec touch -h -d '2026-12-20 12:00:00' {} +
  done
done
