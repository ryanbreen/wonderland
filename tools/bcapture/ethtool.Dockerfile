# The image of linux.Dockerfile with Debian's ethtool, for the ethtool suite. ethtool.c, which
# is ours, answers it from a fixture in the place of a kernel with network ports.
FROM debian@sha256:db311a288aef4e4e0a3c2c1de9a948150774c7a16ac449fc117c899faff8902c AS kernel
RUN apt-get update && apt-get install -y --no-install-recommends gcc libc6-dev
COPY ethtool.c /
RUN gcc -std=gnu17 -Wall -Wextra -O2 -fPIC -shared -o /ethtool.so /ethtool.c

FROM breenix-bcapture-linux
RUN apt-get update && apt-get install -y --no-install-recommends ethtool \
    && dpkg-query -W -f='${Package}\t${Version}\n' ethtool >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*
COPY --from=kernel /ethtool.so /usr/lib/ethtool-kernel.so
RUN echo /usr/lib/ethtool-kernel.so > /etc/ld.so.preload
