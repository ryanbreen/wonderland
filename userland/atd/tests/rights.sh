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
    printf '#!/bin/sh\n# atrun uid=%s gid=%s\n# mail ann 0\n# account %s\numask 22\necho %s >> /tmp/rights/ran\n' \
        "$4" "$4" "$(id -un "$4")" "$1" > "$jobs/$1"
    chown "$2:$2" "$jobs/$1"
    chmod "$3" "$jobs/$1"
}
never_ran() { [ ! -s /tmp/rights/ran ]; }
log_says() { grep -q "$1" /tmp/rights/log || { cat /tmp/rights/log; false; }; }
mailbox() { out=$(cat "/var/mail/$1" 2>/dev/null); }
until_true() { # until_true COMMAND...: within 20 seconds
    tries=0
    until "$@"; do tries=$((tries + 1)); [ $tries -lt 100 ] || return 1; sleep 0.2; done
}
no_jobs() { [ -z "$(atq)" ]; }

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
rm -f "$jobs"/a00f0* /tmp/rights/ran /var/mail/ann /var/mail/ben
plant "a00f08$now" ann 700 "$(id -u ann)"
# sed -i would make a file of root.
text=$(sed '/^# account /d' "$jobs/a00f08$now")
printf '%s\n' "$text" > "$jobs/a00f08$now"
due
check "so does one without the name of the account, as Debian's at makes it" test -s /tmp/rights/ran
rm -f "$jobs"/a00f0* /tmp/rights/ran /var/mail/ann

for job in $(atq | cut -f 1); do atrm "$job"; done
as ben "echo 'echo ran >> /tmp/rights/ran' | at now"
cp -p /etc/passwd /tmp/rights/passwd
sed 's/^ben:/bob:/' /tmp/rights/passwd > /etc/passwd
check "a job does not run for an account that got its owner's number" sh -c "! /usr/sbin/atd -d -s 2>/tmp/rights/log"
check "  and stays" sh -c "never=\$(cat /tmp/rights/ran 2>/dev/null); [ -z \"\$never\" ] && [ -n \"\$(atq)\" ]"
check "  and the log says why" log_says "is not the account ben any more"
cat /tmp/rights/passwd > /etc/passwd
due
check "  and it runs once the account is the one of before" test -s /tmp/rights/ran

as ann "echo 'cat <&7; echo end' | at now"
/usr/sbin/atd -s 7< /etc/shadow 2>/tmp/rights/log
mailbox ann
check "a job gets no file that atd's caller had open" silent "root:"
check "  and has its output" says "end"

as ann "yes '# a comment' | head -c 15000000 > /tmp/rights/large; for i in 1 2 3 4; do at -f /tmp/rights/large now + 1 day || exit 1; done"
check "a user cannot fill the folder of the jobs" refused ann "at -f /tmp/rights/large now + 1 day"
check "  and hears why" says "more than 64 MiB together"
check "  and nobody else is kept from it" as ben "echo true | at now + 1 day"
for job in $(atq | cut -f 1); do atrm "$job"; done

rm -f /var/mail/ann
as ann "echo 'echo first words' | at now"
name=$(ls "$jobs" | grep '^a')
mkdir "$jobs/.${name#a}.out"
check "a job that cannot start stays, and atd -s says so" sh -c "! /usr/sbin/atd -d -s 2>/tmp/rights/log && [ -n \"\$(atq)\" ]"
rmdir "$jobs/.${name#a}.out"
mv /usr/sbin/sendmail /tmp/rights/sendmail
check "output that sendmail does not take stays" sh -c "! /usr/sbin/atd -d -s 2>/tmp/rights/log && [ -n \"\$(atq)\" ]"
mv /tmp/rights/sendmail /usr/sbin/sendmail
check "  and is sent once sendmail takes it" due
mailbox ann
check "  whole" says "first words"
check "  and the job is gone" no_jobs

rm -f /var/mail/ann
/usr/sbin/atd -d 2>/tmp/rights/daemon &
daemon=$!
sleep 1
check "a second atd is refused, also for one round" sh -c "! /usr/sbin/atd -s 2>/tmp/rights/log"
as ann "echo 'echo began; sleep 4; echo ended' | at now"
until_true sh -c "atq | grep -q ' = '"
kill -9 "$daemon"
wait "$daemon" 2>/dev/null
/usr/sbin/atd -d 2>/tmp/rights/daemon &
daemon=$!
check "a new atd shows a job that still runs" sh -c "atq | grep -q ' = '"
check "  and follows it to its end" until_true no_jobs
mailbox ann
check "  and sends its output whole" says "began
ended"
check "  as that of a job that ended well" silent "may not have done"
kill "$daemon"
wait "$daemon" 2>/dev/null
as ann "echo 'echo one' | batch; echo 'echo two' | batch"
/usr/sbin/atd -s -l 100000 2>/tmp/rights/log
/usr/sbin/atd -s -l 100000 2>/tmp/rights/log
check "atd -s keeps the interval between two batch jobs" test "$(atq | wc -l)" -eq 1
for job in $(atq | cut -f 1); do atrm "$job"; done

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
