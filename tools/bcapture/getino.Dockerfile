# getino is in util-linux 2.42, which the Debian release of linux.Dockerfile does not
# have yet, so its reference runs in Debian forky, pinned by digest. Each ORACLE row
# names the built image's ID and the installed util-linux-extra version.
FROM debian:forky-slim@sha256:bb5ddb306e3f22778718ecf5a431d5238d01301ff307429a3f0ca9f3fbd0015c
RUN apt-get update \
    && apt-get install -y --no-install-recommends util-linux-extra \
    && dpkg-query -W -f='${Package}\t${Version}\n' util-linux-extra > /usr/share/bcapture-versions \
    && test -x /usr/bin/getino && test -x /usr/bin/timeout && test -x /usr/bin/perl \
    && rm -rf /var/lib/apt/lists/*
