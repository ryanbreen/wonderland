# kbd builds resizecons for x86 only, so its reference runs in an amd64 image of
# Debian trixie (the amd64 manifest of debian:trixie-slim), emulated on other hosts.
# kbd here is the same release, 2.7.1-2, as the arm64 image's.
FROM --platform=linux/amd64 debian@sha256:110eb7328fd5fe79e6ffe98b9049db1d444f645f6978f5b3575aefdf998d4dea
RUN apt-get update && apt-get install -y --no-install-recommends kbd \
    && dpkg-query -W -f='${Package}\t${Version}\n' kbd > /usr/share/bcapture-versions \
    && test -x /usr/bin/resizecons \
    && rm -rf /var/lib/apt/lists/*
