#!/bin/sh
# What is on the disk while a file is written in place, and who can read the copies of it:
# saving.sh VI EX ED [FOLDER]
# FOLDER is an empty one on a tmpfs of 1 MB, for a full disk. As root on Linux, the script also has
# files of other owners. It needs setfacl there, and 400 MB in $TMPDIR.
whole() { echo "$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"; }
vi=$(whole "$1") ex=$(whole "$2") ed=$(whole "$3") small=$4
work=$(mktemp -d "${TMPDIR:-/tmp}/saving.XXXXXX") || exit 1
trap 'chmod -R u+w "$work"; rm -rf "$work"' EXIT
cd "$work" || exit 1
failed=0
# expect WHAT WANTED GOT
expect() {
    if [ "$2" = "$3" ]; then echo "ok: $1"; else echo "NOT: $1: '$3' for '$2'"; failed=1; fi
}
# save PROGRAM OPTIONS COMMAND: change the first line of doc, and save it. Prints the messages.
save() {
    printf 'set backupskip= %s\nredir! > %s/said\n1s/^a/b/\n%s\nredir END\nq!\n' \
        "$2" "$work" "$3" >"$work/commands"
    $as "$1" -es -N -u NONE -i NONE doc <"$work/commands" >/dev/null 2>&1
    grep -o 'E[0-9]*: [^(]*\|No space.*' "$work/said"
}
mode() { ls -ld "$1" | cut -c1-10; }
# The access control list of a file, without its name.
case $(uname) in
    Darwin)
        list() { ls -led "$1" | sed 1d; }
        deny() { chmod +a 'nobody deny read' "$1"; }
        ;;
    *)
        list() { getfacl -cEn "$1" 2>/dev/null; }
        deny() { setfacl -m u:4242:- "$1"; }
        ;;
esac
as=

# A list goes to the backup, to a new file in the place of the old one, and to the undo file.
mkdir lists && cd lists || exit 1
for how in yes auto no; do
    printf 'abc\n' >doc
    chmod 644 doc
    deny doc
    wanted=$(list doc)
    save "$vi" "backup backupcopy=$how undofile undodir=." w
    expect "the list, $how" "$wanted" "$(list doc)"
    expect "the list of the backup, $how" "$wanted" "$(list doc~)"
    expect "the list of the undo file, $how" "$wanted" "$(list .doc.vi.un~)"
    expect "the texts, $how" "bbc abc" "$(cat doc) $(cat doc~)"
    rm -f doc doc~ .doc.vi.un~
done
cd ..

# A folder where nobody can make a file.
if [ "$(id -u)" != 0 ]; then
    mkdir shut && printf 'abc\n' >shut/doc && chmod 555 shut && cd shut || exit 1
    for program in "$vi" "$ex"; do
        expect "no backup" "E509: Cannot create backup file " \
            "$(save "$program" backupdir=. w)"
        expect "and nothing written" abc "$(cat doc)"
    done
    save "$vi" backupdir=. w!
    expect "written for w!" bbc "$(cat doc)"
    # ed has its copy elsewhere.
    printf '1s/^b/c/\nw\nq\n' | "$ed" -s doc
    expect "written by ed" cbc "$(cat doc)"
    expect "no copy stays" "doc" "$(ls -A . /var/tmp | grep '^doc')"
    cd ..
fi

# Files of others, which only root can make.
if [ "$(id -u)" = 0 ] && [ "$(uname)" = Linux ]; then
    chmod 755 "$work"
    mkdir others && chmod 777 others && cd others || exit 1
    : >"$work/commands"; : >"$work/said"; chmod 666 "$work/commands" "$work/said"
    # The mode of a file, and its owner and group. The editor is user 7 in group 8.
    while read -r bits owner group wanted; do
        printf 'abc\n' >doc
        chown "$owner:$group" doc
        chmod "$bits" doc
        as="setpriv --reuid 7 --regid 8 --clear-groups"
        save "$vi" "backup backupcopy=yes" w
        as=
        expect "the backup of $bits $owner:$group" "abc $wanted" "$(cat doc~) $(mode doc~)"
        rm -f doc doc~
    done <<END
666 0 0 -rw-------
666 0 8 -rw-------
644 7 0 -rw-r--r--
640 7 0 -rw-------
604 7 0 -rw-------
640 7 8 -rw-r-----
END
    # A list without the group that it is about.
    printf 'abc\n' >doc
    chown 7:0 doc
    deny doc
    as="setpriv --reuid 7 --regid 8 --clear-groups"
    save "$vi" "backup backupcopy=yes" w
    as=
    expect "the backup of a list" "-rw-------" "$(mode doc~)"
    # A list that the folder gives lets nobody in.
    rm -f doc doc~
    printf 'abc\n' >doc
    chmod 600 doc
    setfacl -d -m u:4242:rw .
    save "$vi" "backup backupcopy=yes" w
    expect "no list of the folder" "$(list doc)" "$(list doc~)"
    cd ..
fi

# A full disk. First there is no room for the copy, and then none for the new text.
if [ -n "$small" ]; then
    (
        cd "$small" || exit 1
        yes abcdefg | head -c 600000 >doc
        before=$(cksum <doc)
        for program in "$vi" "$ex"; do
            expect "no room for the backup" "E506: Can't write to backup file " \
                "$(save "$program" "backupcopy=yes backupdir=." w)"
            expect "and nothing written" "$before doc" "$(cksum <doc) $(ls -A)"
        done
        save "$vi" "backupcopy=yes backupdir=." w!
        expect "written for w!" b "$(head -c 1 doc)"
        yes abcdefg | head -c 400000 >doc
        before=$(cksum <doc)
        # The new text is twice as long.
        for program in "$vi" "$ex"; do
            expect "no room for the text" "No space left on device" \
                "$(save "$program" "backupcopy=yes backupdir=." '%s/$/ and more/ | w')"
            expect "and the old one is back" "$before doc" "$(cksum <doc) $(ls -A)"
        done
        ln doc other
        printf ',s/$/ and more/\nw\nQ\n' | "$ed" -s doc 2>/dev/null
        expect "and with ed" "$before doc other" "$(cksum <doc) $(ls -A | tr '\n' ' ' | sed 's/ $//')"
        exit $failed
    ) || failed=1
fi

# A kill in the middle of the writing.
mkdir kill && cd kill || exit 1
yes "a line of text$(printf '%0999d' 0)" | head -n 126000 >old
before=$(cksum <old)
sed 's/^a/b/' old | cksum >after
after=$(cat after)
for name in vi ex ed; do
    # How many kills came while the copy was there, and how many of these left half of a text.
    during=0 halves=0 tries=0 lost=0
    while [ $during -lt 5 ] && [ $tries -lt 30 ]; do
        tries=$((tries + 1))
        rm -f doc* other
        cp old doc
        case $name in
            ed)
                # ed writes in place where the file has two names.
                ln doc other
                printf ',s/^a/b/\nw\nq\n' | "$ed" -s doc &
                ;;
            *)
                [ $name = vi ] && program=$vi || program=$ex
                printf 'set backupcopy=yes backupskip=\n%%s/^a/b/\nw\nq\n' >commands
                "$program" -es -n -N -u NONE -i NONE doc <commands &
                ;;
        esac
        pid=$!
        while [ "$(head -c 1 doc)" = a ] && kill -0 $pid 2>/dev/null; do :; done
        kill -9 $pid 2>/dev/null
        wait $pid 2>/dev/null
        [ -e doc~ ] && during=$((during + 1))
        case $(cksum <doc) in
            "$after" | "$before") ;;
            *)
                halves=$((halves + 1))
                [ -e doc~ ] && [ "$(cksum <doc~)" = "$before" ] || lost=$((lost + 1))
                ;;
        esac
    done
    echo "$name: $tries kills, $during of them during the writing, and $halves left half of a text"
    expect "$name: enough kills during the writing" 5 $during
    expect "$name: kills without a whole version" 0 $lost
    # macOS ends a write that it began, whatever its size, before the kill.
    [ "$(uname)" = Darwin ] || expect "$name: half of a text" yes "$([ $halves -gt 0 ] && echo yes)"
done
cd ..
exit $failed
