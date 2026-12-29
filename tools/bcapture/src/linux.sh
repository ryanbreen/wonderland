set -eu
case "$1" in
    groupmems|faillog)
        if [ -x "/opt/records/$1" ]; then
            printf '/opt/records/%s\t' "$1"
            if [ "$1" = groupmems ]; then cat /opt/records/shadow-version
            else grep '^login ' /opt/records/versions; fi
            exit
        fi ;;
    klogd) printf '/opt/records/klogd\tsysklogd 1.5.1-r5\n'; exit ;;
    # Debian has two packages of ping. This is the one that it installs by itself, unpacked here.
    ping|ping6) printf '/opt/iputils/usr/bin/%s\t' "$1"; cat /opt/iputils/version; exit ;;
    # Debian's package of cronie conflicts with cron's, and sysvinit's init with systemd's.
    crond|cronnext)
        if [ -d /opt/cronie ]; then
            printf '%s\t' "$(find /opt/cronie/usr -name "$1" -type f)"
            cat /opt/cronie/version
            exit
        fi ;;
    halt|init|poweroff|reboot|runlevel|shutdown|telinit)
        if [ -x "/opt/sysvinit-core/usr/sbin/$1" ]; then
            printf '/opt/sysvinit-core/usr/sbin/%s\t' "$1"
            cat /opt/sysvinit-core/version
            exit
        fi ;;
    tftpd) set -- in.tftpd ;;
    lastb|lastlog|mesg|utmpdump|write)
        if [ -x "/opt/records/$1" ]; then
            package=util-linux
            if [ "$1" = lastlog ]; then package=login; fi
            if [ "$1" = write ]; then package=bsdextrautils; fi
            printf '/opt/records/%s\t' "$1"
            grep "^$package " /opt/records/versions
            exit
        fi ;;
esac
path=/usr/bin/$1
if [ "$1" = ipcalc ]; then path=/usr/bin/ipcalc-ng; fi
if [ "$1" = updatedb ]; then path=/usr/bin/updatedb.findutils; fi
if [ "$1" = rename ] && [ -x /usr/bin/rename.ul ]; then path=/usr/bin/rename.ul; fi
if [ ! -x "$path" ]; then path=/usr/sbin/$1; fi
case "$1" in
    sa1|sa2|sadc) path=/usr/libexec/sysstat/$1 ;;
    manconv|zsoelim) path=/usr/libexec/man-db/$1 ;;
    sftp-server) path=/usr/lib/openssh/$1 ;;
esac
test -f "$path" && test -x "$path" || exit 125
# hugetop's image (hugetop.Dockerfile) is openSUSE, which keeps packages in rpm.
if ! command -v dpkg-query > /dev/null; then
    printf '%s\t' "$path"
    rpm -qf --queryformat '%{NAME} %{VERSION}-%{RELEASE}\n' "$path"
    exit
fi
# Debian alternatives (vi, ex, view) are owned at their destination.
# Invoke the original path below so the program still sees its alias.
owner=$(dpkg-query -S "$path" 2>/dev/null) || owner=$(dpkg-query -S "$(readlink -f "$path")")
printf '%s\t' "$path"
dpkg-query -W -f='${Package} ${Version}\n' "${owner%%:*}"
