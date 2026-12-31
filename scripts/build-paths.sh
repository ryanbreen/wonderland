#!/bin/sh
# No program may say where it was built, because that names folders of a person's machine, and the
# same source would give other bytes in another folder. `trim-paths` in .cargo/config.toml sees to it,
# and this looks whether it did:
#
#   sh scripts/build-paths.sh FOLDER
#
# It runs in the checkout, where the programs in FOLDER were built, and names each one that holds a
# path of the checkout, the home folder, Cargo's registry, or the Rust toolchain.
# scripts/install.sh runs it for every build of all commands, that of the container too.
set -eu
[ $# = 1 ] && [ -d "$1" ] || { echo "usage: sh scripts/build-paths.sh FOLDER" >&2; exit 2; }
programs=$1

# The folders in the checkout, and not the checkout itself, because /src would be in every src/lib.rs.
set -- -e "${CARGO_HOME:-$HOME/.cargo}/" -e "${RUSTUP_HOME:-$HOME/.rustup}/" -e "$(rustc --print sysroot)/lib/rustlib/"
for part in "$PWD"/*/; do set -- "$@" -e "$part"; done
# A program can name /root or / for its own reasons.
case $HOME in / | /root) ;; *) set -- "$@" -e "${HOME%/}/" ;; esac

# grep has the status 1 where no file has any of them, as it should be.
found=$(LC_ALL=C find "$programs" -type f -exec grep -laF "$@" {} + || :)
[ -z "$found" ] || { printf 'build-paths.sh: %s has a path of this machine in it\n' $found >&2; exit 1; }
