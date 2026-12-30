#!/bin/sh
# Who may do what with at, batch, atq, atrm, atd, and mail, one check for each rule.
#
# rights.sh DIR: DIR has at, atq, atrm, batch, atd, mail, and sendmail. It installs them, makes
# the users ann and ben, and replaces the jobs, so it runs only as root in a container, or
# with CHANGE_THIS_SYSTEM=yes on a system that exists for tests.
[ -e /.dockerenv ] || [ "$CHANGE_THIS_SYSTEM" = yes ] || { echo "run this in a container: it replaces the jobs" >&2; exit 2; }
dir=${1:?the folder of the programs}
jobs=/var/spool/cron/atjobs
bad=0 count=0
# sudo names a mailbox of root here.
unset MAIL
check() { # check RULE COMMAND...
    rule=$1
    shift
    count=$((count + 1))
    if "$@"; then echo "ok    $rule"; else echo "WRONG $rule"; bad=$((bad + 1)); fi
}
as() { # as USER SCRIPT: the output is in $out, and the status is the script's
    out=$(cd /tmp && runuser -u "$1" -- sh -c "$2" 2>&1)
}
refused() { ! as "$@"; }
says() { case $out in *"$1"*) true ;; *) echo "      $out"; false ;; esac; }
silent() { case $out in *"$1"*) false ;; *) true ;; esac; }
mode() { [ "$(stat -c '%a %U %G' "$2")" = "$1" ]; }
due() { /usr/sbin/atd -s 2>/tmp/rights/log; }
number() { printf '%s\n' "$out" | sed -n 's/^job \([0-9]*\) at .*/\1/p'; }
plant() { # plant NAME OWNER MODE UID: a job that writes to /tmp/rights/ran
    printf '#!/bin/sh\n# atrun uid=%s gid=%s\n# mail ann 0\numask 22\necho %s >> /tmp/rights/ran\n' "$4" "$4" "$1" > "$jobs/$1"
    chown "$2:$2" "$jobs/$1"
    chmod "$3" "$jobs/$1"
}
never_ran() { [ ! -s /tmp/rights/ran ]; }

grep -q '^daemon:' /etc/group || echo 'daemon:x:1:' >> /etc/group
for user in ann ben; do id "$user" >/dev/null 2>&1 || useradd -m "$user"; done
for program in at atq atrm batch; do rm -f "/usr/bin/$program"; install -o root -g daemon -m 2755 "$dir/$program" "/usr/bin/$program"; done
rm -f /usr/sbin/atd /usr/bin/mail /usr/sbin/sendmail
install -o root -g root -m 755 "$dir/atd" /usr/sbin/atd
install -o root -g root -m 755 "$dir/mail" /usr/bin/mail
install -o root -g mail -m 2755 "$dir/sendmail" /usr/sbin/sendmail
rm -rf "$jobs" /run/atd.pid /etc/at.allow /etc/at.deny /tmp/rights /var/mail/ann /var/mail/ben
mkdir -m 1777 /tmp/rights
due

check "the folder of the jobs is root's, for the group daemon, and with the sticky bit" mode "1770 root daemon" "$jobs"
check "a user cannot look into the folder" refused ann "ls $jobs"
check "a user cannot make a file in the folder" refused ann "echo x > $jobs/a0000100000001"

check "without at.allow and at.deny a user has no jobs" refused ann "echo true | at now"
check "  and hears why" says "You do not have permission to use at."
check "without at.allow and at.deny root has" sh -c "echo true | at now + 1 day 2>/dev/null"
echo ann > /etc/at.allow
echo ann > /etc/at.deny
check "who is in at.allow may, whatever at.deny says" as ann "echo true | at now + 1 day"
check "who is not in at.allow may not" refused ben "echo true | at now + 1 day"
check "  nor list the jobs" refused ben "atq"
rm /etc/at.allow
echo ben > /etc/at.deny
check "without at.allow, who is not in at.deny may" as ann "echo true | at now + 1 day"
check "  and who is in it may not" refused ben "echo true | batch"
: > /etc/at.deny

as ann "echo echo secret | at now + 2 days"
job=$(number)
as ben "atq"
check "a user does not see another one's job in the list" silent ann
check "  nor its text" refused ben "at -c $job"
check "  and hears why" says "Not owner"
check "  nor removes it" refused ben "atrm $job"
check "a user shows an own job" as ann "at -c $job"
check "  which has the text" says "echo secret"
as root "atq"
check "root sees everybody's jobs" says " ann"
check "a user removes an own job" as ann "atrm $job"
as ann "echo true | at now + 2 days"
check "root removes everybody's" as root "atrm $(number)"

as ann "umask 027; cd /tmp/rights; echo 'id -u; id -ru; id -g; id -rg; id -G; umask; pwd; runuser -u root -- id -u; cat /etc/shadow; echo done' | at now"
due
as ann "cat /var/mail/ann"
check "the output of a job is in the mailbox of its owner" says "Subject: Output from your job"
check "  which nobody else can read" sh -c "[ \"\$(stat -c %a,%U /var/mail/ann)\" = 600,ann ]"
check "a job runs as its owner, with the groups of the owner" says "
$(id -u ann)
$(id -u ann)
$(id -g ann)
$(id -g ann)
$(id -G ann)
0027
/tmp/rights
"
check "  and cannot become root" silent "
0
"
check "  and cannot read what is root's" silent "root:"
check "  and was not stopped by that" says "done"
check "mail goes to accounts only" refused ann "echo true | at -u '|touch /tmp/rights/ran' now"
check "  and not to what looks like an option" refused ann "echo true | at -u -oX now"

now=$(printf '%08x' $(($(date +%s) / 60)))
plant "a00f01$now" ben 700 0
due
check "a job that says it is root's, in a file of ben's, does not run" never_ran
plant "a00f02$now" ben 700 "$(id -u ann)"
due
check "  nor does one that says it is ann's" never_ran
plant "a00f03$now" root 720 0
due
check "a job that a group can write does not run" never_ran
plant "a00f04$now" root 702 0
due
check "  nor does one that everybody can write" never_ran
plant "a00f05$now" root 700 0
ln "$jobs/a00f05$now" /tmp/rights/link 2>/dev/null || ln "$jobs/a00f05$now" "$jobs/other"
due
check "a job with a second name does not run" never_ran
rm -f "$jobs"/a00f0* "$jobs/other"
plant "a00f06$now" root 700 0
mv "$jobs/a00f06$now" /var/spool/cron/planted
ln -s /var/spool/cron/planted "$jobs/a00f06$now"
due
check "a link to a job does not run" never_ran
rm -f "$jobs/a00f06$now" /var/spool/cron/planted
plant "a00f07$now" ann 700 "$(id -u ann)"
due
check "the same job in a file of its owner runs" test -s /tmp/rights/ran
rm -f "$jobs"/a00f0*

check "mail has no right of its own" mode "755 root root" /usr/bin/mail
check "a user cannot read another one's mail" refused ben "mail -u ann </dev/null"
check "  and hears why" says "Permission denied"
rm -f /var/mail/ann
as ann "echo one | sendmail ann"
mkfifo -m 666 /tmp/rights/keys
(as ann "mail < /tmp/rights/keys") &
exec 3> /tmp/rights/keys
sleep 1
as ann "echo two | sendmail ann"
echo "d 1" >&3
echo q >&3
exec 3>&-
wait
as ann "cat /var/mail/ann"
check "a message that comes while mail is open stays" says "two"
check "  and the one that was deleted is gone" silent "one"

rm -rf /tmp/rights
echo "$count checks, $bad wrong"
[ "$bad" = 0 ]
