<!-- Written by `python3 scripts/reference-versions.py`. Do not edit it by hand. -->

# The versions Wonderland is compared with

The goal is for every command to match the version in the current Debian stable, which is
Debian 13 (trixie) today, and to follow it as it updates. This page says what each command
was really compared with, and Wonderland claims no other version. When Debian stable moves
to a new one, nothing here speaks for it until its output has been captured and compared.

Debian stable's versions are those in its package index, Debian 13.8 with its updates and
security updates, on 2026-12-29. The original's own version decides, so the revision of
Debian's package can differ. The 681 installed names stand like this:

| Names | Compared with |
|---|---|
| 647 | Debian stable's version, in every recorded case |
| 5 | [another version](#commands-on-another-version), or another project's program, in some cases or all |
| 14 | [another source's version](#commands-that-debian-stable-does-not-have), because no package in Debian stable has the command |
| 12 | [no original yet](#programs-with-no-original-or-no-record-of-one) |
| 3 | nothing to match: `bsh`, `psh`, and `tones` are Wonderland's own |

Each version was read from the records that captures keep, in
`userland/COMMAND/suite/golden/ORACLE`: a case's row names the original that gave the
expected output, or that read ours back, and its version. 681 names are installed, second
spellings such as `mkfs-ext2` for `mkfs.ext2` included. 666 of them have such records,
from 118 projects, and 12 have none. Being listed does not mean that every option works:
see the [status](../README.md#status).

An original gave a case's expected output when its bytes are in it, or its form is, where
the values are the system's own. Some records name an original that could not do that,
because it needs a console, for example, or whose answer ours does not follow, such as its
usage text, and some name none. Those 546 cases are Wonderland's own. They count for no
version here, and are [listed below](#cases-that-the-original-did-not-give).

## By project

A project's name links to where it announces new versions. The cases are the recorded
cases of these commands' suites. A name without a suite of its own, such as `linux32`,
which is `setarch`, shares its program's cases, which are counted once. Where the version
in Debian stable has a project's name before it, the command there is that project's, not
the one that these cases were run from.

| Project | Version | Debian 13 | Package it was run from | Cases | Commands |
|---|---|---|---|---|---|
| [GNU Coreutils](https://ftp.gnu.org/gnu/coreutils/) | 9.7 | same | coreutils 9.7-3 | 2,241 | `[ arch b2sum base32 base64 basename basenc bracket cat chcon chgrp chmod chown chroot cksum comm cp csplit cut date dd df dir dircolors dirname du echo env expand expr factor false fmt fold groups head hostid id install join link ln logname ls md5sum mkdir mkfifo mknod mktemp mv nice nl nohup nproc numfmt od paste pathchk pinky pr printenv printf ptx pwd readlink realpath rm rmdir runcon seq sha1sum sha224sum sha256sum sha384sum sha512sum shred shuf sleep sort split stat stdbuf stty sum sync tac tail tee test timeout touch tr true truncate tsort tty uname unexpand uniq unlink users vdir wc who whoami yes` |
| [GNU Grep](https://ftp.gnu.org/gnu/grep/) | 3.11 | same | grep 3.11-4+b1 | 232 | `egrep fgrep grep` |
| [GNU sed](https://ftp.gnu.org/gnu/sed/) | 4.9 | same | sed 4.9-2+deb13u1 | 161 | `sed` |
| [GNU Awk](https://ftp.gnu.org/gnu/gawk/) | 5.2.1 | same | gawk 1:5.2.1-2+b2 | 407 | `awk gawk` |
| [GNU Awk](https://ftp.gnu.org/gnu/gawk/) | 5.4.2 | 5.2.1 | unknown (Homebrew) | 1 | `gawk` |
| [GNU Findutils](https://ftp.gnu.org/gnu/findutils/) | 4.10.0 | same | findutils 4.10.0-3, locate 4.10.0-3 | 229 | `find locate updatedb xargs` |
| [GNU Diffutils](https://ftp.gnu.org/gnu/diffutils/) | 3.10 | same | diffutils 1:3.10-4 | 254 | `cmp diff diff3 sdiff` |
| [GNU patch](https://ftp.gnu.org/gnu/patch/) | 2.8 | same | patch 2.8-2+deb13u1 | 199 | `patch` |
| [GNU bc](https://ftp.gnu.org/gnu/bc/) | 1.07.1 | same | bc 1.07.1-4+b1, dc 1.07.1-4+b1 | 106 | `bc dc` |
| [GNU M4](https://ftp.gnu.org/gnu/m4/) | 1.4.19 | same | m4 1.4.19-8 | 72 | `m4` |
| [GNU Make](https://ftp.gnu.org/gnu/make/) | 4.4.1 | same | make 4.4.1-2 | 301 | `gmake make` |
| [GNU which](https://ftp.gnu.org/gnu/which/) | 2.21 | same | gnu-which 2.21+dfsg-5+b1 | 12 | `which` |
| [GNU Time](https://ftp.gnu.org/gnu/time/) | 1.9 | same | time 1.9-0.2+b1 | 4 | `time` |
| [file](https://astron.com/pub/file/) | 5.46 | same | file 1:5.46-5 | 179 | `file` |
| [tree](https://gitlab.com/OldManProgrammer/unix-tree/-/tags) | 2.2.1 | same | tree 2.2.1-1 | 64 | `tree` |
| [pv](https://www.ivarch.com/programs/pv.shtml) | 1.9.31 | same | pv 1.9.31-1 | 50 | `pv` |
| [moreutils](https://tracker.debian.org/pkg/moreutils) | 0.69 | same | moreutils 0.69-1+b1 | 5 | `ts` |
| [dos2unix](https://dos2unix.sourceforge.io/) | 7.5.2 | same | dos2unix 7.5.2-1+b1 | 44 | `dos2unix mac2unix unix2dos unix2mac` |
| [GNU tar](https://ftp.gnu.org/gnu/tar/) | 1.35 | same | tar 1.35+dfsg-3.1 | 435 | `tar` |
| [GNU Gzip](https://ftp.gnu.org/gnu/gzip/) | 1.13 | same | gzip 1.13-1+deb13u1 | 226 | `gunzip gzexe gzip uncompress zcat zcmp zdiff zegrep zfgrep zforce zgrep zless zmore znew` |
| [bzip2](https://sourceware.org/bzip2/) | 1.0.8 | same | bzip2 1.0.8-6 | 185 | `bunzip2 bzcat bzcmp bzdiff bzegrep bzfgrep bzgrep bzip2 bzip2recover bzless bzmore` |
| [XZ Utils](https://github.com/tukaani-project/xz/releases) | 5.8.1 | same | xz-utils 5.8.1-1+deb13u2, xzdec 5.8.1-1+deb13u2 | 491 | `lzcat lzcmp lzdiff lzegrep lzfgrep lzgrep lzless lzma lzmadec lzmainfo lzmore unlzma unxz xz xzcat xzcmp xzdec xzdiff xzegrep xzfgrep xzgrep xzless xzmore` |
| [Zstandard](https://github.com/meta/zstd/releases) | 1.5.7 | same | zstd 1.5.7+dfsg-1+deb13u1 | 210 | `unzstd zstd zstdcat zstdgrep zstdless zstdmt` |
| [Zip](https://infozip.sourceforge.net/Zip.html) | 3.0 | same | zip 3.0-15+deb13u1 | 116 | `zip zipnote zipsplit` |
| [UnZip](https://infozip.sourceforge.net/UnZip.html) | 6.0 | same | unzip 6.0-29+deb13u1 | 212 | `funzip unzip zip zipinfo` |
| [GNU cpio](https://ftp.gnu.org/gnu/cpio/) | 2.15 | same | cpio 2.15+dfsg-2 | 144 | `cpio` |
| [lzop](https://www.lzop.org/) | 1.04 | same | lzop 1.04-2+b1 | 99 | `lzop` |
| [GNU Sharutils](https://ftp.gnu.org/gnu/sharutils/) | 4.15.2 | same | sharutils 1:4.15.2-12 | 79 | `shar unshar uudecode uuencode` |
| [GNU Bash](https://ftp.gnu.org/gnu/bash/) | 5.2.37 | same | bash 5.2.37-2+b10 | 339 | `bash rbash` |
| [dash](https://tracker.debian.org/pkg/dash) | 0.5.12 | same | dash 0.5.12-12 | 90 | `dash` |
| [Vim](https://github.com/vim/vim/tags) | 9.1.1230 | same | vim 2:9.1.1230-2+deb13u2, xxd 2:9.1.1230-2+deb13u2 | 608 | `ex vi view vimdiff xxd` |
| [GNU nano](https://ftp.gnu.org/gnu/nano/) | 8.4 | same | nano 8.4-1+deb13u1 | 138 | `nano rnano` |
| [GNU ed](https://ftp.gnu.org/gnu/ed/) | 1.21.1 | same | ed 1.21.1-1 | 82 | `ed red` |
| [hexedit](https://github.com/pixel/hexedit/tags) | 1.6 | same | hexedit 1.6-2 | 15 | `hexedit` |
| [GNU less](https://www.greenwoodsoftware.com/less/) | 668 | same | less 668-1 | 193 | `less lessecho lesskey` |
| [man-db](https://download.savannah.nongnu.org/releases/man-db/) | 2.13.1 | same | man-db 2.13.1-1 | 334 | `accessdb apropos catman lexgrog man man-recode manconv mandb manpath whatis zsoelim` |
| [GNU groff](https://ftp.gnu.org/gnu/groff/) | 1.23.0 | same | groff-base 1.23.0-9 | 309 | `groff grops grotty nroff pic preconv soelim troff` |
| [GNU Texinfo](https://ftp.gnu.org/gnu/texinfo/) | 7.1.1 | same | info 7.1.1-1+b1 | 98 | `info` |
| [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | 2.41.5 | same | bsdextrautils 2.41.5-0+deb13u1, bsdutils 1:2.41.5-0+deb13u1, fdisk 2.41.5-0+deb13u1, login 1:4.16.0-2+really2.41.5-0+deb13u1, mount 2.41.5-0+deb13u1, util-linux 2.41.5-0+deb13u1, util-linux-extra 2.41.5-0+deb13u1, uuid-runtime 2.41.5-0+deb13u1 | 1,988 | `agetty bits blkdiscard blkid blockdev cfdisk chcpu chmem choom chrt col colcrt colrm column coresched ctrlaltdel dmesg enosys exch fadvise fallocate fdisk fincore findfs findmnt flock fsck fsck-minix fsck.minix fsfreeze fstrim getopt getty hardlink hd hexdump hwclock i386 ionice ipcmk ipcrm ipcs isosize linux32 linux64 logger login look losetup lsblk lscpu lsfd lsipc lsirq lslocks lslogins lsmem lsns mcookie mkfs mkfs-minix mkfs.minix mkswap more mount mountpoint namei newgrp nologin nsenter partx pipesz prlimit readprofile rename renice resizepart rev rtcwake runuser script scriptlive scriptreplay setarch setpriv setsid setterm sfdisk sg su sulogin swaplabel swapoff swapon switch_root taskset uclampset ul umount uname26 unshare uuidgen uuidparse waitpid wall wdctl whereis wipefs x86_64` |
| [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | 2.38.1 | no package | bsdextrautils 2.38.1-5+deb12u4, util-linux 2.38.1-5+deb12u3, util-linux 2.38.1-5+deb12u4 | 28 | `lastb mesg utmpdump write` |
| [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | 2.42.4 | no package | util-linux 2.42.4-2.fc46, util-linux-extra 2.42.4-1 | 35 | `getino irqtop lsclocks` |
| [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | 2.41.6 | no package | util-linux 2.41.6-1.fc43 | 14 | `addpart delpart` |
| [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | 2.41.6 | shadow-utils 4.17.5 | util-linux 2.41.6-1.fc43 | 1 | `chsh` |
| [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | 2.38.1 | wtmpdb 0.73.0 | util-linux 2.38.1-5+deb12u4 | 22 | `last` |
| [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | 2.42.4 | 2.41.5 | util-linux-extra 2.42.4-1 | 7 | `lsirq` |
| [systemd](https://github.com/systemd/systemd/tags) | 257.13 | same | systemd 257.13-1~deb13u1 | 295 | `hostnamectl journalctl localectl systemctl timedatectl` |
| [lsb-release](https://tracker.debian.org/pkg/lsb-release-minimal) | 12.1 | same | lsb-release 12.1-1 | 7 | `lsb_release` |
| [init-system-helpers](https://tracker.debian.org/pkg/init-system-helpers) | 1.69~deb13u1 | same | init-system-helpers 1.69~deb13u1 | 4 | `service` |
| [ncal](https://tracker.debian.org/pkg/bsdmainutils) | 12.1.8+b1 | same | ncal 12.1.8+b1 | 21 | `cal` |
| [procps](https://gitlab.com/procps-ng/procps/-/tags) | 4.0.4 | same | procps 2:4.0.4-9 | 291 | `free kill pgrep pidwait pkill pmap ps pwdx skill slabtop snice sysctl tload top uptime vmstat w watch` |
| [procps](https://gitlab.com/procps-ng/procps/-/tags) | 4.0.7 | no package | procps 4.0.7-2.1 | 10 | `hugetop` |
| [psmisc](https://gitlab.com/psmisc/psmisc/-/tags) | 23.7 | same | psmisc 23.7-2 | 39 | `fuser killall peekfd prtstat pslog pstree` |
| [lsof](https://github.com/lsof-org/lsof/releases) | 4.99.4 | same | lsof 4.99.4+dfsg-2 | 17 | `lsof` |
| [sysstat](https://github.com/sysstat/sysstat/tags) | 12.7.5 | same | sysstat 12.7.5-2+b2 | 42 | `iostat mpstat pidstat sa2 sadc sadf sar` |
| [shadow-utils](https://github.com/shadow-maint/shadow/releases) | 4.17.5 | same | passwd 1:4.17.5-0+deb13u1, uidmap 1:4.17.5-0+deb13u1 | 166 | `chage chfn chgpasswd chpasswd chsh expiry getsubids gpasswd groupadd groupdel groupmod grpck grpconv grpunconv newgidmap newuidmap newusers passwd pwck pwconv pwunconv useradd userdel usermod` |
| [shadow-utils](https://github.com/shadow-maint/shadow/releases) | 4.13.1 | no package | login 1:4.13.1+dfsg1-0+deb12u1, passwd 1:4.13.1+dfsg1-0+deb12u1 | 15 | `faillog groupmems lastlog` |
| [adduser](https://tracker.debian.org/pkg/adduser) | 3.152 | same | adduser 3.152 | 22 | `addgroup adduser delgroup deluser` |
| [sudo](https://www.sudo.ws/releases/stable/) | 1.9.16p2 | same | sudo 1.9.16p2-3+deb13u9 | 98 | `sudo sudoedit sudoreplay visudo` |
| [Linux-PAM](https://github.com/linux-pam/linux-pam/releases) | 1.7.0 | same | libpam-modules-bin 1.7.0-5 | 11 | `faillock` |
| [Google Authenticator](https://tracker.debian.org/pkg/google-authenticator) | 20191231 | same | libpam-google-authenticator 20191231-2.1+b1 | 30 | `google-authenticator` |
| [cron](https://tracker.debian.org/pkg/cron) | 3.0pl1 | same | cron 3.0pl1-197 | 18 | `cron crontab` |
| [cron](https://tracker.debian.org/pkg/cron) | 3.0pl1 | cronie 1.7.2 | cron 3.0pl1-197 | 1 | `crond` |
| [cronie](https://github.com/cronie-crond/cronie/releases) | 1.7.2 | same | cronie 1.7.2-4 | 20 | `cronnext` |
| [anacron](https://tracker.debian.org/pkg/anacron) | 2.3 | same | anacron 2.3-43 | 5 | `anacron` |
| [logrotate](https://github.com/logrotate/logrotate/releases) | 3.22.0 | same | logrotate 3.22.0-1+b2 | 12 | `logrotate` |
| [sysvinit](https://github.com/slicer69/sysvinit/releases) | 3.14 | same | sysvinit-core 3.14-4, sysvinit-utils 3.14-4 | 36 | `halt killall5 pidof poweroff reboot runlevel shutdown telinit` |
| [GNU Accounting Utilities](https://ftp.gnu.org/gnu/acct/) | 6.6.4 | same | acct 6.6.4-8 | 156 | `ac accton dump-acct dump-utmp lastcomm sa` |
| [sysklogd](https://github.com/troglobit/sysklogd/releases) | 1.5.1 | no package | sysklogd 1.5.1-r5 | 2 | `klogd` |
| [dpkg](https://tracker.debian.org/pkg/dpkg) | 1.22.22 | same | dpkg 1.22.22 | 50 | `start-stop-daemon` |
| [debianutils](https://tracker.debian.org/pkg/debianutils) | 5.23.2 | same | debianutils 5.23.2 | 15 | `run-parts` |
| [watchdog](https://sourceforge.net/projects/watchdog/files/watchdog/) | 5.16 | same | watchdog 5.16-1.1 | 13 | `watchdog` |
| [adjtimex](https://tracker.debian.org/pkg/adjtimex) | 1.29 | same | adjtimex 1.29-12 | 5 | `adjtimex` |
| [GNU C Library](https://ftp.gnu.org/gnu/glibc/) | 2.41 | same | libc-bin 2.41-12+deb13u5, libc-bin 2.41-12+deb13u6 | 188 | `getconf getent iconv ldd locale localedef tzselect zdump zic` |
| [GNU gettext](https://ftp.gnu.org/gnu/gettext/) | 0.23.1 | same | gettext-base 0.23.1-2 | 107 | `envsubst gettext ngettext` |
| [curl](https://curl.se/changes.html) | 8.14.1 | same | curl 8.14.1-2+deb13u7 | 1,077 | `curl` |
| [GNU Wget](https://ftp.gnu.org/gnu/wget/) | 1.25.0 | same | wget 1.25.0-2 | 245 | `wget` |
| [nginx](https://nginx.org/en/CHANGES-1.26) | 1.26.3 | same | nginx 1.26.3-3+deb13u12 | 144 | `teapot` |
| [Certbot](https://eff-certbot.readthedocs.io/) | 4.0.0 | same | certbot 4.0.0-2+deb13u1 | 91 | `waxseal` |
| [OpenSSH](https://www.openssh.org/releasenotes.html) | 10.0p1 | same | openssh-client 1:10.0p1-7+deb13u4, openssh-server 1:10.0p1-7+deb13u4, openssh-sftp-server 1:10.0p1-7+deb13u4 | 136 | `scp sftp sftp-server ssh ssh-add ssh-agent ssh-copy-id ssh-keygen ssh-keyscan sshd` |
| [OpenSSL](https://openssl-library.org/news/) | 3.5.10 | same | openssl 3.5.10-1~deb13u1 | 864 | `openssl` |
| [GnuPG](https://gnupg.org/) | 2.4.7 | same | gpg 2.4.7-21+deb13u1+b5, gpg-agent 2.4.7-21+deb13u1+b5, gpgconf 2.4.7-21+deb13u1+b5, gpgv 2.4.7-21+deb13u1+b5 | 776 | `gpg gpg-agent gpg-connect-agent gpgconf gpgv` |
| [nftables](https://www.netfilter.org/projects/nftables/) | 1.1.3 | same | nftables 1.1.3-1 | 490 | `nft` |
| [iproute2](https://www.kernel.org/pub/linux/utils/net/iproute2/) | 6.15.0 | same | iproute2 6.15.0-1 | 285 | `ip ss` |
| [ethtool](https://www.kernel.org/pub/software/network/ethtool/) | 6.14.2 | same | ethtool 1:6.14.2-1 | 142 | `ethtool` |
| [net-tools](https://sourceforge.net/projects/net-tools/files/) | 2.10 | same | net-tools 2.10-1.3 | 230 | `arp ifconfig ipmaddr iptunnel nameif netstat route` |
| [iputils](https://github.com/iputils/iputils/releases) | 20240905 | same | iputils-arping 3:20240905-3, iputils-clockdiff 3:20240905-3, iputils-ping 3:20240905-3, iputils-tracepath 3:20240905-3 | 75 | `arping clockdiff ping ping6 tracepath` |
| [GNU Inetutils](https://ftp.gnu.org/gnu/inetutils/) | 2.6 | same | inetutils-ftp 2:2.6-3+deb13u3, inetutils-ftpd 2:2.6-3+deb13u3, inetutils-inetd 2:2.6-3+deb13u3, inetutils-syslogd 2:2.6-3+deb13u3, inetutils-telnet 2:2.6-3+deb13u3, inetutils-telnetd 2:2.6-3+deb13u3 | 55 | `ftp ftpd inetd syslogd telnet telnetd` |
| [traceroute](https://sourceforge.net/projects/traceroute/files/traceroute/) | 2.1.6 | same | traceroute 1:2.1.6-1 | 10 | `traceroute` |
| [wtmpdb](https://github.com/thkukuk/wtmpdb/releases) | 0.73.0 | same | wtmpdb 0.73.0-3+deb13u1 | 8 | `last` |
| [BIND 9](https://downloads.isc.org/isc/bind9/) | 9.20.30 | same | bind9-dnsutils 1:9.20.30-1~deb13u1, bind9-host 1:9.20.30-1~deb13u1 | 231 | `dig host nslookup` |
| [whois](https://tracker.debian.org/pkg/whois) | 5.6.3 | same | whois 5.6.3 | 30 | `mkpasswd whois` |
| [OpenBSD netcat](https://tracker.debian.org/pkg/netcat-openbsd) | 1.229 | same | netcat-openbsd 1.229-1 | 38 | `nc` |
| [socat](http://www.dest-unreach.org/socat/) | 1.8.0.3 | same | socat 1.8.0.3-1+deb13u1 | 36 | `socat` |
| [tftp-hpa](https://www.kernel.org/pub/software/network/tftp/) | 5.2+20240610 | same | tftp-hpa 5.2+20240610-3, tftpd-hpa 5.2+20240610-3 | 11 | `tftp tftpd` |
| [hostname](https://tracker.debian.org/pkg/hostname) | 3.25 | same | hostname 3.25 | 18 | `dnsdomainname domainname hostname nisdomainname ypdomainname` |
| [ifupdown](https://tracker.debian.org/pkg/ifupdown) | 0.8.44 | same | ifupdown 0.8.44+deb13u1 | 82 | `ifdown ifquery ifup` |
| [ipcalc-ng](https://gitlab.com/ipcalc/ipcalc/-/tags) | 1.0.3 | same | ipcalc-ng 1.0.3-2+b1 | 56 | `ipcalc` |
| [NTPsec](https://ftp.ntpsec.org/pub/releases/) | 1.2.3 | same | ntpsec 1.2.3+dfsg1-8 | 3 | `ntpd` |
| [rdate](https://github.com/resurrecting-open-source-projects/openrdate/tags) | 1.11 | same | rdate 1:1.11-3+b1 | 17 | `rdate` |
| [Sendmail](https://ftp.sendmail.org/) | 8.18.1 | same | sendmail-bin 8.18.1-6+b1 | 19 | `mailq newaliases sendmail` |
| [GNU Binutils](https://ftp.gnu.org/gnu/binutils/) | 2.44 | same | binutils 2.44-3 | 395 | `addr2line ar c++filt cxxfilt elfedit nm objcopy objdump ranlib readelf size strings strip` |
| [e2fsprogs](https://www.kernel.org/pub/linux/kernel/people/tytso/e2fsprogs/) | 1.47.2 | same | e2fsprogs 1.47.2-3+b12, logsave 1.47.2-3+b12 | 346 | `badblocks chattr debugfs dumpe2fs e2freefrag e2fsck e2image e2label e2undo filefrag fsck-ext2 fsck-ext3 fsck-ext4 fsck.ext2 fsck.ext3 fsck.ext4 logsave lsattr mke2fs mkfs-ext2 mkfs-ext3 mkfs-ext4 mkfs.ext2 mkfs.ext3 mkfs.ext4 mklost+found mklost-found resize2fs tune2fs` |
| [dosfstools](https://github.com/dosfstools/dosfstools/releases) | 4.2 | same | dosfstools 4.2-1.2 | 121 | `dosfsck dosfslabel fatlabel fsck-fat fsck-msdos fsck-vfat fsck.fat fsck.msdos fsck.vfat mkdosfs mkfs-fat mkfs-msdos mkfs-vfat mkfs.fat mkfs.msdos mkfs.vfat` |
| [GNU Parted](https://ftp.gnu.org/gnu/parted/) | 3.6 | same | parted 3.6-5+deb13u1 | 137 | `parted partprobe` |
| [acl](https://download.savannah.nongnu.org/releases/acl/) | 2.3.2 | same | acl 2.3.2-2+b1 | 129 | `chacl getfacl setfacl` |
| [attr](https://download.savannah.nongnu.org/releases/attr/) | 2.5.2 | same | attr 1:2.5.2-3 | 13 | `attr getfattr setfattr` |
| [pciutils](https://www.kernel.org/pub/software/utils/pciutils/) | 3.13.0 | same | pciutils 1:3.13.0-2 | 84 | `lspci` |
| [usbutils](https://www.kernel.org/pub/linux/utils/usb/usbutils/) | 018 | same | usbutils 1:018-2 | 9 | `lsusb` |
| [GNU ncurses](https://ftp.gnu.org/gnu/ncurses/) | 6.5+20250216 | same | ncurses-bin 6.5+20250216-2 | 167 | `captoinfo clear infocmp infotocap reset tabs tic toe tput tset` |
| [kbd](https://www.kernel.org/pub/linux/utils/kbd/) | 2.7.1 | same | kbd 2.7.1-2 | 148 | `chvt deallocvt dumpkeys fgconsole getkeycodes kbd_mode kbdinfo kbdrate loadkeys loadunimap mapscrn psfaddtable psfgettable psfstriptable psfxtable resizecons setfont setkeycodes setleds setvtrgb showconsolefont showkey unicode_start unicode_stop` |
| [vlock](https://tracker.debian.org/pkg/vlock) | 2.2.2 | same | vlock 2.2.2-12+b1 | 3 | `vlock` |
| [fbset](https://tracker.debian.org/pkg/fbset) | 2.1 | same | fbset 2.1-34 | 3 | `fbset` |
| [beep](https://github.com/spkr-beep/beep/releases) | 1.4.9 | same | beep 1.4.9-1.1+b1 | 4 | `beep` |
| [htop](https://github.com/htop-dev/htop/releases) | 3.4.1 | same | htop 3.4.1-5 | 66 | `htop` |
| [ncdu](https://dev.yorhel.nl/ncdu) | 1.22 | same | ncdu 1.22-1 | 51 | `ncdu` |
| [ripgrep](https://github.com/BurntSushi/ripgrep/releases) | 14.1.1 | same | ripgrep 14.1.1-1+b4 | 191 | `rg` |
| [fd](https://github.com/sharkdp/fd/releases) | 10.2.0 | same | fd-find 10.2.0-1+b5 | 83 | `fd fdfind` |
| [dialog](https://invisible-island.net/dialog/dialog.html) | 1.3-20250116 | same | dialog 1.3-20250116-1 | 144 | `dialog` |
| [newt](https://pagure.io/newt) | 0.52.25 | same | whiptail 0.52.25-1 | 51 | `whiptail` |
| [jq](https://github.com/jqlang/jq/releases) | 1.7.1 | same | jq 1.7.1-6+deb13u4 | 101 | `jq` |
| [GNU screen](https://ftp.gnu.org/gnu/screen/) | 4.9.1 | same | screen 4.9.1-3 | 56 | `screen` |
| [strace](https://github.com/strace/strace/releases) | 6.13 | same | strace 6.13+ds-1 | 106 | `strace` |
| [tcpdump](https://www.tcpdump.org/release/) | 4.99.5 | same | tcpdump 4.99.5-2 | 80 | `tcpdump` |
| [rsync](https://rsync.samba.org/ftp/rsync/) | 3.5.0 | same | rsync 3.5.0+ds1-0+deb13u2 | 179 | `rsync rsync-ssl` |
| [tmux](https://github.com/tmux/tmux/releases) | 3.5a | same | tmux 3.5a-3 | 108 | `tmux` |
| [at](https://tracker.debian.org/pkg/at) | 3.2.5 | same | at 3.2.5-2.2 | 39 | `at atd atq atrm batch` |
| [bsd-mailx](https://tracker.debian.org/pkg/bsd-mailx) | 8.1.2-0.20220412cvs | same | bsd-mailx 8.1.2-0.20220412cvs-1.1 | 39 | `mail mailx` |
| [xterm](https://invisible-island.net/xterm/xterm.log.html) | 398 | same | xterm 398-1 | 6 | `resize` |

`zip`: Zip gave the expected output. UnZip read back archives that our `zip` made.

`inetd`: Debian 13 has GNU's as `inetutils-inetd`. Its `inetd`, in `openbsd-inetd`, is
another program.

`ipcalc`: Debian 13 has ipcalc-ng's as `ipcalc-ng`. Its `ipcalc` package is another
program.

`which`: Debian 13 has GNU's as `gnu-which`. Its default `which` is the one in
debianutils.

`at`: The reference has one folder of jobs, so the suites of the five commands give theirs
with `--spool`, which it lacks. It ran the same commands over the same files in its own.

## Commands on another version

Some of these commands' cases, or all of them, came from a version that Debian stable does
not have, or from another project's program than the one that has the name there. Those
cases are to be captured again from Debian stable's.

| Program | Versions, with the cases from each | Debian 13 | Note |
|---|---|---|---|
| `chsh` | shadow-utils 4.17.5 (8), util-linux 2.41.6 (1) | 4.17.5 | Debian's `chsh` has no `-l`, so that case ran util-linux's. |
| `crond` | cron 3.0pl1 (1) | cronie 1.7.2 | Its case ran `cron`, the daemon of Debian's cron, whose `-L` ours has. Debian 13's `crond` is cronie's, which has no `-L`. |
| `gawk` | GNU Awk 5.2.1 (387), GNU Awk 5.4.2 (1) | 5.2.1 | Debian's `gawk` has no `--csv`, so that case ran 5.4.2 from Homebrew. |
| `last` | util-linux 2.38.1 (22), wtmpdb 0.73.0 (8) | 0.73.0 |  |
| `lsirq` | util-linux 2.42.4 (7), util-linux 2.41.5 (6) | 2.41.5 | Debian 13's `lsirq` has no `-i`, which reads a saved table, so the cases with one ran 2.42.4 from Debian unstable. |

## Commands that Debian stable does not have

No package in Debian stable has the original of these commands, so each is compared with
the named version from another source.

| Program | Version, with its cases | Package | Source, and why |
|---|---|---|---|
| `addpart` | util-linux 2.41.6 (8) | util-linux 2.41.6-1.fc43 | Fedora 43. Debian 13's util-linux packages do not have it. |
| `delpart` | util-linux 2.41.6 (6) | util-linux 2.41.6-1.fc43 | Fedora 43. Debian 13's util-linux packages do not have it. |
| `faillog` | shadow-utils 4.13.1 (5) | login 1:4.13.1+dfsg1-0+deb12u1 | Debian 12. Debian 13's shadow-utils packages do not have it. |
| `getino` | util-linux 2.42.4 (16) | util-linux-extra 2.42.4-1 | Debian testing (forky). It is new in util-linux 2.42. |
| `groupmems` | shadow-utils 4.13.1 (4) | passwd 1:4.13.1+dfsg1-0+deb12u1 | Debian 12. Debian 13's shadow-utils packages do not have it. |
| `hugetop` | procps 4.0.7 (10) | procps 4.0.7-2.1 | openSUSE Tumbleweed. Debian 13's procps does not have it. |
| `irqtop` | util-linux 2.42.4 (8) | util-linux 2.42.4-2.fc46 | Fedora Rawhide. Debian 13's util-linux packages do not have it, and its `irqtop` package is another program. |
| `klogd` | sysklogd 1.5.1 (2) | sysklogd 1.5.1-r5 | Alpine Linux 3.20. Debian 13 has no sysklogd package, and its `klogd` is BusyBox's. |
| `lastb` | util-linux 2.38.1 (9) | util-linux 2.38.1-5+deb12u4 | Debian 12. Debian 13's util-linux packages do not have it. |
| `lastlog` | shadow-utils 4.13.1 (6) | login 1:4.13.1+dfsg1-0+deb12u1 | Debian 12. Debian 13's shadow-utils packages do not have it. |
| `lsclocks` | util-linux 2.42.4 (11) | util-linux-extra 2.42.4-1 | Debian unstable. Debian 13's util-linux packages do not have it. |
| `mesg` | util-linux 2.38.1 (8) | util-linux 2.38.1-5+deb12u4 | Debian 12. Debian 13's util-linux packages do not have it. |
| `utmpdump` | util-linux 2.38.1 (6) | util-linux 2.38.1-5+deb12u3, util-linux 2.38.1-5+deb12u4 | Debian 12. Debian 13's util-linux packages do not have it. |
| `write` | util-linux 2.38.1 (5) | bsdextrautils 2.38.1-5+deb12u4 | Debian 12. Debian 13's util-linux packages do not have it. |

## Cases that differ by system

These cases have expected output of their own on macOS, FreeBSD, Breenix, Linux, or
x86-64, in `userland/COMMAND/suite/hosts/`. A new version of that system can change it,
whatever the original does. Some cases of `dnsdomainname`, `groups`, `hostname`,
`logname`, and `whoami` are compared with what the system's own tools print when the case
runs.

| Program | System | Cases | Version | Where the output came from |
|---|---|---|---|---|
| `accton` | FreeBSD | 1 | unknown | No record says. |
| `bash` | FreeBSD | 4 | unknown | No record says. |
| `bash` | macOS | 2 | unknown | No record says. |
| `chcon` | FreeBSD | 3 | unknown | GNU's output with the system's own error for a file without a security context. |
| `chcon` | macOS | 3 | unknown | GNU's output with the system's own error for a file without a security context. |
| `chfn` | Breenix | 1 | unknown | No record says. |
| `chroot` | FreeBSD | 1 | unknown | No record says. |
| `cronnext` | FreeBSD | 7 | unknown | No record says. |
| `dash` | macOS | 1 | unknown | The original's output with the ^D that the system's terminal shows for that key. |
| `df` | FreeBSD | 2 | FreeBSD 15.2 | GNU's output with the system's own root device name, which widens a column. |
| `env` | Breenix | 1 | Breenix 0.1 | The original's output with the number that a real-time signal has there. |
| `filefrag` | Breenix | 7 | e2fsprogs 1.47.2-3+b12 | The original on ext4, which tells where the parts of a file are as BreenFS does. |
| `findfs` | FreeBSD | 2 | unknown | No record says. |
| `fstrim` | Breenix | 2 | unknown | No record says. |
| `gawk` | x86-64 | 2 | unknown | No record says. |
| `getconf` | FreeBSD | 1 | FreeBSD 15.2 | The system's own value of `PATH_MAX`. |
| `getconf` | macOS | 2 | unknown | The system's own values. |
| `getent` | FreeBSD | 1 | unknown | GNU's output with the system's own `/etc/hosts`. |
| `getfacl` | FreeBSD | 1 | unknown | The original's output with the system's own group names. |
| `getfacl` | macOS | 1 | unknown | The original's output with the system's own group names. |
| `make` | FreeBSD | 1 | unknown | No record says. |
| `gpg` | x86-64 | 1 | gpg 2.4.7-21+deb13u1+b5 | The names that the original gives an x86-64 processor. |
| `groups` | FreeBSD | 1 | FreeBSD 15.2 | The system's own accounts. |
| `setarch` | x86-64 | 7 | util-linux 2.41.5-0+deb13u1 | The original on an x86-64 kernel, with records of its own. |
| `id` | FreeBSD | 2 | FreeBSD 15.2 | The system's own accounts. |
| `id` | macOS | 1 | unknown | The system's own accounts. |
| `ifdown` | Breenix | 1 | Breenix 0.1 | The original's output with the DHCP commands that interfaces(5) names there. |
| `ifup` | Breenix | 5 | Breenix 0.1 | The original's output with the DHCP commands that interfaces(5) names there. |
| `info` | FreeBSD | 38 | unknown | GNU's output with the system's own value for a disabled terminal character. |
| `info` | macOS | 38 | unknown | GNU's output with the system's own value for a disabled terminal character. |
| `install` | FreeBSD | 2 | unknown | No record says. |
| `install` | Linux | 2 | unknown | No record says. |
| `install` | macOS | 2 | unknown | No record says. |
| `kbdrate` | macOS | 5 | unknown | No record says. |
| `kill` | FreeBSD | 2 | FreeBSD 15.2 | The system's own signal list. |
| `kill` | macOS | 2 | unknown | The system's own signal list. |
| `less` | FreeBSD | 1 | unknown | No record says. |
| `locale` | Breenix | 2 | glibc 2.41-12+deb13u6 | The original where `en_US.utf8` is installed, as it is in the system's image. |
| `locale` | Linux | 1 | unknown | No record says. |
| `login` | macOS | 1 | unknown | No record says. |
| `lscpu` | x86-64 | 7 | unknown | No record says. |
| `lsfd` | FreeBSD | 1 | unknown | pipe(2), whose ends can both be read and written there. |
| `lzcmp` | FreeBSD | 3 | unknown | The original's output with the system's own name for a pipe. |
| `mke2fs` | Breenix | 1 | unknown | No record says. |
| `mke2fs` | x86-64 | 10 | e2fsprogs 1.47.2-3+b12 | The original on x86-64, where a char has a sign and the superblock says so. |
| `mkfs-ext2` | x86-64 | 4 | e2fsprogs 1.47.2-3+b12 | The original on x86-64, where a char has a sign and the superblock says so. |
| `mkfs-ext3` | x86-64 | 2 | e2fsprogs 1.47.2-3+b12 | The original on x86-64, where a char has a sign and the superblock says so. |
| `mkfs-ext4` | x86-64 | 6 | e2fsprogs 1.47.2-3+b12 | The original on x86-64, where a char has a sign and the superblock says so. |
| `namei` | FreeBSD | 2 | unknown | The original's output with the system's own group names. |
| `namei` | macOS | 2 | unknown | The original's output with the system's own group names. |
| `openssl` | macOS | 1 | unknown | No record says. |
| `ping` | FreeBSD | 1 | unknown | No record says. |
| `ping` | macOS | 1 | unknown | No record says. |
| `readprofile` | macOS | 3 | unknown | No record says. |
| `rsync` | FreeBSD | 1 | unknown | The original's output with the system's own number of an error. |
| `rsync` | macOS | 1 | unknown | The original's output with the system's own number of an error. |
| `runuser` | macOS | 3 | unknown | No record says. |
| `showkey` | macOS | 1 | unknown | The original's output with the system's own error for a file that is not a terminal. |
| `skill` | FreeBSD | 2 | unknown | No record says. |
| `skill` | macOS | 2 | unknown | No record says. |
| `snice` | FreeBSD | 2 | unknown | No record says. |
| `snice` | macOS | 2 | unknown | No record says. |
| `sshd` | FreeBSD | 4 | unknown | No record says. |
| `strace` | Breenix | 4 | Breenix 0.1 | The original's output, with the calls that a program makes as it starts there, which the case traces. |
| `stty` | FreeBSD | 30 | FreeBSD 15.2 | Terminal settings measured with the system's own `stty`: see the [observations](portable/freebsd-vm.md#core-replay). |
| `stty` | macOS | 25 | macOS 27.0.1 | Terminal settings measured with the system's own `stty`: see the [observations](../userland/stty/suite/hosts/macos/README.md). |
| `su` | FreeBSD | 1 | unknown | No record says. |
| `su` | macOS | 1 | unknown | No record says. |
| `sudo` | macOS | 1 | unknown | No record says. |
| `sulogin` | macOS | 1 | unknown | No record says. |
| `sysctl` | FreeBSD | 1 | unknown | No record says. |
| `sysctl` | macOS | 1 | unknown | No record says. |
| `timeout` | Breenix | 1 | unknown | No record says. |
| `traceroute` | Breenix | 1 | unknown | No record says. |
| `uname` | Linux | 2 | unknown | No record says. |
| `utmpdump` | x86-64 | 1 | util-linux 2.38.1-5+deb12u3 | The original on x86-64, where a record is shorter. |
| `xzcmp` | FreeBSD | 6 | unknown | The original's output with the system's own name for a pipe. |

## Cases that are not for Breenix

Breenix's own documents name some things that it does not have. 8 cases need one of them,
so its test runner leaves them out and counts them apart. A fault of Breenix is never a
reason, and such a case fails there. They run on Linux like all others.

| What Breenix does not have | Program | Cases |
|---|---|---|
| Deadline scheduling (SCHED_DEADLINE) | `chrt` | `max` |
| IP tunnels, and so the device `tunl0` | `iptunnel` | `change-refused` |
| Some keys of `/proc/sys` | `sysctl` | `lines lines-binary lines-values old-name-asked old-names old-names-shown` |

## Cases that the original did not give

The row in `ORACLE` for each of these cases names the original, or `none`, and says what
the original printed instead or why it could not run the case. Their expected output was
written by hand.

| Program | Original that the record names | Its other cases | Our own cases |
|---|---|---|---|
| `at` | at 3.2.5 | 21 | `open-folder batch-time unknown-option help version` |
| `atd` | at 3.2.5 | 4 | `run-left-over refuse-writable refuse-damaged open-folder unknown-option help version` |
| `atq` | at 3.2.5 | 8 | `unknown-option help version` |
| `atrm` | at 3.2.5 | 5 | `unknown-option help version` |
| `batch` | at 3.2.5 | 1 | `unknown-option help version` |
| `bits` | none | 7 | `bytes` |
| `cal` | none | 21 | `iso-date date-name year-start weeks weeks-sunday middle reform-rule iso` |
| `chvt` | kbd 2.7.1 | 2 | `switch bad-byte extra chvt-switches chvt-waits chvt-bad-number` |
| `colcrt` | none | 12 | `motion raw grouped-help` |
| `crond` | none | 1 | `startup` |
| `deallocvt` | kbd 2.7.1 | 1 | `release unused busy bad-number` |
| `dialog` | dialog 1.3-20250116 | 144 | `help version print-version create-rc says-nothing says-option says-trace says-no-kill says-missing says-no-terminal` |
| `dircolors` | none | 16 | `bterm` |
| `dnsdomainname` | hostname 3.25 | 4 | `refuse` |
| `dumpkeys` | kbd 2.7.1 | 1 | `long compose` |
| `ed` | none | 79 | `cve-2008-3916-long-name` |
| `eqn` | GNU groff 1.23.0 | 0 | `marks delimiters-given over-lines one-line old-names mistake not-ended missing option help version` |
| `ethtool` | ethtool 6.14.2 | 142 | `eee-json qsfp-fast cmis-laser registers-e1000e registers-igb older older-pause older-rings older-coalesce older-channels older-eee older-fec older-stamping older-set-features link-sub-state link-sub-state-json older-count` |
| `fbset` | fbset 2.1 | 3 | `info show mode database timing unknown` |
| `fd` | fd 10.2.0 | 83 | `help version says-option says-pattern says-slash says-size says-folder says-time says-command refuses-hyperlink refuses-gen-completions says-hidden says-hidden-glob says-apart` |
| `fgconsole` | kbd 2.7.1 | 3 | `active next` |
| `funzip` | none | 26 | `password-ask` |
| `gpg` | GnuPG 2.4.7 | 449 | `dearmor-there dearmor-clear form-desig form-evil form-evil2 form-expself form-foreignrev odd-dupuid odd-names trust-key import-form-desig import-form-evil import-form-evil2 import-form-foreignrev verify-revoked verify-subrev message-cut285 message-cut300 message-cut310 message-cut330 message-cut400 message-indet message-zcut word-cut word-bad word-flip own-export-word-wrong own-delete-batch quick-uid-back quick-expire-word quick-sign quick-sign-local quick-sign-own open-cut open-bad sign-no-key help version text-around text-message-around text-two-clear part-g-cut-asc part-z-cut-asc part-g-junk-asc part-g-nocrc-asc part-cutsig-gpg part-zcut-gpg dearmor-cut dearmor-cut-stdin import-primary-missing said-no-sig said-first-missing said-last-missing said-bad-and-missing said-other-signer said-pass-zero-id said-one-too-many said-sig-version-9-of-two said-over-nothing said-text-pass said-zipped-no-sig said-zipped-more-after said-e-no-sig said-e-last-missing said-e-sig-outside said-c-empty-block said-c-no-block said-c-pass-and-sig said-c-sig-and-text said-c-two-last-unsigned said-lent-id said-e-lent-id said-two-ids said-e-two-ids said-zipped-zero-after said-zipped-open-zero-after said-no-sig-guess said-no-sig-verify said-c-empty-block-guess most-less most-word change-word-wrong change-word-nobody algorithms` |
| `gpg-agent` | GnuPG 2.4.7 | 25 | `help version bogus no-value nobody test-bad no-options nobody-asks` |
| `gpg-connect-agent` | GnuPG 2.4.7 | 22 | `help version no-server no-program last answers too-long` |
| `gpgconf` | GnuPG 2.4.7 | 6 | `help version no-name kill-none options` |
| `gpgv` | GnuPG 2.4.7 | 274 | `key-revoked key-subrev key-form-evil key-form-evil2 key-form-revoked1 clear-after clear-before clear-mess packets-compafter packets-nosig packets-wrongid help version text-end-cr text-end-crcr text-lines-cr text-lines-after text-around text-message-around text-two-clear part-g-cut-asc part-z-cut-asc part-g-junk-asc part-g-nocrc-asc part-cutsig-gpg part-zcut-gpg said-lent-id said-two-ids said-zipped-zero-after said-no-sig said-last-missing said-other-signer said-one-too-many said-zipped-more-after said-c-empty-block` |
| `groff` | GNU groff 1.23.0 | 78 | `equation-fences equation-matrix picture-boxes picture-down picture-labels picture-loop picture-macros picture-blocks picture-if picture-text equation-places table-places picture-places option help version device-missing` |
| `gropdf` | GNU groff 1.23.0 | 0 | `page drawings compressed no-output option help version` |
| `grops` | GNU groff 1.23.0 | 1 | `before-a-page other-device page drawings paper missing option help version` |
| `grotty` | GNU groff 1.23.0 | 28 | `option help version` |
| `halt` | sysvinit 3.14 | 2 | `operand` |
| `hexedit` | hexedit 1.6 | 15 | `bad-option extra-operand` |
| `iostat` | sysstat 12.7.5 | 3 | `usage` |
| `kbd_mode` | kbd 2.7.1 | 3 | `ascii unicode keycode scancode guard query` |
| `lesskey` | GNU less 668 | 10 | `bad-option missing-output-argument extra-operand` |
| `loadkeys` | kbd 2.7.1 | 2 | `us uk de fr dvorak default overlay bad-map` |
| `lscpu` | util-linux 2.41.5 | 38 | `extended parse json-parse json cache missing-root-extended missing-root-parse missing-root-caches` |
| `lsipc` | util-linux 2.41.5 | 10 | `segment queue semaphore-set` |
| `lspci` | pciutils 3.13.0 | 84 | `ways parameters past-the-kernel way-proc module-table way-sys` |
| `mail` | bsd-mailx 8.1.2-0.20220412cvs | 39 | `control ranges exists exists-not only-headers greeting read-mime shell-files reply-mime send-files send-typed-files send-no-file unknown-option help version` |
| `man` | man-db 2.13.1 | 106 | `page-ps page-html page-commands device-unknown preprocessor-unknown` |
| `mpstat` | sysstat 12.7.5 | 4 | `usage` |
| `ncdu` | ncdu 1.22 | 51 | `help version says-folder says-import help-window says-bad-export says-dumb` |
| `neqn` | GNU groff 1.23.0 | 0 | `marks mistake option help version` |
| `nft` | nftables 1.1.3 | 490 | `change-reset-after-list change-reset-beside change-reset-counters change-reset-monitor change-reset-range change-reset-rules help monitor-xml option-wrong own-bits own-dscp own-families own-get-absent own-get-mistake own-interface own-kept own-knows own-listed-json own-listed-numbers own-listed-text own-longer own-lost own-messages own-name own-names own-narrow own-protocols own-reset-counters own-reset-rules own-times version version-build` |
| `ntpd` | NTPsec 1.2.3 | 3 | `clock ignored options` |
| `openvt` | kbd 2.7.1 | 0 | `switch-wait first occupied force-exec user-root bad-byte` |
| `parted` | GNU Parted 3.6 | 129 | `bad-command fat-mkpart rescue rescue-nothing rescue-logical help version help-command other-table option-wrong rescue-no-answer rescue-script rescue-start input-ends input-select input-unknown grown-torn differs hidden circle name-escaped name-escaped-machine name-escaped-json machine-input free-early` |
| `partprobe` | GNU Parted 3.6 | 8 | `whole-disk` |
| `patch` | GNU patch 2.8 | 199 | `ed` |
| `pgrep` | procps 4.0.4 | 26 | `environment` |
| `pic` | GNU groff 1.23.0 | 1 | `tex tex-tpic tex-dots prints macros copies mistake refuses endless not-ended missing option help version` |
| `pidof` | sysvinit 3.14 | 10 | `separator` |
| `pidstat` | sysstat 12.7.5 | 5 | `usage` |
| `pinentry` | pinentry 1.3.1 | 0 | `help version` |
| `pkill` | procps 4.0.4 | 13 | `release` |
| `post-grohtml` | GNU groff 1.23.0 | 0 | `page page-plain page-old drawings no-output option help version` |
| `poweroff` | sysvinit 3.14 | 1 | `invalid` |
| `preconv` | GNU groff 1.23.0 | 21 | `option help version encoding-unknown tells found-without-a-word` |
| `reboot` | sysvinit 3.14 | 2 | `invalid` |
| `rg` | ripgrep 14.1.1 | 191 | `help version says-no-pattern refuses-debug refuses-generate says-none-searched` |
| `sa1` | sysstat 12.7.5 | 0 | `usage` |
| `sadf` | sysstat 12.7.5 | 13 | `old-refused own-convert picture picture-words picture-gray picture-colors` |
| `setfont` | kbd 2.7.1 | 1 | `save-only map-only save-load raw default reset byte-map double bad-map` |
| `setkeycodes` | kbd 2.7.1 | 1 | `extended fixed overflow` |
| `showkey` | kbd 2.7.1 | 4 | `keys scan` |
| `soelim` | GNU groff 1.23.0 | 16 | `option help version loop` |
| `ssh-keygen` | OpenSSH 10.0p1 | 54 | `card-library` |
| `sshd` | OpenSSH 10.0p1 | 44 | `unsupported-keyword` |
| `strace` | strace 6.13 | 106 | `help version stack stack-too stack-lines bad-frame-limit tip tip-alone` |
| `su` | util-linux 2.41.5 | 19 | `no-set-id` |
| `sudo` | sudo 1.9.16p2 | 19 | `no-set-id` |
| `sysctl` | procps 4.0.4 | 24 | `roundtrip quiet config help` |
| `syslogd` | GNU Inetutils 2.6 | 7 | `inet` |
| `tbl` | GNU groff 1.23.0 | 0 | `nothing table mistake not-ended old-names missing option help version` |
| `top` | procps 4.0.4 | 50 | `help geometry once keys` |
| `troff` | GNU groff 1.23.0 | 29 | `device-missing option help version` |
| `unzip` | none | 125 | `password-ask password-ask-none password-ask-empty` |
| `uptime` | procps 4.0.4 | 2 | `operand` |
| `vi` | none | 474 | `recover-edit term hangup window-long scriptout-joined` |
| `watchdog` | watchdog 5.16 | 13 | `stop` |
| `whiptail` | newt 0.52.25 | 51 | `help version says-nothing says-missing says-number says-huge says-two says-file says-no-terminal` |
| `zip` | none | 105 | `sealed-ask sealed-differ` |

## Programs with no original, or no record of one

`bsh` is Wonderland's own and stands in for no program.

`psh` is Wonderland's own and stands in for no program. 176 of its cases are compared with
GNU Bash 5.2.37 (bash 5.2.37-2+b10), 1 of its cases are compared with util-linux 2.41.5
(util-linux 2.41.5-0+deb13u1).

`tones` is Wonderland's own and stands in for no program.

No original gave the expected output of a case of the programs below, so they claim no
version. Their cases were written by hand.

| Program | Project | Debian 13 | Cases | Note |
|---|---|---|---|---|
| `eqn` | [GNU groff](https://ftp.gnu.org/gnu/groff/) | 1.23.0 | 11 |  |
| `gropdf` | [GNU groff](https://ftp.gnu.org/gnu/groff/) | 1.23.0 | 7 |  |
| `logoutd` | [shadow-utils](https://github.com/shadow-maint/shadow/releases) | no package | 1 | NixOS 23.05's shadow 4.13. Debian 13's shadow-utils packages do not have it. |
| `neqn` | [GNU groff](https://ftp.gnu.org/gnu/groff/) | 1.23.0 | 5 |  |
| `openvt` | [kbd](https://www.kernel.org/pub/linux/utils/kbd/) | 2.7.1 | 6 |  |
| `pinentry` | [pinentry](https://gnupg.org/software/pinentry/) | 1.3.1 | 2 |  |
| `post-grohtml` | [GNU groff](https://ftp.gnu.org/gnu/groff/) | 1.23.0 | 8 |  |
| `sa1` | [sysstat](https://github.com/sysstat/sysstat/tags) | 12.7.5 | 3 |  |
| `setpgid` | [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | no package | 2 | Debian 13's util-linux packages do not have it. |
| `tbl` | [GNU groff](https://ftp.gnu.org/gnu/groff/) | 1.23.0 | 9 |  |
| `vigr` | [shadow-utils](https://github.com/shadow-maint/shadow/releases) | 4.17.5 | 10 | Debian 13's changes the system's own files in an editor. Without that it gives only usage text, and an error for a relative `-R`, which ours accepts. |
| `vipw` | [shadow-utils](https://github.com/shadow-maint/shadow/releases) | 4.17.5 | 10 | Debian 13's changes the system's own files in an editor. Without that it gives only usage text, and an error for a relative `-R`, which ours accepts. |

## Where the option lists came from

[`tools/breplay/options.tsv`](../tools/breplay/options.tsv) lists each program's options,
but not the version of the manual that the list was made from. A suite's notes show that
version for 63 names, below. The lists of `bsh`, `crond`, `klogd`, and `tones` are of our
own manuals' options, and `psh` has no original manual. For the other 613 names the
version is unknown.

| Project | Manual | Commands |
|---|---|---|
| GNU tar | 1.35 | `tar` |
| bzip2 | 1.0.8 | `bunzip2 bzcat bzcmp bzdiff bzegrep bzfgrep bzgrep bzip2 bzip2recover bzless bzmore` |
| XZ Utils | 5.8.1 | `lzcmp lzdiff lzegrep lzfgrep lzgrep lzless lzmadec lzmainfo lzmore xzcmp xzdec xzdiff xzegrep xzfgrep xzgrep xzless xzmore` |
| Zstandard | 1.5.7 | `zstd` |
| Zip | 3.0 | `zip` |
| UnZip | 6.0 | `unzip` |
| GNU Bash | 5.2.37 | `bash rbash` |
| GNU less | 668 | `less` |
| man-db | 2.13.1 | `accessdb apropos catman lexgrog man-recode manconv mandb manpath whatis zsoelim` |
| GNU groff | 1.23.0 | `groff grops grotty nroff pic preconv soelim troff` |
| GNU Accounting Utilities | 6.6.4 | `dump-utmp` |
| OpenSSH | 10.0p1 | `scp sftp sftp-server ssh ssh-add ssh-agent ssh-copy-id ssh-keygen ssh-keyscan` |

## Shared suites and batteries

The commands' shared libraries and the shell batteries have records of their own, which
the tables above leave out. The goal is the same for them. A battery's row counts
commands, not cases.

| Records | Versions, with the rows from each |
|---|---|
| `bu-collate` | GNU Coreutils 9.7 (4) |
| `bu-color` | GNU Coreutils 9.7 (3) |
| `bu-copy` | GNU Coreutils 9.7 (9) |
| `bu-crc` | GNU Coreutils 9.7 (1) |
| `bu-cron` | cron 3.0pl1 (1) |
| `bu-crypt` | whois 5.6.3 (2) |
| `bu-diff` | GNU Diffutils 3.10 (13), GNU patch 2.8 (3) |
| `bu-fmt` | GNU Coreutils 9.7 (9) |
| `bu-hash` | GNU Coreutils 9.7 (10) |
| `bu-human` | GNU Coreutils 9.7 (21) |
| `bu-locale` | GNU Coreutils 9.7 (2) |
| `bu-num` | GNU Coreutils 9.7 (1), GNU bc 1.07.1 (4) |
| `bu-opt` | GNU Coreutils 9.7 (14) |
| `bu-pcre` | GNU Grep 3.11 (26) |
| `bu-quote` | GNU Coreutils 9.7 (7) |
| `bu-regex` | GNU Grep 3.11 (14), GNU sed 4.9 (6) |
| `bu-syslog` | util-linux 2.41.5 (1) |
| `bu-time` | GNU Coreutils 9.7 (22) |
| `bu-utmp` | util-linux 2.38.1 (1) |
| `bu-uuid` | util-linux 2.41.5 (2) |
| `bu-walk` | GNU Coreutils 9.7 (3) |
| `archive-roundtrip` | GNU Coreutils 9.7 (23), GNU sed 4.9 (1), GNU Awk 5.2.1 (1), GNU Findutils 4.10.0 (1), GNU Diffutils 3.10 (2), file 5.46 (1), GNU tar 1.35 (1), GNU Gzip 1.13 (3), bzip2 1.0.8 (3), XZ Utils 5.8.1 (5), Zstandard 1.5.7 (3), Zip 3.0 (1), UnZip 6.0 (2), GNU cpio 2.15 (1), lzop 1.04 (1), GNU Sharutils 4.15.2 (2), dash 0.5.12 (1) |
| `bytes-tar` | GNU Coreutils 9.7 (19), GNU Findutils 4.10.0 (1), GNU tar 1.35 (1), dash 0.5.12 (1), GNU Binutils 2.44 (1) |
| `compare-merge` | GNU Coreutils 9.7 (13), GNU sed 4.9 (1), GNU Diffutils 3.10 (4), dash 0.5.12 (1) |
| `file-trees` | GNU Coreutils 9.7 (26), GNU sed 4.9 (1), GNU Awk 5.2.1 (1), GNU Findutils 4.10.0 (2), dash 0.5.12 (1), attr 2.5.2 (2) |
| `net-edit` | GNU Coreutils 9.7 (9), GNU Grep 3.11 (1), GNU Diffutils 3.10 (2), dash 0.5.12 (1), Vim 9.1.1230 (1), GNU ed 1.21.1 (1), curl 8.14.1 (1), GNU Wget 1.25.0 (1), GNU Inetutils 2.6 (2), BIND 9 9.20.30 (3), whois 5.6.3 (1), OpenBSD netcat 1.229 (1), tftp-hpa 5.2+20240610 (1) |
| `numbers-dates` | GNU Coreutils 9.7 (24), GNU sed 4.9 (1), GNU Diffutils 3.10 (1), GNU bc 1.07.1 (1), dash 0.5.12 (1), GNU C Library 2.41 (1) |
| `report-generator` | GNU Coreutils 9.7 (15), GNU Grep 3.11 (1), GNU sed 4.9 (1), GNU Awk 5.2.1 (1), dash 0.5.12 (1), util-linux 2.41.5 (1) |
| `text-pipeline` | GNU Coreutils 9.7 (31), GNU Grep 3.11 (1), GNU sed 4.9 (1), GNU Awk 5.2.1 (1), GNU Diffutils 3.10 (2), dash 0.5.12 (1), util-linux 2.41.5 (2) |
| `web-server` | GNU Coreutils 9.7 (11), GNU Grep 3.11 (1), GNU Gzip 1.13 (1), dash 0.5.12 (1), util-linux 2.41.5 (1), curl 8.14.1 (1), nginx 1.26.3 (1), OpenBSD netcat 1.229 (1) |

## Data that programs carry

These programs contain a list that others publish, unchanged. `NOTICE` has its terms.

| Data | Version | Debian 13 | Programs | File |
|---|---|---|---|---|
| [Public Suffix List](https://publicsuffix.org/list/) | 20250328.1952 | same | `curl wget` | `userland/crates/bu-http/data/public_suffix_list.dat` |

## For machines

[`compatibility.tsv`](compatibility.tsv) holds the same facts, tab-separated, with a row
for each installed name:

- `program`: the installed name;
- `project`, `version`, and `package`: the original's project, its upstream version, and
  the exact package it was run from;
- `cases`: how many recorded cases came from that package, where one that was captured from
  two packages, for two systems, counts for each;
- `announced`: where the project announces new versions;
- `option_list`: the version of the manual that the option list came from, or `own` for
  our own manual;
- `own_cases`: how many recorded cases the original did not give;
- `systems`: each system with expected output of its own, the number of those cases, and
  in parentheses the version of the system or package that they came from;
- `stable_version` and `stable_package`: Debian stable's version of the original, which is
  the goal, and the package that has it, or `none`;
- `standing`: `same` for a command whose recorded cases all came from Debian stable's
  version, `other` for one with cases from another version or another project's program,
  `no package` for one that no package in Debian stable has, `not compared` for one with
  no record, and `own` for `bsh`, `psh`, and `tones`.

A program measured against several packages has a list in each of `project`, `version`,
`package`, `cases`, and `announced`, separated by a semicolon and a space, in one order:
the package with the most cases first. `systems` is a list of the same form, in an order
of its own. `none` means that there is nothing to name, and `unknown` that no record says.
Homebrew's records give a version but not the package's revision.
