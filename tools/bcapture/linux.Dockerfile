# Debian no longer ships a standalone sysklogd klogd.
FROM alpine:3.20@sha256:d9e853e87e55526f6b2917df91a2115c36dd7c696a35be12163d44e6e2a4b6bc AS kernel-log
RUN apk add --no-cache sysklogd=1.5.1-r5 && cp "/$(apk info -L sysklogd | grep /klogd$)" /klogd

# The current distribution retired the classic wtmp and lastlog readers.
FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e AS records
RUN apt-get update && apt-get install -y --no-install-recommends util-linux login passwd bsdextrautils \
    && mkdir /records \
    && cp /usr/bin/faillog /usr/sbin/groupmems /records/ \
    && dpkg-query -W -f='${Package} ${Version}\n' passwd > /records/shadow-version \
    && cp /usr/bin/last /usr/bin/lastb /usr/bin/lastlog /usr/bin/mesg /usr/bin/utmpdump /records/ \
    && cp /usr/bin/write /records/ \
    && dpkg-query -W -f='${Package} ${Version}\n' util-linux login bsdextrautils > /records/versions

FROM debian:stable-slim@sha256:a64d9dbf633e2a2503afac76be521dc25d9b5765150b30d31a3914d4ae969cab
COPY --from=records /records /opt/records
COPY --from=kernel-log /klogd /opt/records/klogd
RUN apt-get update && apt-get install -y --no-install-recommends \
    debianutils dpkg sysvinit-utils watchdog cron inetutils-syslogd musl whois passwd adduser login \
    coreutils grep sed gawk diffutils findutils bc dc procps psmisc sysstat hexedit beep util-linux util-linux-extra uuid-runtime \
    lsof time pciutils usbutils adjtimex ncurses-bin tree openssh-client openssl rustc \
    iproute2 net-tools ifupdown hostname netcat-openbsd bind9-dnsutils bind9-host rdate tftp-hpa inetutils-telnet inetutils-ftp sendmail-bin \
    inetutils-inetd inetutils-ftpd inetutils-telnetd tftpd-hpa \
    inetutils-ping inetutils-traceroute iputils-tracepath iputils-clockdiff wget curl ntpsec \
    logrotate anacron m4 \
    moreutils pv locate ipcalc-ng fdisk dosfstools e2fsprogs mount parted \
    less ed vim nano man-db groff-base kbd xterm fbset bsdextrautils \
    gzip bzip2 xz-utils tar cpio binutils sharutils unzip zip zstd ncompress lzip lzop file gettext-base \
    && dpkg-query -W -f='${Package}\t${Version}\n' less ed vim nano man-db groff-base kbd xterm fbset \
        gzip bzip2 xz-utils tar cpio binutils sharutils unzip zip zstd ncompress lzip lzop file gettext-base \
        > /usr/share/bcapture-versions \
    && ln -sf inetutils-inetd /usr/sbin/inetd \
    && test -x /usr/sbin/hwclock && test -x /usr/bin/ssh && test -x /usr/bin/openssl \
    && rm -rf /var/lib/apt/lists/*

# The catalog cases of gettext and ngettext need a locale that is not C. The
# fixture's catalog was built with msgfmt.
RUN apt-get update && apt-get install -y --no-install-recommends gettext locales \
    && dpkg-query -W -f='${Package}\t${Version}\n' gettext locales >> /usr/share/bcapture-versions \
    && localedef -i fr_FR -f UTF-8 fr_FR.UTF-8 \
    && rm -rf /var/lib/apt/lists/*

# Linux extended attribute commands for the userland suites.
RUN apt-get update && apt-get install -y --no-install-recommends attr \
    && rm -rf /var/lib/apt/lists/*

# Disk maintenance tools and the stream relay.
RUN apt-get update && apt-get install -y --no-install-recommends logsave socat \
    && rm -rf /var/lib/apt/lists/*

# The privilege commands: sudo and visudo, and the console lock.
RUN apt-get update && apt-get install -y --no-install-recommends sudo vlock \
    && dpkg-query -W -f='${Package}\t${Version}\n' sudo vlock >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# With this library, top shows the memory nodes of a system.
RUN apt-get update && apt-get install -y --no-install-recommends libnuma1 \
    && dpkg-query -W -f='${Package}\t${Version}\n' libnuma1 >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# The SSH server, for sshd's option and configuration checks (-t). Its own
# package scripts would generate host keys; the suites supply their own.
RUN apt-get update && apt-get install -y --no-install-recommends openssh-server \
    && dpkg-query -W -f='${Package}\t${Version}\n' openssh-server >> /usr/share/bcapture-versions \
    && rm -f /etc/ssh/ssh_host_* \
    && rm -rf /var/lib/apt/lists/*

# The GNU accounting utilities: accton, sa, lastcomm, and dump-acct. Their
# package scripts would start accounting; the suites name their own files.
RUN apt-get update && apt-get install -y --no-install-recommends acct \
    && dpkg-query -W -f='${Package}\t${Version}\n' acct >> /usr/share/bcapture-versions \
    && rm -rf /var/log/account/* \
    && rm -rf /var/lib/apt/lists/*

# getsubids, which reads /etc/subuid and /etc/subgid (subuid(5)).
RUN apt-get update && apt-get install -y --no-install-recommends uidmap \
    && dpkg-query -W -f='${Package}\t${Version}\n' uidmap >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# The POSIX ACL commands: getfacl, setfacl, and chacl (acl(5)).
RUN apt-get update && apt-get install -y --no-install-recommends acl \
    && dpkg-query -W -f='${Package}\t${Version}\n' acl >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# arping, from iputils, which sends ARP requests on a packet socket (packet(7)).
# The package grants the program CAP_NET_RAW as a file capability, and under
# no-new-privileges the kernel refuses to run a program that carries one. A
# copy carries none, so arping runs as the guest's ordinary account runs it:
# without the capability, refused its packet socket.
RUN apt-get update && apt-get install -y --no-install-recommends iputils-arping \
    && dpkg-query -W -f='${Package}\t${Version}\n' iputils-arping >> /usr/share/bcapture-versions \
    && cp /usr/bin/arping /usr/bin/arping.plain && mv -f /usr/bin/arping.plain /usr/bin/arping \
    && rm -rf /var/lib/apt/lists/*

# xzdec and lzmadec, the small decoders from XZ Utils.
RUN apt-get update && apt-get install -y --no-install-recommends xzdec \
    && dpkg-query -W -f='${Package}\t${Version}\n' xzdec >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# info, the reader of GNU Texinfo's Info files.
RUN apt-get update && apt-get install -y --no-install-recommends info \
    && dpkg-query -W -f='${Package}\t${Version}\n' info >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# iputils's ping, which ping6 is by another name. Its package conflicts with
# inetutils-ping, which has another one, so it is unpacked beside it.
RUN apt-get update && cd /tmp && apt-get download iputils-ping \
    && dpkg-deb -x iputils-ping_*.deb /opt/iputils \
    && printf 'iputils-ping %s\n' "$(dpkg-deb -f iputils-ping_*.deb Version)" > /opt/iputils/version \
    && test -x /opt/iputils/usr/bin/ping6 \
    && apt-get install -y --no-install-recommends libidn2-0 \
    && rm -rf /tmp/iputils-ping_*.deb /var/lib/apt/lists/*

# patch, with ed for its ed scripts, xxd, the line-ending converters, and GNU which, which
# Debian's alternatives then put before debianutils' which.
RUN apt-get update && apt-get install -y --no-install-recommends patch xxd dos2unix gnu-which \
    && test "$(readlink -f /usr/bin/which)" = /usr/bin/which.gnu \
    && rm -rf /var/lib/apt/lists/*

# sysvinit's init tools and cronie's crond and cronnext. Their packages conflict with
# systemd's and with cron, so they are unpacked beside them.
RUN apt-get update && cd /tmp && apt-get download sysvinit-core cronie \
    && for package in sysvinit-core cronie; do \
        dpkg-deb -x "$package"_*.deb "/opt/$package" \
        && printf '%s %s\n' "$package" "$(dpkg-deb -f "$package"_*.deb Version)" > "/opt/$package/version" \
        || exit 1; \
    done \
    && rm -rf /tmp/*.deb /var/lib/apt/lists/*

# ncal, whose cal is the one that Debian 13 has.
RUN apt-get update && apt-get install -y --no-install-recommends ncal \
    && dpkg-query -W -f='${Package}\t${Version}\n' ncal >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# nginx with its modules for mail, streams, pictures, and style sheets, which a configuration has to load. No container starts the server that the package brings;
# the suites name their own configurations. Its first check makes the directories below
# /var/lib/nginx, which are for the user that a configuration without one means.
RUN apt-get update && apt-get install -y --no-install-recommends nginx libnginx-mod-mail libnginx-mod-stream \
        libnginx-mod-http-image-filter libnginx-mod-http-xslt-filter \
    && echo 'events {} http { server { listen 80; } }' > /tmp/none && nginx -t -c /tmp/none && rm /tmp/none /run/nginx.pid \
    && dpkg-query -W -f='${Package}\t${Version}\n' nginx >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# certbot, with the plug-in that answers for a zone by itself, and without those for the servers of
# other packages. No container has the service that starts its renewals.
RUN apt-get update && apt-get install -y --no-install-recommends certbot=4.0.0-2+deb13u1 python3-certbot-dns-standalone \
    && dpkg-query -W -f='${Package}\t${Version}\n' certbot >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# htop. Some of its cases show made-up processes, which bcapture mounts over /proc.
RUN apt-get update && apt-get install -y --no-install-recommends htop \
    && dpkg-query -W -f='${Package}\t${Version}\n' htop >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# traceroute, which goes before the one of inetutils-traceroute, and the readers of the databases
# in which Debian 13 keeps logins: last, which is in the package wtmpdb, and lastlog2.
RUN apt-get update && apt-get install -y --no-install-recommends traceroute wtmpdb lastlog2 libpam-wtmpdb libpam-lastlog2 \
    && update-alternatives --set traceroute /usr/bin/traceroute.db && test -x /usr/bin/last \
    && dpkg-query -W -f='${Package}\t${Version}\n' traceroute wtmpdb lastlog2 >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# jq, with the libraries of its package.
RUN apt-get update && apt-get install -y --no-install-recommends jq=1.7.1-6+deb13u4 \
    && dpkg-query -W -f='${Package}\t${Version}\n' jq >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*
# strace. bcapture mounts the program that makes the calls of its cases over the empty file.
RUN apt-get update && apt-get install -y --no-install-recommends strace=6.13+ds-1 \
    && dpkg-query -W -f='${Package}\t${Version}\n' strace >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/* && touch /usr/bin/calls

# tcpdump, with its libpcap. Its cases read packets from files, so no container captures any.
RUN apt-get update && apt-get install -y --no-install-recommends tcpdump \
    && dpkg-query -W -f='${Package}\t${Version}\n' tcpdump libpcap0.8t64 >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# screen. Each case starts sessions of its own.
RUN apt-get update && apt-get install -y --no-install-recommends screen \
    && dpkg-query -W -f='${Package}\t${Version}\n' screen >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# tmux. Each case starts a server of its own.
RUN apt-get update && apt-get install -y --no-install-recommends tmux \
    && dpkg-query -W -f='${Package}\t${Version}\n' tmux >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# rsync, with the libraries of its package. The other computer of its cases is in the same container.
RUN apt-get update && apt-get install -y --no-install-recommends rsync=3.5.0+ds1-0+deb13u2 \
    && dpkg-query -W -f='${Package}\t${Version}\n' rsync >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# systemctl, journalctl, timedatectl, hostnamectl, and localectl, with service and lsb_release. No systemd runs
# in a container of bcapture, so the cases read files or have a command line that is wrong.
RUN apt-get update && apt-get install -y --no-install-recommends systemd init-system-helpers lsb-release \
    && dpkg-query -W -f='${Package}\t${Version}\n' systemd init-system-helpers lsb-release >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# at and mail. No container has the service that starts at's jobs, and none delivers mail: the
# cases name another program for that.
RUN apt-get update && apt-get install -y --no-install-recommends at=3.2.5-2.2 bsd-mailx=8.1.2-0.20220412cvs-1.1 \
    && dpkg-query -W -f='${Package}\t${Version}\n' at bsd-mailx >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# make. Its cases write their makefiles and run them, and see no compiler.
RUN apt-get update && apt-get install -y --no-install-recommends make=4.4.1-2 \
    && dpkg-query -W -f='${Package}\t${Version}\n' make >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# ncdu, with the ncurses of its package.
RUN apt-get update && apt-get install -y --no-install-recommends ncdu \
    && dpkg-query -W -f='${Package}\t${Version}\n' ncdu >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# gpg, gpgv, gpg-agent, gpgconf, gpg-connect-agent, and pinentry. The cases have keys that were made for
# them alone, and no server of keys is ever asked.
RUN apt-get update && apt-get install -y --no-install-recommends gpg gpgv gpg-agent gpgconf pinentry-curses dirmngr \
    && dpkg-query -W -f='${Package}\t${Version}\n' gpg gpgv gpg-agent gpgconf pinentry-curses libgcrypt20 >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# dialog and whiptail, each with the library that draws its boxes.
RUN apt-get update && apt-get install -y --no-install-recommends dialog whiptail \
    && dpkg-query -W -f='${Package}\t${Version}\n' dialog whiptail >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# nft. Its cases have a network of their own, so nothing changes the rules of a host.
RUN apt-get update && apt-get install -y --no-install-recommends nftables=1.1.3-1 \
    && dpkg-query -W -f='${Package}\t${Version}\n' nftables libnftables1 libnftnl11 >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# ripgrep and fd, which Debian calls fdfind. The cases name it fd, as our program is named.
RUN apt-get update && apt-get install -y --no-install-recommends ripgrep fd-find \
    && ln -s fdfind /usr/bin/fd \
    && dpkg-query -W -f='${Package}\t${Version}\n' ripgrep fd-find >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*

# groff, whose package has the drivers for PDF and for pages of the web. groff-base is above.
RUN apt-get update && apt-get install -y --no-install-recommends groff=1.23.0-9 \
    && dpkg-query -W -f='${Package}\t${Version}\n' groff >> /usr/share/bcapture-versions \
    && rm -rf /var/lib/apt/lists/*
