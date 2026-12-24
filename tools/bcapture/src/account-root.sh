# /etc is a private tmpfs. Supply only the fixture and Unix PAM policy.
set -eu
cp -a db/etc/. /etc/
mkdir -p /etc/pam.d
printf 'password required pam_unix.so sha512\n' >/etc/pam.d/newusers
printf 'auth required pam_rootok.so\naccount required pam_unix.so\n' >/etc/pam.d/groupmems
cp /etc/pam.d/groupmems /etc/pam.d/chfn
# chfn looks up the user who runs it. Lend root a row for the run.
caller=
case $1 in
*/chfn)
    if ! grep -q '^root:' /etc/passwd; then
        caller=yes
        echo 'root:x:0:0:root:/root:/bin/sh' >>/etc/passwd
        echo 'root:*:20000::::::' >>/etc/shadow
    fi ;;
esac
status=0
"$@" || status=$?
if [ "$caller" ]; then sed -i '/^root:/d' /etc/passwd /etc/shadow; fi
cp -p /etc/passwd /etc/group /etc/shadow /etc/gshadow db/etc/
exit "$status"
