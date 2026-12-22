# Debian, Alpine, and Fedora build procps without hugetop, so its reference runs in
# openSUSE Tumbleweed, whose procps package installs it. Tumbleweed is a rolling
# release: the digest pins the base, and each ORACLE row names the built image's ID
# and the installed procps version.
FROM opensuse/tumbleweed@sha256:ac37b47f9535e391fb7cccddd042657cb4937fc40f98a1a1bdb14049edca3b3f
RUN zypper --non-interactive install --no-recommends procps \
    && rpm -q --queryformat '%{NAME}\t%{VERSION}-%{RELEASE}\n' procps > /usr/share/bcapture-versions \
    && test -x /usr/bin/hugetop && test -x /usr/bin/timeout && test -x /usr/bin/env \
    && zypper --non-interactive clean --all
