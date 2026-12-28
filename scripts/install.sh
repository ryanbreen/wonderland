#!/bin/sh
# Build every command as a program of its own, and copy them all into the new folder DIR:
#
#   sh scripts/install.sh [--target TARGET] [--privileged] [--object-tools] [--original-names] DIR
#
# On Linux the programs are static. Elsewhere they are for the system that this runs on.
# rustup target add TARGET brings what a static program needs. On a Linux without cc, the build
# needs the musl target of this machine's own processor too.
# A command's second name, such as mkfs.ext4 for mkfs-ext4, is a link to its program.
# The names that systems install set-user-ID or set-group-ID are left out, unless --privileged
# asks for them, and so are the object tools on macOS, unless --object-tools does.
# --original-names adds nginx and certbot, as links to teapot and waxseal.
# At the end it says where another program belongs, yescrypt-hash, which passwords of Debian need.
set -eu
fail() { echo "install.sh: $*" >&2; exit 1; }

target= privileged= tools= originals= dir=
[ "$(uname)" = Linux ] && target=$(uname -m)-unknown-linux-musl
while [ $# -gt 0 ]; do
    case $1 in
        --target) [ $# -gt 1 ] || fail "--target needs a value"; target=$2; shift ;;
        --privileged) privileged=yes ;;
        --object-tools) tools=yes ;;
        --original-names) originals=yes ;;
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

# The list of the commands, and the two lists in bu, a tool of the tests, that say what to leave out.
names=$(grep -v -e '^#' -e / userland/core.tsv)
listed() { sed -n "/^const $1:/,/^];/p" userland/crates/bu/src/bin/bu.rs | grep -o '"[^"]*"' | tr -d '"'; }
left=
[ -n "$privileged" ] || left=$(listed PRIVILEGED)
[ -n "$tools" ] || left="$left $(listed OBJECT_TOOLS)"
for name in $left; do names=$(echo "$names" | grep -vxF -e "$name"); done

set -- --manifest-path userland/Cargo.toml --release --locked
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
cargo build "$@" $(printf ' -p %s' $names)

for name in $names; do
    cp "userland/target/${target:+$target/}release/$name" "$dir/"
    case $name in
        bash) more=rbash ;;
        bracket) more='[' ;;
        cxxfilt) more=c++filt ;;
        dos2unix) more=mac2unix ;;
        unix2dos) more=unix2mac ;;
        fsck-* | mkfs-*) more=${name%%-*}.${name#*-} ;;
        mklost-found) more=mklost+found ;;
        setarch) more='i386 linux32 linux64 uname26 x86_64' ;;
        teapot) more=${originals:+nginx} ;;
        waxseal) more=${originals:+certbot} ;;
        *) more= ;;
    esac
    for link in $more; do ln -s "$name" "$dir/$link"; done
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
