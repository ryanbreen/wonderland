# syntax=docker/dockerfile:1
# Debian stable with Wonderland's commands in place of its own (see README.md):
#
#     docker build -t wonderland-debian -f container/Dockerfile .

# Debian 13.8, and its packages as they were on a day. The image itself asks Debian's usual servers.
ARG DEBIAN=debian:trixie@sha256:db311a288aef4e4e0a3c2c1de9a948150774c7a16ac449fc117c899faff8902c
ARG SNAPSHOT=20261226T000000Z
ARG RUST=rust:1.91-slim-trixie@sha256:f75071363e7f4771769d4cf81b1b7b290e607f4d4459e8731f6abdcee9982dc8

# bu, the static program that holds every command, built as the README of the repository says, and the
# commands that also get a file of their own (own-files says why). In one respect bu is not built as there:
# with opt-level 3 for bu itself. The commands that are packages with a level 3 of their own, such as grep
# and wc, have it only as separate programs. In bu they get the level of bu, which is s, and are up to nine
# times as slow. This way bu is as fast as the separate programs.
FROM --platform=$BUILDPLATFORM ${RUST} AS compiled
ARG TARGETARCH
WORKDIR /src
COPY rust-toolchain.toml ./
RUN rustup target add aarch64-unknown-linux-musl x86_64-unknown-linux-musl
COPY libs libs
COPY userland userland
COPY container/own-files ./
RUN set -eu; \
    own=$(grep -v '^#' own-files); \
    case $TARGETARCH in arm64) target=aarch64 ;; amd64) target=x86_64 ;; esac; \
    target=$target-unknown-linux-musl; \
    export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld; \
    cargo build --manifest-path userland/Cargo.toml --release --locked -p bu --target $target \
        --config profile.release.package.bu.opt-level=3; \
    cargo build --manifest-path userland/Cargo.toml --release --locked $(printf ' -p %s' $own) --target $target; \
    mkdir /programs; \
    cd userland/target/$target/release; \
    install -m 755 bu $own /programs/

# With a folder that has these programs already, `--build-context wonderland=FOLDER` leaves the stage above out.
FROM scratch AS wonderland
COPY --from=compiled /programs/ /

# Debian with the packages that have the originals.
FROM ${DEBIAN} AS originals
ARG SNAPSHOT
COPY scripts/debian-stable.tsv container/packages.sh /build/
RUN set -eu; \
    mv /etc/apt/sources.list.d/debian.sources /build/; \
    sed "s|^URIs: http://deb.debian.org/|URIs: http://snapshot.debian.org/archive/|; /^URIs:/s|\$|/$SNAPSHOT|; s|^Types: .*|&\nCheck-Valid-Until: no|" \
        /build/debian.sources > /etc/apt/sources.list.d/debian.sources; \
    apt-get -o Acquire::Retries=5 update; \
    DEBIAN_FRONTEND=noninteractive apt-get -o Acquire::Retries=5 install -y --no-install-recommends \
        $(sh /build/packages.sh /build/debian-stable.tsv) \
        ca-certificates openssl
# Two packages that conflict with another one above, for their programs alone (install.py says which).
RUN set -eu; cd /tmp; \
    apt-get -o Acquire::Retries=5 download cronie iputils-ping; \
    for package in cronie iputils-ping; do \
        mkdir -p /usr/lib/debian/$package; \
        dpkg-deb -x ${package}_*.deb /usr/lib/debian/$package; \
        printf '%s %s\n' $package "$(dpkg-deb -f ${package}_*.deb Version)" >> /build/unpacked; \
    done; \
    rm ./*.deb; \
    rm -rf /etc/ssh/ssh_host_* /var/log/apt/* /var/log/dpkg.log

# Ours in their place.
FROM originals AS swapped
COPY README.md container/install.py container/starters.tsv container/own-files /build/
COPY userland/man/pages /build/man
COPY --from=wonderland / /build/programs/
RUN set -eu; \
    python3 /build/install.py /build/programs; \
    mv /build/debian.sources /etc/apt/sources.list.d/; \
    dpkg-query -W -f='${Package} ${Version}\n' | cat - /build/unpacked > /usr/lib/wonderland/packages; \
    mandb -q; \
    rm -rf /build /var/lib/apt/lists/deb* /var/lib/apt/lists/snapshot*
COPY container/demos /usr/lib/wonderland/demos
COPY userland/batteries/fresh-scripts/software-engineering-word-counter /usr/lib/wonderland/demos/word-counter
COPY LICENSE-MIT LICENSE-APACHE NOTICE container/README.md /usr/share/doc/wonderland/
RUN set -eu; \
    cd /usr/lib/wonderland/demos; \
    chmod 755 demos squeeze fetch steps hosts host gather start; \
    ln -s ../../lib/wonderland/demos/demos ../../lib/wonderland/demos/squeeze ../../lib/wonderland/demos/fetch \
        ../../lib/wonderland/demos/steps ../../lib/wonderland/demos/hosts /usr/local/bin/

# One layer, because the originals were moved, and the layers below would keep them where they were.
FROM scratch
COPY --from=swapped / /
ENV PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin LANG=C.UTF-8
WORKDIR /root
CMD ["/usr/lib/wonderland/demos/start"]
