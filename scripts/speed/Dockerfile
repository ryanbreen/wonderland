# Debian 13 with the programs that the speed comparison times, as its packages were on a day.
FROM debian:trixie@sha256:db311a288aef4e4e0a3c2c1de9a948150774c7a16ac449fc117c899faff8902c
RUN set -eu; \
    sed -i "s|^URIs: http://deb.debian.org/|URIs: http://snapshot.debian.org/archive/|; /^URIs:/s|\$|/20261226T000000Z|; s|^Types: .*|&\nCheck-Valid-Until: no|" \
        /etc/apt/sources.list.d/debian.sources; \
    apt-get -o Acquire::Retries=5 update; \
    DEBIAN_FRONTEND=noninteractive apt-get -o Acquire::Retries=5 install -y --no-install-recommends \
        python3 gawk mawk procps bzip2 xz-utils zstd curl ca-certificates openssl man-db perl gettext locales vim-common groff-base; \
    rm -rf /var/lib/apt/lists/*
