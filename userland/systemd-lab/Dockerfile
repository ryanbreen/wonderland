# Debian stable with systemd as process 1, for beside.py.
FROM debian:stable-slim@sha256:a64d9dbf633e2a2503afac76be521dc25d9b5765150b30d31a3914d4ae969cab
RUN rm -f /etc/dpkg/dpkg.cfg.d/docker /etc/dpkg/dpkg.cfg.d/docker-clean
RUN apt-get update && apt-get install -y --no-install-recommends \
    systemd systemd-sysv dbus dbus-user-session libpam-systemd polkitd systemd-timesyncd \
    systemd-journal-remote init-system-helpers cron openssh-server nginx-light rsync logrotate \
    man-db procps python3 util-linux locales tzdata keyboard-configuration console-setup less \
    && rm -rf /var/lib/apt/lists/*
RUN sed -i 's/^# *en_US.UTF-8/en_US.UTF-8/;s/^# *de_DE.UTF-8/de_DE.UTF-8/' /etc/locale.gen && locale-gen
RUN useradd -m -s /bin/bash lab && systemctl mask systemd-udevd.service \
    systemd-modules-load.service sys-kernel-config.mount sys-kernel-debug.mount \
    sys-kernel-tracing.mount dev-hugepages.mount
STOPSIGNAL SIGRTMIN+3
CMD ["/sbin/init"]
