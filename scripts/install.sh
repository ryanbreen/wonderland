#!/bin/sh
# Build every command as a program of its own, and copy them all into the new folder DIR:
#
#   sh scripts/install.sh [--update] [--target TARGET] [--privileged] [--object-tools] [--system-names]
#                         [--original-names] [--tests] DIR
#
# --update brings such a folder up to date. DIR has a list of what this put there, .wonderland, with
# the checksum of each file, and only what is in the list and has not changed since is replaced.
# Give the same options as before: a program that is not asked for any more goes, if it is in the list.
# Every other file stays as it is. One that is in the way ends this before the build.
# The programs go to a new folder in DIR first, and when all are there, each takes its place in one
# step. If this is cut off, run it again, which does the rest.
# On Linux the programs are static. Elsewhere they are for the system that this runs on.
# rustup target add TARGET brings what a static program needs. On Linux the build needs the musl
# target of this machine's own processor too, for a program that runs during it.
# A command's second name, such as mkfs.ext4 for mkfs-ext4, is a link to its program.
# The names that systems install set-user-ID or set-group-ID are left out, unless --privileged
# asks for them. For macOS, so are the object tools, unless --object-tools does, and the names that
# macOS needs for itself, such as sysctl and ifconfig, unless --system-names does.
# The folder languages has what some of them say in other languages (docs/translations.md).
# --original-names adds nginx and certbot, as links to teapot and waxseal.
# --tests adds the folder examples on Linux, with a program that only strace's tests run.
# It fails if a program names a folder of this machine (build-paths.sh).
# At the end it says where another program belongs, yescrypt-hash, which passwords of Debian need.
set -eu
fail() { echo "install.sh: $*" >&2; exit 1; }

target= privileged= tools= system= originals= tests= update= dir=
[ "$(uname)" = Linux ] && target=$(uname -m)-unknown-linux-musl
while [ $# -gt 0 ]; do
    case $1 in
        --target) [ $# -gt 1 ] || fail "--target needs a value"; target=$2; shift ;;
        --update) update=yes ;;
        --privileged) privileged=yes ;;
        --object-tools) tools=yes ;;
        --system-names) system=yes ;;
        --original-names) originals=yes ;;
        --tests) tests=yes ;;
        -*) fail "unknown option: $1" ;;
        *) [ -z "$dir" ] || fail "give one folder"; dir=$1 ;;
    esac
    shift
done
[ -n "$dir" ] || fail "give the folder for the programs"
case ${target:-$(uname)} in Darwin | *-apple-darwin) ;; *) tools=yes system=yes ;; esac
[ -n "$update" ] || mkdir -p "$dir"
[ -d "$dir" ] || fail "$dir is no folder that --update could bring up to date"
dir=$(cd "$dir" && pwd -P)
cd "$(dirname "$0")/.."

# A line of the list has the checksum and the size that cksum gives, or for a link the word link and
# where it leads, and then the name. While files take their places, it has the old ones and the new
# ones, and its second line says that this has not finished.
list=$dir/.wonderland
head='# What scripts/install.sh of Wonderland put into this folder, by cksum(1)'
open='# Not finished: run scripts/install.sh again'
if [ -f "$list" ] && [ ! -L "$list" ] && [ "$(sed -n 1p "$list")" = "$head" ]; then
    [ "$(sed -n 2p "$list")" != "$open" ] || update=yes
    had=$(cat "$list")
    ! echo "$had" | grep -q -e '\.\.' -e ' /' || fail "$list has names outside of $dir"
elif [ -n "$update" ]; then
    fail "$dir has no list of what this script put there, so it cannot tell its files from yours, and
replaces none. Give $dir another name, and run this again without --update, which makes it anew."
else
    had=$head
fi
if [ -z "$update" ]; then
    have=$(ls -A "$dir") || fail "$dir cannot be listed, so nobody knows what is in it: give another folder"
    have=$(echo "$have" | grep -v -e '^\.wonderland-new\.' -e '^\.DS_Store$') || :
    [ -z "$have" ] || fail "$dir is not empty, and nothing in it is replaced: give a new folder, or --update"
fi
for folder in "$dir"/.wonderland-new.*; do
    [ ! -d "$folder" ] || echo "$folder is from a run that was cut off, and you can remove it."
done

# A line as in the list for each of the names $2 that is in the folder $1 now. What a link for a folder
# leads to is another thing, and so is a link with a line end in its target, which no list has.
state() (
    cd "$1"
    set -f
    files=
    line_end='
'
    for name in $2; do
        if case $name in */*) [ -L "${name%/*}" ] ;; *) false ;; esac; then
            echo "other thing $name"
        elif [ -L "$name" ]; then
            to=$(readlink -n "$name" && echo .)
            case $to in *"$line_end"*) echo "other thing $name" ;; *) echo "link ${to%.} $name" ;; esac
        elif [ -f "$name" ]; then
            files="$files $name"
        elif [ -e "$name" ]; then
            echo "other thing $name"
        fi
    done
    [ -z "$files" ] || cksum $files
)
# End if one of the names $1 has something that is not in the list $2.
in_the_way() {
    there=$(state "$dir" "$1") || fail "$dir has files that cannot be read"
    other=$(echo "$there" | grep -vxF -e "$2" | cut -d ' ' -f 3-) || :
    for folder in $folders; do
        if [ -L "$dir/$folder" ] || { [ -e "$dir/$folder" ] && [ ! -d "$dir/$folder" ]; }; then
            other="$other $folder"
        fi
    done
    [ -z "$other" ] || fail "these files in $dir are not from this script, or have changed since, and are in the way. Move them first:" $other
}

# Cargo without rustup does not read rust-toolchain.toml, and fails later with words about rust-src.
case $(rustc --version 2>&1 || :) in
    *nightly* | *dev*) ;;
    *) fail "this needs rustup (https://rustup.rs), which brings the compiler that rust-toolchain.toml names: rustc --version says: $(rustc --version 2>&1 || :)" ;;
esac

names=$(grep -v -e '^#' -e / userland/core.tsv)
tab=$(printf '\t')
listed() { grep "^$1$tab" userland/names.tsv | cut -f 2-; }
left=
[ -n "$privileged" ] || left=$(listed privileged)
[ -n "$tools" ] || left="$left $(listed object-tool)"
[ -n "$system" ] || left="$left $(listed system-name)"
for name in $left; do names=$(echo "$names" | grep -vxF -e "$name"); done
links=$(listed link; [ -z "$originals" ] || listed original)
case $tests$target in yes*linux*) examples=examples/calls ;; *) examples= ;; esac
folders="languages ${examples:+examples}"
all="$names $(echo "$links" | cut -f 1) $examples"
in_the_way "$all" "$had"

# The folder is named, because CARGO_TARGET_DIR or a configuration of Cargo can set another one, and
# older programs would be copied from this one then.
common="--manifest-path userland/Cargo.toml --target-dir userland/target --release --locked"
set -- $common
[ -z "$target" ] || set -- "$@" --target "$target"
# The program that makes the files of the languages runs here, so it is built for this machine.
here=
if [ "$(uname)" = Linux ]; then
    own=$(uname -m)-unknown-linux-musl
    [ -d "$(rustc --print target-libdir --target "$own")" ] || fail "the build needs this first: rustup target add $own"
    here="--target $own --config .cargo/static.toml"
fi
case $target in *-linux-musl)
    if [ "$(uname)" != Linux ] || command -v cc >/dev/null; then
        set -- "$@" --config "target.$target.linker='rust-lld'"
    else
        # Without cc, the small programs that run during the build are static too.
        set -- "$@" --config .cargo/static.toml
    fi ;;
esac
# ntpd keeps the time when it was built. That of the commit gives the same program every time.
if [ -z "${SOURCE_DATE_EPOCH:-}" ] && made=$(git log -1 --format=%ct 2>/dev/null); then
    export SOURCE_DATE_EPOCH="$made"
fi
# Cargo runs a job for each processor, and with too many of them for the memory, Linux kills one,
# and the build ends. vi, ex, and view take 1.7 GB each, often at the same time, and most others
# less than 1 GB. This prints how many the free memory has room for, if they are fewer than the
# processors. A container or a unit of systemd can have less than the machine: each control group
# that this runs in has its limit, and files that are only kept in memory make room. It asks no
# other program, because a small system may lack it.
fewer_jobs() {
    free=
    while read -r key value rest; do
        case $key in MemAvailable:) free=$((value * 1024)) ;; esac
    done < /proc/meminfo
    [ ! -r /proc/self/cgroup ] || while IFS=: read -r number kinds group; do
        case ,$kinds, in
            ,,) top=/sys/fs/cgroup limits="memory.max memory.high" used=memory.current total= ;;
            *,memory,*) top=/sys/fs/cgroup/memory limits=memory.limit_in_bytes used=memory.usage_in_bytes total=total_ ;;
            *) continue ;;
        esac
        # In a container the group can have its name outside, which is missing here. The top is its own then.
        while :; do
            now=0
            [ ! -r "$top$group/$used" ] || read -r now < "$top$group/$used"
            [ ! -r "$top$group/memory.stat" ] || while read -r key value; do
                case $key in "${total}active_file" | "${total}inactive_file") now=$((now - value)) ;; esac
            done < "$top$group/memory.stat"
            for limit in $limits; do
                [ -r "$top$group/$limit" ] && read -r most < "$top$group/$limit" || continue
                case $most in '' | *[!0-9]*) continue ;; esac
                [ -n "$free" ] && [ "$free" -le $((most - now)) ] || free=$((most - now))
            done
            case $group in /*) group=${group%/*} ;; *) break ;; esac
        done
    done < /proc/self/cgroup
    [ -n "$free" ] || return 0

    # The list of processors is like 0-3,8.
    processors=0
    while read -r key value; do
        [ "$key" = Cpus_allowed_list: ] || continue
        IFS=,
        for part in $value; do processors=$((processors + ${part#*-} - ${part%-*} + 1)); done
    done < /proc/self/status
    jobs=$((free / 1073741824))
    [ "$jobs" -ge 5 ] || jobs=$((jobs < 4 ? 1 : 2))
    [ "$jobs" -ge "$processors" ] || echo "$jobs"
}
if [ -z "${CARGO_BUILD_JOBS:-}" ] && [ -r /proc/meminfo ]; then
    # Without an answer, the number is Cargo's own.
    jobs=$(fewer_jobs 2>/dev/null) || jobs=
    if [ -n "$jobs" ]; then
        export CARGO_BUILD_JOBS="$jobs"
        echo "Building $jobs at once, for the memory that is free. CARGO_BUILD_JOBS sets another number."
    fi
fi
rm -rf userland/target/languages
cargo run $common $here -p bu-languages -- userland/languages userland/target/languages
all="$all $(cd userland/target && echo languages/*)"
in_the_way "$all" "$had"
cargo build "$@" $(printf ' -p %s' $names)
if [ -n "$examples" ]; then cargo build "$@" -p bu-sys --example calls; fi

new=$(mktemp -d "$dir/.wonderland-new.XXXXXX")
clear_up() {
    (cd "$new" && rm -f .list $all)
    for folder in $folders; do [ ! -d "$new/$folder" ] || rmdir "$new/$folder"; done
    rmdir "$new"
}
trap clear_up EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 141' PIPE
trap 'exit 143' TERM
built=userland/target/${target:+$target/}release
(cd "$built" && cp $names "$new/")
cp -R userland/target/languages "$new/"
if [ -n "$examples" ]; then
    mkdir "$new/examples"
    cp "$built/$examples" "$new/$examples"
fi
sh scripts/build-paths.sh "$new"
echo "$links" | while read -r link name; do ln -s "$name" "$new/$link"; done

write() { echo "$1" > "$new/.list" && mv -f "$new/.list" "$list"; }
made=$(state "$new" "$all")
old=$(echo "$had" | grep -v '^#') || :
in_the_way "$all" "$old
$made"
write "$head
$open
$made
$old"
for folder in $folders; do
    [ -d "$dir/$folder" ] || mkdir "$dir/$folder"
    mv -f "$new/$folder"/* "$dir/$folder/"
done
(cd "$new" && mv -f $(echo $all | tr ' ' '\n' | grep -v /) "$dir/")
gone=$(echo "$old" | cut -d ' ' -f 3 | grep -vxF -e "$(echo "$made" | cut -d ' ' -f 3)" | sort -u) || :
state "$dir" "$gone" | while read -r line; do
    name=${line##* }
    if echo "$old" | grep -qxF -e "$line"; then
        rm -f "$dir/$name"
    else
        echo "$dir/$name stays, because it has changed since this script put it there."
    fi
done
write "$head
$made"
[ -z "$update" ] || echo "$dir is up to date."
[ -z "$left" ] || echo "Left out:" $left
case ${target:-$(uname)} in *linux*)
    cat <<'END'
sudo, su, login, passwd, sshd, and the other commands that check or make a password need one more
program for the yescrypt ones of Debian. It has a license and a repository of its own:
https://github.com/ryanbreen/yescrypt-hash. Build it there, and install it as root, where only
root can change it: install -D -m 755 yescrypt-hash /usr/libexec/yescrypt-hash
END
esac
