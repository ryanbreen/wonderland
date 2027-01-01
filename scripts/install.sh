#!/bin/sh
# Build every command as a program of its own, and copy them all into the new folder DIR:
#
#   sh scripts/install.sh [--update] [--target TARGET] [--privileged] [--object-tools] [--system-names]
#                         [--original-names] [--tests] DIR
#
# --update takes the folder DIR that this made before. It builds everything into a new folder beside
# it, and when that is whole, the two change places and the old one goes. If anything fails before
# then, DIR stays as it is.
# On Linux the programs are static. Elsewhere they are for the system that this runs on.
# rustup target add TARGET brings what a static program needs. On a Linux without cc, the build
# needs the musl target of this machine's own processor too.
# A command's second name, such as mkfs.ext4 for mkfs-ext4, is a link to its program.
# The names that systems install set-user-ID or set-group-ID are left out, unless --privileged
# asks for them. For macOS, so are the object tools, unless --object-tools does, and the names that
# macOS needs for itself, such as sysctl and ifconfig, unless --system-names does.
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
list() { ls -A "$dir" || fail "$dir cannot be listed, so nobody knows what is in it: give another folder"; }
empty() {
    have=$(list) || exit 1
    [ -z "$have" ] || fail "$dir is not empty, and nothing in it is replaced: give a new folder, or --update"
}
[ -n "$update" ] || empty
cd "$(dirname "$0")/.."

# The programs go to $new. With --update that is a folder beside the old one, which may hold only what
# this script put there, because all of it goes.
new=$dir
if [ -n "$update" ]; then
    have=$(list) || exit 1
    [ -f "$dir/teapot" ] && [ -f "$dir/waxseal" ] || fail "$dir has no programs of this script: --update is for a folder that it made"
    known=$(grep -v -e '^#' -e / userland/core.tsv; grep -v '^#' userland/names.tsv | cut -f 2; echo examples; echo .DS_Store)
    other=$(echo "$have" | grep -vxF -e "$known") || :
    [ -z "$other" ] || fail "$dir has what is no command of Wonderland, and --update would remove it. Move it first:" $other
    new=$dir-new.$$
    mkdir "$new"
    trap 'rm -rf "$new"' EXIT
    trap 'exit 129' HUP
    trap 'exit 130' INT
    trap 'exit 141' PIPE
    trap 'exit 143' TERM
fi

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

# The folder is named, because CARGO_TARGET_DIR or a configuration of Cargo can set another one, and
# older programs would be copied from this one then.
set -- --manifest-path userland/Cargo.toml --target-dir userland/target --release --locked
[ -z "$target" ] || set -- "$@" --target "$target"
case $target in *-linux-musl)
    if [ "$(uname)" != Linux ] || command -v cc >/dev/null; then
        set -- "$@" --config "target.$target.linker='rust-lld'"
    else
        # Without cc, the small programs that run during the build are static too.
        own=$(uname -m)-unknown-linux-musl
        [ -d "$(rustc --print target-libdir --target "$own")" ] ||
            fail "without cc, the build needs this first: rustup target add $own"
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
cargo build "$@" $(printf ' -p %s' $names)

[ -n "$update" ] || empty
(cd "userland/target/${target:+$target/}release" && cp $names "$new/")
sh scripts/build-paths.sh "$new"
case $tests$target in yes*linux*)
    cargo build "$@" -p bu-sys --example calls
    mkdir "$new/examples"
    cp "userland/target/${target:+$target/}release/examples/calls" "$new/examples/" ;;
esac
{ listed link; [ -z "$originals" ] || listed original; } | while read -r link name; do
    ln -s "$name" "$new/$link"
done
# The new mv gives the two folders each other's names in one step. Where the system cannot do that, or
# cannot run the program, the old folder gets another name for a moment, and has it back if the new one
# cannot take its place. mv itself can be in the folder that is away.
if [ -n "$update" ]; then
    trap '' HUP INT PIPE TERM
    if ! "$new/mv" --exchange -T "$new" "$dir" 2>/dev/null; then
        old=$dir-old.$$
        mv "$dir" "$old"
        PATH=$PATH:$old
        if ! mv "$new" "$dir"; then
            mv "$old" "$dir" || fail "the programs of $dir are in $old now: give that folder its name back"
            fail "the new folder could not take the place of $dir, which is as it was"
        fi
        new=$old
    fi
    rm -rf "$new"
    trap - EXIT HUP INT PIPE TERM
    echo "$dir is up to date."
fi
[ -z "$left" ] || echo "Left out:" $left
case ${target:-$(uname)} in *linux*)
    cat <<'END'
sudo, su, login, passwd, sshd, and the other commands that check or make a password need one more
program for the yescrypt ones of Debian. It has a license and a repository of its own:
https://github.com/ryanbreen/yescrypt-hash. Build it there, and install it as root, where only
root can change it: install -D -m 755 yescrypt-hash /usr/libexec/yescrypt-hash
END
esac
