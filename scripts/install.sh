#!/bin/sh
# Build every command as a program of its own, and copy them all into the new folder DIR:
#
#   sh scripts/install.sh [--target TARGET] [--privileged] [--object-tools] [--original-names] [--tests] DIR
#
# On Linux the programs are static. Elsewhere they are for the system that this runs on.
# rustup target add TARGET brings what a static program needs. On a Linux without cc, the build
# needs the musl target of this machine's own processor too.
# A command's second name, such as mkfs.ext4 for mkfs-ext4, is a link to its program.
# The names that systems install set-user-ID or set-group-ID are left out, unless --privileged
# asks for them, and so are the object tools on macOS, unless --object-tools does.
# --original-names adds nginx and certbot, as links to teapot and waxseal.
# --tests adds the folder examples on Linux, with a program that only strace's tests run.
# It fails if a program names a folder of this machine (build-paths.sh).
# At the end it says where another program belongs, yescrypt-hash, which passwords of Debian need.
set -eu
fail() { echo "install.sh: $*" >&2; exit 1; }

target= privileged= tools= originals= tests= dir=
[ "$(uname)" = Linux ] && target=$(uname -m)-unknown-linux-musl
while [ $# -gt 0 ]; do
    case $1 in
        --target) [ $# -gt 1 ] || fail "--target needs a value"; target=$2; shift ;;
        --privileged) privileged=yes ;;
        --object-tools) tools=yes ;;
        --original-names) originals=yes ;;
        --tests) tests=yes ;;
        -*) fail "unknown option: $1" ;;
        *) [ -z "$dir" ] || fail "give one folder"; dir=$1 ;;
    esac
    shift
done
[ -n "$dir" ] || fail "give the folder for the programs"
[ "$(uname)" = Darwin ] && [ -z "$target" ] || tools=yes
mkdir -p "$dir"
dir=$(cd "$dir" && pwd)
[ -z "$(ls -A "$dir")" ] || fail "$dir is not empty, and nothing in it is replaced: give a new folder"
cd "$(dirname "$0")/.."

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
# less than 1 GB.
if [ -z "${CARGO_BUILD_JOBS:-}" ] && [ -r /proc/meminfo ]; then
    jobs=$(awk -v most="$(nproc)" '/^MemAvailable:/ { n = $2 / 1048576; n = n < 3.5 ? 1 : n < 5 ? 2 : int(n); if (n < most) print n }' /proc/meminfo)
    if [ -n "$jobs" ]; then
        export CARGO_BUILD_JOBS="$jobs"
        echo "Building $jobs at once, for the memory that is free. CARGO_BUILD_JOBS sets another number."
    fi
fi
cargo build "$@" $(printf ' -p %s' $names)

(cd "userland/target/${target:+$target/}release" && cp $names "$dir/")
sh scripts/build-paths.sh "$dir"
case $tests$target in yes*linux*)
    cargo build "$@" -p bu-sys --example calls
    mkdir "$dir/examples"
    cp "userland/target/${target:+$target/}release/examples/calls" "$dir/examples/" ;;
esac
{ listed link; [ -z "$originals" ] || listed original; } | while read -r link name; do
    ln -s "$name" "$dir/$link"
done
[ -z "$left" ] || echo "Left out:" $left
case ${target:-$(uname)} in *linux*)
    cat <<'END'
sudo, su, login, passwd, sshd, and the other commands that check or make a password need one more
program for the yescrypt ones of Debian. It has a license and a repository of its own:
https://github.com/ryanbreen/yescrypt-hash. Build it there, and install it as root, where only
root can change it: install -D -m 755 yescrypt-hash /usr/libexec/yescrypt-hash
END
esac
