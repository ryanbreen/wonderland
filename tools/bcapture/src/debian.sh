# The reference readers expect mandb(8)'s database. Build it only for
# manual fixtures with a Breenix whatis file or a Wonderland index.db, from
# the same page inputs.
case $0 in
    /usr/bin/man) database=whatis ;;
    /usr/bin/apropos | /usr/bin/whatis | /usr/bin/mandb | /usr/bin/catman | /usr/sbin/accessdb)
        database=index.db ;;
    *) database= ;;
esac
databases=
if [ -n "$database" ]; then
    databases=$(cd /fixture && find . -maxdepth 2 -name "$database" -type f | sort)
fi
if [ -n "$databases" ]; then
    mkdir /tmp/pages && cd /tmp/pages || exit 125
    cp -a /fixture/. . || exit 125
    for database in $databases; do
        pages=$PWD/${database%/*}
        pages=${pages%/.}
        rm -f "$pages/index.db" || exit 125
        times=$(find "$pages" -type d -printf '%T@ %p\n') || exit 125
        mandb -quc "$pages" || exit 125
        # Making the cat directories changed the hierarchy's own time.
        printf '%s\n' "$times" | while read -r time directory; do
            touch -d "@$time" "$directory" || exit 125
        done || exit 125
    done
elif [ "$0" = /usr/bin/locate ] || [ "$0" = /usr/sbin/sendmail ] || [ "$0" = /usr/bin/chown ] ||
    [ "$(id -u)" != 0 ]; then
    # An unprivileged reader, such as a BTEST_UNPRIVILEGED case, needs an
    # owned directory for its fixtures.
    mkdir /tmp/index && cd /tmp/index || exit 125
    cp -a /fixture/. . || exit 125
elif [ -d /work/sys ]; then
    # The fixture's sys is mounted here and at /sys: copy what is beside it.
    for entry in /fixture/*; do
        [ "$entry" = /fixture/sys ] || cp -a "$entry" . || exit 125
    done
else
    # htop's processes have other owners.
    cp -a --no-preserve=ownership /fixture/. . || exit 125
fi
# Rotate each original word exactly once. The marker follows the executable.
decode=no
closed=no
for word do
    shift
    if [ "$decode" = no ]; then
        if [ "$word" = --bcapture-env ]; then
            decode=env
            continue
        elif [ "$word" = --bcapture-closed ]; then
            closed=yes
            continue
        elif [ "$word" = --bcapture-args ]; then
            decode=moves
            continue
        fi
    elif [ "$decode" = env ]; then
        value=$(printf '%b.' "${word#*=}") || exit 125
        word="${word%%=*}=${value%.}"
        decode=no
    elif [ "$decode" = moves ]; then
        case $word in
            a) decode=yes ;;
            m) decode=from ;;
            *) exit 125 ;;
        esac
        continue
    elif [ "$decode" = from ]; then
        from=$word
        decode=to
        continue
    elif [ "$decode" = to ]; then
        to=$(printf '%b.' "$word") || exit 125
        mv -T -- "$from" "./${to%.}" || exit 125
        decode=moves
        continue
    else
        case $word in
            s*) word=${word#s} ;;
            b*) word=$(printf '%b.' "${word#b}") || exit 125
                word=${word%.} ;;
            *) exit 125 ;;
        esac
    fi
    set -- "$@" "$word"
done
# Match btest's regular input file for commands that inspect its size (wc, and
# grep for -T), and
# for ed, which treats a regular file as a script: it names the script line
# in explained errors and stops at the first error.
case $0 in
/usr/bin/wc | /usr/bin/grep | /usr/bin/egrep | /usr/bin/fgrep | /usr/bin/ed | /bin/ed)
    cat > /tmp/input || exit 125
    exec < /tmp/input
    ;;
# ls lists its own descriptors in some cases, and replay gives it /dev/null.
/usr/bin/ls) exec < /dev/null ;;
esac
# A closed-stdout case gets a read-only descriptor, as in btest and breplay:
# a write(2) to it fails with EBADF.
if [ "$closed" = yes ]; then
    exec 1< /dev/null
fi
exec /usr/bin/env -i "$@"
