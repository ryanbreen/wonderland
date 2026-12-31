# syntax=docker/dockerfile:1
# Debian stable with Wonderland's commands in place of its own (see README.md):
#
#     docker build -t wonderland-debian -f container/Dockerfile .

# Debian 13.8, and its packages as they were on a day. The image itself asks Debian's usual servers.
ARG DEBIAN=debian:trixie@sha256:db311a288aef4e4e0a3c2c1de9a948150774c7a16ac449fc117c899faff8902c
ARG SNAPSHOT=20261230T000000Z
ARG RUST=rust:1.91-slim-trixie@sha256:f75071363e7f4771769d4cf81b1b7b290e607f4d4459e8731f6abdcee9982dc8

# Every command as a static program of its own, built as the README of the repository says.
FROM --platform=$BUILDPLATFORM ${RUST} AS compiled
ARG TARGETARCH
ARG SNAPSHOT
WORKDIR /src
COPY rust-toolchain.toml ./
COPY .cargo .cargo
RUN rustup target add aarch64-unknown-linux-musl x86_64-unknown-linux-musl
COPY libs libs
COPY userland userland
COPY scripts/install.sh scripts/build-paths.sh scripts/
# The compiler takes up to 1 GB for one command, so there is a job for each GB that is free, or one for each
# processor if those are fewer. What cargo leaves behind is not kept. The day of the packages is the time of the
# build for ntpd, which keeps it, so that the same source gives the same programs.
RUN set -eu; \
    case $TARGETARCH in arm64) target=aarch64 ;; amd64) target=x86_64 ;; esac; \
    jobs=$(awk -v most="$(nproc)" '/^MemAvailable:/ { n = int($2 / 1048576); print (n < 1 ? 1 : n > most ? most : n) }' /proc/meminfo); \
    echo "$jobs jobs at once"; \
    export SOURCE_DATE_EPOCH=$(date -ud "${SNAPSHOT%T*}" +%s); \
    CARGO_BUILD_JOBS=$jobs sh scripts/install.sh --target $target-unknown-linux-musl --privileged --original-names /programs; \
    rm -rf userland/target

# With a folder that has these programs already, `--build-context wonderland=FOLDER` leaves the stage above out.
FROM scratch AS wonderland
COPY --from=compiled /programs/ /

# What checks and makes Debian's yescrypt passwords for them. It is a port with a license of its own, so
# it has a repository of its own.
FROM --platform=$BUILDPLATFORM ${RUST} AS yescrypt
ARG TARGETARCH
ADD https://github.com/ryanbreen/yescrypt-hash.git#b766d3b79f2ae0a829f425970acc12fb804af84b /src
COPY scripts/build-paths.sh /
WORKDIR /src
RUN set -eu; \
    case $TARGETARCH in arm64) target=aarch64-unknown-linux-musl ;; amd64) target=x86_64-unknown-linux-musl ;; esac; \
    rustup target add $target; \
    cargo build --release --locked --target $target --config "target.$target.linker='rust-lld'" \
        --config "profile.release.strip='symbols'"; \
    install -D -m 755 target/$target/release/yescrypt-hash /out/usr/libexec/yescrypt-hash; \
    sh /build-paths.sh /out/usr/libexec; \
    install -D -m 644 yescrypt-hash.1 /out/usr/local/share/man/man1/yescrypt-hash.1; \
    install -D -m 644 -t /out/usr/share/doc/yescrypt-hash LICENSE README.md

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
# A package that conflicts with another one above, for its programs alone (install.py says which).
RUN set -eu; cd /tmp; \
    apt-get -o Acquire::Retries=5 download cronie; \
    mkdir -p /usr/lib/debian/cronie; \
    dpkg-deb -x cronie_*.deb /usr/lib/debian/cronie; \
    printf 'cronie %s\n' "$(dpkg-deb -f cronie_*.deb Version)" >> /build/unpacked; \
    rm ./*.deb; \
    rm -rf /var/log/apt/* /var/log/dpkg.log /var/lib/sendmail/dead.letter
# What the packages made for one machine alone: every container of the image would have the same keys, and
# anybody could read them. `ssh-keygen -A` and `/usr/share/sendmail/update_tls new` make new ones.
RUN rm -f /etc/ssh/ssh_host_* /etc/mail/tls/*.key /etc/mail/tls/*.crt /etc/mail/tls/*.csr; : > /etc/machine-id

# Ours in their place.
FROM originals AS swapped
COPY README.md userland/names.tsv container/install.py container/starters.tsv /build/
COPY userland/man/pages /build/man
COPY --from=wonderland / /build/programs/
COPY --from=yescrypt /out/ /
RUN set -eu; \
    python3 /build/install.py /build/programs; \
    mv /build/debian.sources /etc/apt/sources.list.d/; \
    dpkg-query -W -f='${Package} ${Version}\n' | cat - /build/unpacked > /usr/lib/wonderland/packages; \
    mandb -q; \
    rm -rf /build /var/log/alternatives.log /var/lib/apt/lists/deb* /var/lib/apt/lists/snapshot*
COPY container/demos /usr/lib/wonderland/demos
COPY userland/batteries/fresh-scripts/software-engineering-word-counter /usr/lib/wonderland/demos/word-counter
COPY LICENSE-MIT LICENSE-APACHE NOTICE NOTICE-LIBRARIES container/README.md /usr/share/doc/wonderland/
# The licenses that NOTICE names, in the same folders below it as in the repository.
COPY userland/NOTICE /usr/share/doc/wonderland/userland/
COPY userland/crates/bu-http/data/LICENSE-MPL-2.0.txt /usr/share/doc/wonderland/userland/crates/bu-http/data/
COPY userland/setfont/fonts/LICENSE-DejaVu /usr/share/doc/wonderland/userland/setfont/fonts/
RUN set -eu; \
    cd /usr/lib/wonderland/demos; \
    chmod 755 demos squeeze fetch steps search terminal hosts host gather start; \
    ln -s ../../lib/wonderland/demos/demos ../../lib/wonderland/demos/squeeze ../../lib/wonderland/demos/fetch \
        ../../lib/wonderland/demos/steps ../../lib/wonderland/demos/search ../../lib/wonderland/demos/terminal \
        ../../lib/wonderland/demos/hosts /usr/local/bin/

# One layer, because the originals were moved, and the layers below would keep them where they were.
FROM scratch
COPY --from=swapped / /
ENV PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin LANG=C.UTF-8
WORKDIR /root
CMD ["/usr/lib/wonderland/demos/start"]
