<!-- Written by `python3 scripts/reference-versions.py`. Do not edit it by hand. -->

# The versions Wonderland is compared with

The goal is for every command to match the version in the current Debian stable, which is
Debian 13 (trixie) today, and to follow it as it updates. This page says what each command
was really compared with, and Wonderland claims no other version. When Debian stable moves
to a new one, nothing here speaks for it until its output has been captured and compared.

Debian stable's versions are those in its package index, Debian 13.8 with its updates and
security updates, on 2026-12-23. The original's own version decides, so the revision of
Debian's package can differ. The 595 installed names stand like this:

| Names | Compared with |
|---|---|
| 523 | Debian stable's version, in every recorded case |
| 36 | [another version](#commands-on-another-version), or another project's program, in some cases or all |
| 16 | [another source's version](#commands-that-debian-stable-does-not-have), because no package in Debian stable has the command |
| 19 | [no original yet](#programs-with-no-original-or-no-record-of-one) |
| 1 | nothing to match: `psh` is Wonderland's own |

Each version was read from the records that captures keep, in
`userland/COMMAND/suite/golden/ORACLE`: a case's row names the original that gave the
expected output, or that read ours back, and its version. 595 names are installed, second
spellings such as `mkfs-ext2` for `mkfs.ext2` included. 575 of them have such records,
from 83 projects, and 19 have none. Being listed does not mean that every option works:
see the [status](../README.md#status).

An original gave a case's expected output when its bytes are in it, or its form is, where
the values are the system's own. Some records name an original that could not do that,
because it needs a console, for example, or whose answer ours does not follow, such as its
usage text, and some name none. Those 126 cases are Wonderland's own. They count for no
version here, and are [listed below](#cases-that-the-original-did-not-give).

## By project

A project's name links to where it announces new versions. The cases are the recorded
cases of these commands' suites. A name without a suite of its own, such as `linux32`,
which is `setarch`, shares its program's cases, which are counted once. Where the version
in Debian stable has a project's name before it, the command there is that project's, not
the one that these cases were run from.

| Project | Version | Debian 13 | Package it was run from | Cases | Commands |
|---|---|---|---|---|---|
| [GNU Coreutils](https://ftp.gnu.org/gnu/coreutils/) | 9.7 | same | coreutils 9.7-3 | 1,464 | `[ arch b2sum base32 base64 basename basenc bracket cat chcon chgrp chmod chown cksum comm cp csplit cut date dd df dir dircolors dirname du echo env expand expr factor false fmt fold groups head hostid id install join link ln logname ls md5sum mkdir mkfifo mknod mktemp mv nice nl nohup nproc numfmt od paste pathchk pinky pr printenv printf ptx pwd readlink realpath rm rmdir runcon seq sha1sum sha224sum sha256sum sha384sum sha512sum shred shuf sleep sort split stat stdbuf stty sum sync tac tail tee test timeout touch tr true truncate tsort tty uname unexpand uniq unlink users vdir wc who whoami yes` |
| [GNU Grep](https://ftp.gnu.org/gnu/grep/) | 3.8 | 3.11 | grep 3.8-5 | 4 | `egrep fgrep` |
| [GNU Grep](https://ftp.gnu.org/gnu/grep/) | 3.12 | 3.11 | unknown (Homebrew) | 90 | `grep` |
| [GNU Grep](https://ftp.gnu.org/gnu/grep/) | 3.11 | same | grep 3.11-4+b1 | 1 | `grep` |
| [GNU sed](https://ftp.gnu.org/gnu/sed/) | 4.9 | same | sed 4.9-1+deb12u1, sed 4.9-2+deb13u1 | 114 | `sed` |
| [GNU Awk](https://ftp.gnu.org/gnu/gawk/) | 5.4.2 | 5.2.1 | unknown (Homebrew) | 72 | `awk gawk` |
| [GNU Awk](https://ftp.gnu.org/gnu/gawk/) | 5.2.1 | same | gawk 1:5.2.1-2+b2 | 40 | `awk gawk` |
| [GNU Findutils](https://ftp.gnu.org/gnu/findutils/) | 4.10.0 | same | findutils 4.10.0-3, locate 4.10.0-3 | 51 | `find locate updatedb xargs` |
| [GNU Findutils](https://ftp.gnu.org/gnu/findutils/) | 4.9.0 | 4.10.0 | findutils 4.9.0-4 | 74 | `find xargs` |
| [GNU Diffutils](https://ftp.gnu.org/gnu/diffutils/) | 3.10 | same | diffutils 1:3.10-4 | 48 | `diff diff3 sdiff` |
| [GNU Diffutils](https://ftp.gnu.org/gnu/diffutils/) | 3.8 | 3.10 | diffutils 1:3.8-4 | 49 | `cmp diff` |
| [GNU patch](https://ftp.gnu.org/gnu/patch/) | 2.7.6 | 2.8 | patch 2.7.6-7+deb12u1 | 85 | `patch` |
| [GNU patch](https://ftp.gnu.org/gnu/patch/) | 2.8 | same | patch 2.8-2+deb13u1 | 1 | `patch` |
| [GNU bc](https://ftp.gnu.org/gnu/bc/) | 1.08.2 | 1.07.1 | unknown (Homebrew) | 50 | `bc dc` |
| [GNU bc](https://ftp.gnu.org/gnu/bc/) | 1.07.1 | same | bc 1.07.1-4+b1, dc 1.07.1-4+b1 | 3 | `bc dc` |
| [GNU M4](https://ftp.gnu.org/gnu/m4/) | 1.4.19 | same | m4 1.4.19-8 | 57 | `m4` |
| [GNU which](https://ftp.gnu.org/gnu/which/) | 2.26 | 2.21 | unknown (Homebrew) | 6 | `which` |
| [GNU Time](https://ftp.gnu.org/gnu/time/) | 1.9 | same | time 1.9-0.2+b1 | 4 | `time` |
| [file](https://astron.com/pub/file/) | 5.46 | same | file 1:5.46-5 | 101 | `file` |
| [tree](https://gitlab.com/OldManProgrammer/unix-tree/-/tags) | 2.3.2 | 2.2.1 | unknown (Homebrew) | 7 | `tree` |
| [pv](https://www.ivarch.com/programs/pv.shtml) | 1.9.31 | same | pv 1.9.31-1 | 6 | `pv` |
| [moreutils](https://tracker.debian.org/pkg/moreutils) | 0.69 | same | moreutils 0.69-1+b1 | 3 | `ts` |
| [dos2unix](https://dos2unix.sourceforge.io/) | 7.4.3 | 7.5.2 | dos2unix 7.4.3-1 | 20 | `dos2unix unix2dos` |
| [GNU tar](https://ftp.gnu.org/gnu/tar/) | 1.35 | same | tar 1.35+dfsg-3.1 | 327 | `tar` |
| [GNU Gzip](https://ftp.gnu.org/gnu/gzip/) | 1.13 | same | gzip 1.13-1+deb13u1 | 165 | `gunzip gzexe gzip uncompress zcat zcmp zdiff zegrep zfgrep zforce zgrep zless zmore znew` |
| [bzip2](https://sourceware.org/bzip2/) | 1.0.8 | same | bzip2 1.0.8-6 | 176 | `bunzip2 bzcat bzcmp bzdiff bzegrep bzfgrep bzgrep bzip2 bzip2recover bzless bzmore` |
| [XZ Utils](https://github.com/tukaani-project/xz/releases) | 5.8.1 | same | xz-utils 5.8.1-1+deb13u2, xzdec 5.8.1-1+deb13u2 | 449 | `lzcat lzcmp lzdiff lzegrep lzfgrep lzgrep lzless lzma lzmadec lzmainfo lzmore unlzma unxz xz xzcat xzcmp xzdec xzdiff xzegrep xzfgrep xzgrep xzless xzmore` |
| [Zstandard](https://github.com/meta/zstd/releases) | 1.5.7 | same | zstd 1.5.7+dfsg-1+deb13u1 | 178 | `unzstd zstd zstdcat zstdgrep zstdless zstdmt` |
| [Zip](https://infozip.sourceforge.net/Zip.html) | 3.0 | same | zip 3.0-15+deb13u1 | 53 | `zip zipnote zipsplit` |
| [UnZip](https://infozip.sourceforge.net/UnZip.html) | 6.0 | same | unzip 6.0-29+deb13u1 | 31 | `funzip unzip zip zipinfo` |
| [GNU cpio](https://ftp.gnu.org/gnu/cpio/) | 2.15 | same | cpio 2.15+dfsg-2 | 110 | `cpio` |
| [lzop](https://www.lzop.org/) | 1.04 | same | lzop 1.04-2+b1 | 92 | `lzop` |
| [GNU Sharutils](https://ftp.gnu.org/gnu/sharutils/) | 4.15.2 | same | sharutils 1:4.15.2-12 | 79 | `shar unshar uudecode uuencode` |
| [Vim](https://github.com/vim/vim/tags) | 9.1.1230 | same | vim 2:9.1.1230-2+deb13u2 | 53 | `ex vi view` |
| [Vim](https://github.com/vim/vim/tags) | 9.0.1378 | 9.1.1230 | xxd 2:9.0.1378-2+deb12u2 | 12 | `xxd` |
| [GNU nano](https://ftp.gnu.org/gnu/nano/) | 8.4 | same | nano 8.4-1+deb13u1 | 117 | `nano rnano` |
| [GNU ed](https://ftp.gnu.org/gnu/ed/) | 1.21.1 | same | ed 1.21.1-1 | 38 | `ed red` |
| [hexedit](https://github.com/pixel/hexedit/tags) | 1.6 | same | hexedit 1.6-2 | 5 | `hexedit` |
| [GNU less](https://www.greenwoodsoftware.com/less/) | 668 | same | less 668-1 | 77 | `less lessecho lesskey` |
| [man-db](https://download.savannah.nongnu.org/releases/man-db/) | 2.13.1 | same | man-db 2.13.1-1 | 235 | `accessdb apropos catman lexgrog man man-recode manconv mandb manpath whatis zsoelim` |
| [GNU groff](https://ftp.gnu.org/gnu/groff/) | 1.23.0 | same | groff-base 1.23.0-9 | 62 | `nroff` |
| [GNU Texinfo](https://ftp.gnu.org/gnu/texinfo/) | 7.1.1 | same | info 7.1.1-1+b1 | 57 | `info` |
| [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | 2.41.5 | same | bsdextrautils 2.41.5-0+deb13u1, bsdutils 1:2.41.5-0+deb13u1, fdisk 2.41.5-0+deb13u1, login 1:4.16.0-2+really2.41.5-0+deb13u1, mount 2.41.5-0+deb13u1, util-linux 2.41.5-0+deb13u1, util-linux-extra 2.41.5-0+deb13u1, uuid-runtime 2.41.5-0+deb13u1 | 1,250 | `agetty blkdiscard blkid blockdev cfdisk chcpu chmem choom chrt col colcrt colrm coresched ctrlaltdel dmesg enosys exch fadvise fallocate fdisk fincore findmnt flock fsck fsck-minix fsck.minix fsfreeze fstrim getty hardlink hwclock i386 ionice ipcmk ipcrm ipcs isosize linux32 linux64 logger login look losetup lsblk lscpu lsfd lsipc lsirq lslocks lslogins lsmem lsns mcookie mkfs mkfs-minix mkfs.minix mkswap more mount mountpoint namei newgrp nologin nsenter partx pipesz prlimit readprofile rename renice resizepart rtcwake runuser script scriptlive scriptreplay setarch setpriv setsid setterm sfdisk sg su sulogin swaplabel swapoff swapon switch_root taskset uclampset ul umount uname26 unshare uuidgen uuidparse waitpid wall wdctl whereis wipefs x86_64` |
| [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | 2.38.1 | no package | bsdextrautils 2.38.1-5+deb12u4, util-linux 2.38.1-5+deb12u3, util-linux 2.38.1-5+deb12u4 | 31 | `last lastb mesg utmpdump write` |
| [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | 2.38.1 | 2.41.5 | bsdextrautils 2.38.1-5+deb12u4, util-linux 2.38.1-5+deb12u3, util-linux 2.38.1-5+deb12u4 | 41 | `column getopt hd hexdump rev` |
| [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | 2.41.6 | no package | util-linux 2.41.6-1.fc43 | 25 | `addpart cal delpart irqtop` |
| [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | 2.42.4 | no package | util-linux-extra 2.42.4-1 | 19 | `getino lsclocks` |
| [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | 2.42.4 | 2.41.5 | util-linux-extra 2.42.4-1 | 5 | `bits` |
| [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | 2.41.6 | shadow-utils 4.17.5 | util-linux 2.41.6-1.fc43 | 1 | `chsh` |
| [procps](https://gitlab.com/procps-ng/procps/-/tags) | 4.0.4 | same | procps 2:4.0.4-9 | 156 | `free kill pgrep pidwait pkill pmap ps pwdx skill slabtop snice sysctl tload top uptime vmstat w watch` |
| [procps](https://gitlab.com/procps-ng/procps/-/tags) | 4.0.7 | no package | procps 4.0.7-2.1 | 10 | `hugetop` |
| [psmisc](https://gitlab.com/psmisc/psmisc/-/tags) | 23.7 | same | psmisc 23.7-2 | 31 | `fuser killall peekfd prtstat pslog pstree` |
| [lsof](https://github.com/lsof-org/lsof/releases) | 4.99.4 | same | lsof 4.99.4+dfsg-2 | 7 | `lsof` |
| [sysstat](https://github.com/sysstat/sysstat/tags) | 12.7.5 | same | sysstat 12.7.5-2+b2 | 17 | `iostat mpstat pidstat sa2 sadc sadf sar` |
| [shadow-utils](https://github.com/shadow-maint/shadow/releases) | 4.17.5 | same | passwd 1:4.17.5-0+deb13u1, uidmap 1:4.17.5-0+deb13u1 | 80 | `chage chfn chgpasswd chpasswd chsh expiry getsubids gpasswd groupadd groupdel groupmod grpck grpconv grpunconv newgidmap newuidmap newusers passwd pwck pwconv pwunconv useradd userdel usermod` |
| [shadow-utils](https://github.com/shadow-maint/shadow/releases) | 4.13.1 | no package | login 1:4.13.1+dfsg1-0+deb12u1, passwd 1:4.13.1+dfsg1-0+deb12u1 | 15 | `faillog groupmems lastlog` |
| [adduser](https://tracker.debian.org/pkg/adduser) | 3.152 | same | adduser 3.152 | 22 | `addgroup adduser delgroup deluser` |
| [sudo](https://www.sudo.ws/releases/stable/) | 1.9.16p2 | same | sudo 1.9.16p2-3+deb13u5 | 13 | `sudo` |
| [cron](https://tracker.debian.org/pkg/cron) | 3.0pl1 | cronie 1.7.2 | cron 3.0pl1-197 | 1 | `crond` |
| [cron](https://tracker.debian.org/pkg/cron) | 3.0pl1 | same | cron 3.0pl1-197 | 15 | `crontab` |
| [anacron](https://tracker.debian.org/pkg/anacron) | 2.3 | same | anacron 2.3-43 | 5 | `anacron` |
| [logrotate](https://github.com/logrotate/logrotate/releases) | 3.22.0 | same | logrotate 3.22.0-1+b2 | 11 | `logrotate` |
| [sysvinit](https://github.com/slicer69/sysvinit/releases) | 3.06 | 3.14 | sysvinit-core 3.06-4 | 13 | `halt poweroff reboot runlevel shutdown` |
| [sysvinit](https://github.com/slicer69/sysvinit/releases) | 3.14 | same | sysvinit-utils 3.14-4 | 10 | `killall5 pidof` |
| [GNU Accounting Utilities](https://ftp.gnu.org/gnu/acct/) | 6.6.4 | same | acct 6.6.4-8 | 156 | `ac accton dump-acct dump-utmp lastcomm sa` |
| [sysklogd](https://github.com/troglobit/sysklogd/releases) | 1.5.1 | no package | sysklogd 1.5.1-r5 | 2 | `klogd` |
| [dpkg](https://tracker.debian.org/pkg/dpkg) | 1.22.22 | same | dpkg 1.22.22 | 7 | `start-stop-daemon` |
| [debianutils](https://tracker.debian.org/pkg/debianutils) | 5.23.2 | same | debianutils 5.23.2 | 10 | `run-parts` |
| [watchdog](https://sourceforge.net/projects/watchdog/files/watchdog/) | 5.16 | same | watchdog 5.16-1.1 | 4 | `watchdog` |
| [adjtimex](https://tracker.debian.org/pkg/adjtimex) | 1.29 | same | adjtimex 1.29-12 | 2 | `adjtimex` |
| [GNU C Library](https://ftp.gnu.org/gnu/glibc/) | 2.41 | same | libc-bin 2.41-12+deb13u5, libc-bin 2.41-12+deb13u6 | 44 | `getent iconv ldd locale localedef tzselect zdump zic` |
| [GNU C Library](https://ftp.gnu.org/gnu/glibc/) | 2.36 | 2.41 | libc-bin 2.36-9+deb12u14 | 6 | `getconf` |
| [GNU gettext](https://ftp.gnu.org/gnu/gettext/) | 0.23.1 | same | gettext-base 0.23.1-2 | 89 | `envsubst gettext ngettext` |
| [curl](https://curl.se/changes.html) | 8.14.1 | same | curl 8.14.1-2+deb13u7 | 365 | `curl` |
| [GNU Wget](https://ftp.gnu.org/gnu/wget/) | 1.25.0 | same | wget 1.25.0-2 | 55 | `wget` |
| [OpenSSH](https://www.openssh.org/releasenotes.html) | 10.0p1 | same | openssh-server 1:10.0p1-7+deb13u4 | 15 | `sshd` |
| [iproute2](https://www.kernel.org/pub/linux/utils/net/iproute2/) | 6.15.0 | same | iproute2 6.15.0-1 | 85 | `ip ss` |
| [net-tools](https://sourceforge.net/projects/net-tools/files/) | 2.10 | same | net-tools 2.10-1.3 | 68 | `arp ifconfig ipmaddr iptunnel nameif netstat route` |
| [iputils](https://github.com/iputils/iputils/releases) | 20240905 | same | iputils-arping 3:20240905-3, iputils-ping 3:20240905-3, iputils-tracepath 3:20240905-3 | 50 | `arping ping6 tracepath` |
| [GNU Inetutils](https://ftp.gnu.org/gnu/inetutils/) | 2.6 | same | inetutils-ftp 2:2.6-3+deb13u3, inetutils-ftpd 2:2.6-3+deb13u3, inetutils-inetd 2:2.6-3+deb13u3, inetutils-ping 2:2.6-3+deb13u3, inetutils-syslogd 2:2.6-3+deb13u3, inetutils-telnet 2:2.6-3+deb13u3, inetutils-telnetd 2:2.6-3+deb13u3, inetutils-traceroute 2:2.6-3+deb13u3 | 33 | `ftp ftpd inetd ping syslogd telnet telnetd traceroute` |
| [BIND 9](https://downloads.isc.org/isc/bind9/) | 9.20.30 | same | bind9-dnsutils 1:9.20.30-1~deb13u1, bind9-host 1:9.20.30-1~deb13u1 | 91 | `dig host nslookup` |
| [whois](https://tracker.debian.org/pkg/whois) | 5.6.3 | same | whois 5.6.3 | 7 | `mkpasswd whois` |
| [OpenBSD netcat](https://tracker.debian.org/pkg/netcat-openbsd) | 1.229 | same | netcat-openbsd 1.229-1 | 38 | `nc` |
| [socat](http://www.dest-unreach.org/socat/) | 1.8.0.3 | same | socat 1.8.0.3-1+deb13u1 | 36 | `socat` |
| [tftp-hpa](https://www.kernel.org/pub/software/network/tftp/) | 5.2+20240610 | same | tftp-hpa 5.2+20240610-3, tftpd-hpa 5.2+20240610-3 | 10 | `tftp tftpd` |
| [hostname](https://tracker.debian.org/pkg/hostname) | 3.25 | same | hostname 3.25 | 5 | `dnsdomainname hostname` |
| [ifupdown](https://tracker.debian.org/pkg/ifupdown) | 0.8.44 | same | ifupdown 0.8.44+deb13u1 | 9 | `ifdown ifup` |
| [ipcalc-ng](https://gitlab.com/ipcalc/ipcalc/-/tags) | 1.0.3 | same | ipcalc-ng 1.0.3-2+b1 | 4 | `ipcalc` |
| [rdate](https://github.com/resurrecting-open-source-projects/openrdate/tags) | 1.11 | same | rdate 1:1.11-3+b1 | 3 | `rdate` |
| [Sendmail](https://ftp.sendmail.org/) | 8.18.1 | same | sendmail-bin 8.18.1-6+b1 | 4 | `sendmail` |
| [GNU Binutils](https://ftp.gnu.org/gnu/binutils/) | 2.44 | same | binutils 2.44-3 | 224 | `addr2line ar c++filt cxxfilt elfedit nm objcopy objdump ranlib readelf size strip` |
| [GNU Binutils](https://ftp.gnu.org/gnu/binutils/) | 2.40 | 2.44 | binutils 2.40-2 | 6 | `strings` |
| [e2fsprogs](https://www.kernel.org/pub/linux/kernel/people/tytso/e2fsprogs/) | 1.47.2 | same | e2fsprogs 1.47.2-3+b12, logsave 1.47.2-3+b12 | 108 | `badblocks chattr debugfs dumpe2fs e2freefrag e2fsck e2image e2label e2undo filefrag fsck-ext2 fsck.ext2 logsave lsattr mke2fs mkfs-ext2 mkfs.ext2 mklost+found mklost-found resize2fs tune2fs` |
| [dosfstools](https://github.com/dosfstools/dosfstools/releases) | 4.2 | same | dosfstools 4.2-1.2 | 66 | `dosfsck dosfslabel fatlabel fsck-fat fsck-msdos fsck-vfat fsck.fat fsck.msdos fsck.vfat mkdosfs mkfs-fat mkfs-msdos mkfs-vfat mkfs.fat mkfs.msdos mkfs.vfat` |
| [GNU Parted](https://ftp.gnu.org/gnu/parted/) | 3.6 | same | parted 3.6-5+deb13u1 | 3 | `partprobe` |
| [acl](https://download.savannah.nongnu.org/releases/acl/) | 2.3.2 | same | acl 2.3.2-2+b1 | 129 | `chacl getfacl setfacl` |
| [attr](https://download.savannah.nongnu.org/releases/attr/) | 2.5.2 | same | attr 1:2.5.2-3 | 13 | `attr getfattr setfattr` |
| [pciutils](https://www.kernel.org/pub/software/utils/pciutils/) | 3.13.0 | same | pciutils 1:3.13.0-2 | 4 | `lspci` |
| [usbutils](https://www.kernel.org/pub/linux/utils/usb/usbutils/) | 018 | same | usbutils 1:018-2 | 5 | `lsusb` |
| [GNU ncurses](https://ftp.gnu.org/gnu/ncurses/) | 6.5+20250216 | same | ncurses-bin 6.5+20250216-2 | 51 | `captoinfo clear infocmp infotocap tabs tic toe tput tset` |
| [GNU ncurses](https://ftp.gnu.org/gnu/ncurses/) | 6.4 | 6.5+20250216 | ncurses-bin 6.4-4 | 6 | `reset tput tset` |
| [GNU ncurses](https://ftp.gnu.org/gnu/ncurses/) | 6.6 | 6.5+20250216 | unknown (Homebrew) | 18 | `clear tput` |
| [kbd](https://www.kernel.org/pub/linux/utils/kbd/) | 2.7.1 | same | kbd 2.7.1-2 | 147 | `chvt deallocvt dumpkeys fgconsole getkeycodes kbd_mode kbdinfo kbdrate loadkeys loadunimap mapscrn psfaddtable psfgettable psfstriptable psfxtable resizecons setfont setkeycodes setleds setvtrgb showconsolefont showkey unicode_start unicode_stop` |
| [fbset](https://tracker.debian.org/pkg/fbset) | 2.1 | same | fbset 2.1-34 | 2 | `fbset` |
| [xterm](https://invisible-island.net/xterm/xterm.log.html) | 398 | same | xterm 398-1 | 6 | `resize` |

`sed`: Most of its cases ran Debian 12's package of the same release.

`zip`: Zip gave the expected output. UnZip read back archives that our `zip` made.

`inetd`: Debian 13 has GNU's as `inetutils-inetd`. Its `inetd`, in `openbsd-inetd`, is
another program.

`ipcalc`: Debian 13 has ipcalc-ng's as `ipcalc-ng`. Its `ipcalc` package is another
program.

## Commands on another version

Some of these commands' cases, or all of them, came from a version that Debian stable does
not have, or from another project's program than the one that has the name there. Those
cases are to be captured again from Debian stable's.

| Program | Versions, with the cases from each | Debian 13 | Note |
|---|---|---|---|
| `awk` | GNU Awk 5.4.2 (14), GNU Awk 5.2.1 (2) | 5.2.1 |  |
| `bc` | GNU bc 1.08.2 (27), GNU bc 1.07.1 (1) | 1.07.1 |  |
| `bits` | util-linux 2.42.4 (5) | 2.41.5 |  |
| `chsh` | shadow-utils 4.17.5 (2), util-linux 2.41.6 (1) | 4.17.5 | Debian's `chsh` has no `-l`, so that case ran util-linux's. |
| `clear` | GNU ncurses 6.5+20250216 (5), GNU ncurses 6.6 (3) | 6.5+20250216 |  |
| `cmp` | GNU Diffutils 3.8 (18) | 3.10 |  |
| `column` | util-linux 2.38.1 (15) | 2.41.5 |  |
| `crond` | cron 3.0pl1 (1) | cronie 1.7.2 | Its case ran `cron`, the daemon of Debian's cron. Debian 13's `crond` is cronie's, which no case has run. |
| `dc` | GNU bc 1.08.2 (23), GNU bc 1.07.1 (2) | 1.07.1 |  |
| `diff` | GNU Diffutils 3.8 (31), GNU Diffutils 3.10 (19) | 3.10 |  |
| `dos2unix` | dos2unix 7.4.3 (10) | 7.5.2 |  |
| `egrep` | GNU Grep 3.8 (2) | 3.11 |  |
| `fgrep` | GNU Grep 3.8 (2) | 3.11 |  |
| `find` | GNU Findutils 4.9.0 (58), GNU Findutils 4.10.0 (16) | 4.10.0 |  |
| `gawk` | GNU Awk 5.4.2 (58), GNU Awk 5.2.1 (38) | 5.2.1 |  |
| `getconf` | GNU C Library 2.36 (6) | 2.41 |  |
| `getopt` | util-linux 2.38.1 (9) | 2.41.5 |  |
| `grep` | GNU Grep 3.12 (90), GNU Grep 3.11 (1) | 3.11 |  |
| `halt` | sysvinit 3.06 (2) | 3.14 |  |
| `hd` | util-linux 2.38.1 (5) | 2.41.5 |  |
| `hexdump` | util-linux 2.38.1 (7) | 2.41.5 |  |
| `patch` | GNU patch 2.7.6 (85), GNU patch 2.8 (1) | 2.8 |  |
| `poweroff` | sysvinit 3.06 (1) | 3.14 |  |
| `reboot` | sysvinit 3.06 (2) | 3.14 |  |
| `reset` | GNU ncurses 6.4 (1) | 6.5+20250216 |  |
| `rev` | util-linux 2.38.1 (5) | 2.41.5 |  |
| `runlevel` | sysvinit 3.06 (3) | 3.14 |  |
| `shutdown` | sysvinit 3.06 (5) | 3.14 |  |
| `strings` | GNU Binutils 2.40 (6) | 2.44 |  |
| `tput` | GNU ncurses 6.6 (15), GNU ncurses 6.4 (3), GNU ncurses 6.5+20250216 (1) | 6.5+20250216 |  |
| `tree` | tree 2.3.2 (7) | 2.2.1 |  |
| `tset` | GNU ncurses 6.4 (2), GNU ncurses 6.5+20250216 (1) | 6.5+20250216 |  |
| `unix2dos` | dos2unix 7.4.3 (10) | 7.5.2 |  |
| `which` | GNU which 2.26 (6) | 2.21 | Debian 13 has GNU's as `gnu-which`. Its default `which` is the one in debianutils. |
| `xargs` | GNU Findutils 4.10.0 (23), GNU Findutils 4.9.0 (16) | 4.10.0 |  |
| `xxd` | Vim 9.0.1378 (12) | 9.1.1230 |  |

## Commands that Debian stable does not have

No package in Debian stable has the original of these commands, so each is compared with
the named version from another source.

| Program | Version, with its cases | Package | Source, and why |
|---|---|---|---|
| `addpart` | util-linux 2.41.6 (8) | util-linux 2.41.6-1.fc43 | Fedora 43. Debian 13's util-linux packages do not have it. |
| `cal` | util-linux 2.41.6 (9) | util-linux 2.41.6-1.fc43 | Fedora 43. Debian 13's `cal`, in `ncal`, is a BSD one, not util-linux's. |
| `delpart` | util-linux 2.41.6 (6) | util-linux 2.41.6-1.fc43 | Fedora 43. Debian 13's util-linux packages do not have it. |
| `faillog` | shadow-utils 4.13.1 (5) | login 1:4.13.1+dfsg1-0+deb12u1 | Debian 12. Debian 13's shadow-utils packages do not have it. |
| `getino` | util-linux 2.42.4 (16) | util-linux-extra 2.42.4-1 | Debian testing (forky). It is new in util-linux 2.42. |
| `groupmems` | shadow-utils 4.13.1 (4) | passwd 1:4.13.1+dfsg1-0+deb12u1 | Debian 12. Debian 13's shadow-utils packages do not have it. |
| `hugetop` | procps 4.0.7 (10) | procps 4.0.7-2.1 | openSUSE Tumbleweed. Debian 13's procps does not have it. |
| `irqtop` | util-linux 2.41.6 (2) | util-linux 2.41.6-1.fc43 | Fedora 43. Debian 13's util-linux packages do not have it, and its `irqtop` package is another program. |
| `klogd` | sysklogd 1.5.1 (2) | sysklogd 1.5.1-r5 | Alpine Linux 3.20. Debian 13 has no sysklogd package, and its `klogd` is BusyBox's. |
| `last` | util-linux 2.38.1 (7) | util-linux 2.38.1-5+deb12u4 | Debian 12. Debian 13's `last`, in `wtmpdb`, is another program. |
| `lastb` | util-linux 2.38.1 (5) | util-linux 2.38.1-5+deb12u4 | Debian 12. Debian 13's util-linux packages do not have it. |
| `lastlog` | shadow-utils 4.13.1 (6) | login 1:4.13.1+dfsg1-0+deb12u1 | Debian 12. Debian 13's shadow-utils packages do not have it. |
| `lsclocks` | util-linux 2.42.4 (3) | util-linux-extra 2.42.4-1 | Debian unstable. Debian 13's util-linux packages do not have it. |
| `mesg` | util-linux 2.38.1 (8) | util-linux 2.38.1-5+deb12u4 | Debian 12. Debian 13's util-linux packages do not have it. |
| `utmpdump` | util-linux 2.38.1 (6) | util-linux 2.38.1-5+deb12u3, util-linux 2.38.1-5+deb12u4 | Debian 12. Debian 13's util-linux packages do not have it. |
| `write` | util-linux 2.38.1 (5) | bsdextrautils 2.38.1-5+deb12u4 | Debian 12. Debian 13's util-linux packages do not have it. |

## Cases that differ by system

These cases have expected output of their own on macOS, FreeBSD, Linux, or x86-64, in
`userland/COMMAND/suite/hosts/`. A new version of that system can change it, whatever the
original does. Some cases of `dnsdomainname`, `groups`, `hostname`, `logname`, and
`whoami` are compared with what the system's own tools print when the case runs.

| Program | System | Cases | Version | Where the output came from |
|---|---|---|---|---|
| `chcon` | FreeBSD | 3 | unknown | GNU's output with the system's own error for a file without a security context. |
| `chcon` | macOS | 3 | unknown | GNU's output with the system's own error for a file without a security context. |
| `date` | macOS | 1 | unknown | GNU's output with the system's own clock resolution. |
| `df` | FreeBSD | 2 | FreeBSD 15.2 | GNU's output with the system's own root device name, which widens a column. |
| `du` | FreeBSD | 1 | unknown | GNU's output with the system's own disk use. |
| `getconf` | FreeBSD | 1 | FreeBSD 15.2 | The system's own value of `PATH_MAX`. |
| `getconf` | macOS | 2 | unknown | The system's own values. |
| `getent` | FreeBSD | 1 | unknown | GNU's output with the system's own `/etc/hosts`. |
| `getfacl` | FreeBSD | 1 | unknown | The original's output with the system's own group names. |
| `getfacl` | macOS | 1 | unknown | The original's output with the system's own group names. |
| `groups` | FreeBSD | 1 | FreeBSD 15.2 | The system's own accounts. |
| `groups` | macOS | 1 | unknown | The system's own accounts. |
| `setarch` | x86-64 | 7 | util-linux 2.41.5-0+deb13u1 | The original on an x86-64 kernel, with records of its own. |
| `id` | FreeBSD | 2 | FreeBSD 15.2 | The system's own accounts. |
| `id` | macOS | 2 | unknown | The system's own accounts. |
| `info` | FreeBSD | 8 | unknown | GNU's output with the system's own value for a disabled terminal character. |
| `info` | macOS | 8 | unknown | GNU's output with the system's own value for a disabled terminal character. |
| `install` | FreeBSD | 2 | unknown | No record says. |
| `install` | Linux | 2 | unknown | No record says. |
| `install` | macOS | 2 | unknown | No record says. |
| `kill` | FreeBSD | 2 | FreeBSD 15.2 | The system's own signal list. |
| `kill` | macOS | 2 | unknown | The system's own signal list. |
| `lsfd` | FreeBSD | 1 | unknown | pipe(2), whose ends can both be read and written there. |
| `lzcmp` | FreeBSD | 3 | unknown | The original's output with the system's own name for a pipe. |
| `namei` | FreeBSD | 2 | unknown | The original's output with the system's own group names. |
| `namei` | macOS | 2 | unknown | The original's output with the system's own group names. |
| `showkey` | macOS | 1 | unknown | The original's output with the system's own error for a file that is not a terminal. |
| `stty` | FreeBSD | 30 | FreeBSD 15.2 | Terminal settings measured with the system's own `stty`: see the [observations](portable/freebsd-vm.md#core-replay). |
| `stty` | macOS | 25 | macOS 27.0.1 | Terminal settings measured with the system's own `stty`: see the [observations](../userland/stty/suite/hosts/macos/README.md). |
| `telinit` | FreeBSD | 1 | unknown | No record says. |
| `telinit` | Linux | 1 | unknown | No record says. |
| `telinit` | macOS | 1 | unknown | No record says. |
| `tset` | FreeBSD | 1 | ncurses-bin 6.5+20250216-2 | The original, in a Linux container. The other cases came from 6.4. |
| `tset` | Linux | 1 | ncurses-bin 6.5+20250216-2 | The original, in a Linux container. The other cases came from 6.4. |
| `tset` | macOS | 1 | ncurses-bin 6.5+20250216-2 | The original, in a Linux container. The other cases came from 6.4. |
| `uname` | Linux | 2 | unknown | No record says. |
| `utmpdump` | x86-64 | 1 | util-linux 2.38.1-5+deb12u3 | The original on x86-64, where a record is shorter. |
| `xzcmp` | FreeBSD | 6 | unknown | The original's output with the system's own name for a pipe. |

## Cases that the original did not give

The row in `ORACLE` for each of these cases names the original, or `none`, and says what
the original printed instead or why it could not run the case. Their expected output was
written by hand.

| Program | Original that the record names | Its other cases | Our own cases |
|---|---|---|---|
| `chvt` | kbd 2.7.1 | 2 | `switch bad-byte extra chvt-switches chvt-waits chvt-bad-number` |
| `colcrt` | none | 10 | `raw grouped-help` |
| `crond` | none | 1 | `startup` |
| `deallocvt` | kbd 2.7.1 | 1 | `release unused busy bad-number` |
| `dircolors` | none | 8 | `bterm` |
| `dnsdomainname` | hostname 3.25 | 4 | `refuse` |
| `dumpkeys` | kbd 2.7.1 | 1 | `long compose` |
| `ed` | none | 35 | `cve-2008-3916-long-name` |
| `fbset` | fbset 2.1 | 2 | `info show mode database timing unknown` |
| `fgconsole` | kbd 2.7.1 | 3 | `active next` |
| `halt` | sysvinit 3.06 | 2 | `operand` |
| `hexedit` | hexedit 1.6 | 5 | `bad-option extra-operand` |
| `iostat` | sysstat 12.7.5 | 2 | `usage` |
| `kbd_mode` | kbd 2.7.1 | 3 | `ascii unicode keycode scancode guard query` |
| `killall` | psmisc 23.7 | 9 | `namespace` |
| `lesskey` | GNU less 668 | 5 | `bad-option missing-output-argument extra-operand` |
| `loadkeys` | kbd 2.7.1 | 1 | `us uk de fr dvorak default overlay bad-map xkb binary` |
| `lscpu` | util-linux 2.41.5 | 3 | `extended parse json-parse json cache missing-root-extended missing-root-parse missing-root-caches` |
| `lsipc` | util-linux 2.41.5 | 4 | `segment queue semaphore-set` |
| `lsirq` | util-linux 2.41.5 | 2 | `order pairs` |
| `mpstat` | sysstat 12.7.5 | 1 | `usage` |
| `ntpd` | NTPsec 1.2.3 | 0 | `minsane foreground` |
| `openvt` | kbd 2.7.1 | 0 | `switch-wait first occupied force-exec user-root bad-byte` |
| `pgrep` | procps 4.0.4 | 8 | `namespace environment` |
| `pidof` | sysvinit 3.14 | 9 | `separator` |
| `pidstat` | sysstat 12.7.5 | 1 | `usage` |
| `pkill` | procps 4.0.4 | 9 | `release` |
| `poweroff` | sysvinit 3.06 | 1 | `invalid` |
| `ps` | procps 4.0.4 | 28 | `security groups namespace` |
| `pstree` | psmisc 23.7 | 4 | `security namespace` |
| `reboot` | sysvinit 3.06 | 2 | `invalid` |
| `sa1` | sysstat 12.7.5 | 0 | `usage` |
| `setfont` | kbd 2.7.1 | 1 | `save-only map-only save-load raw default reset byte-map double bad-map` |
| `setkeycodes` | kbd 2.7.1 | 1 | `extended fixed overflow` |
| `showkey` | kbd 2.7.1 | 4 | `keys scan` |
| `sshd` | OpenSSH 10.0p1 | 15 | `unsupported-keyword` |
| `su` | util-linux 2.41.5 | 18 | `no-set-id` |
| `sudo` | sudo 1.9.16p2 | 13 | `no-set-id` |
| `sysctl` | procps 4.0.4 | 13 | `roundtrip quiet config help` |
| `syslogd` | GNU Inetutils 2.6 | 1 | `inet` |
| `top` | procps 4.0.4 | 30 | `help geometry once keys inspect-shell` |
| `uptime` | procps 4.0.4 | 2 | `operand` |
| `vi` | none | 28 | `buffers sentences recover-edit hangup term window-long scriptout-joined` |
| `vmstat` | procps 4.0.4 | 4 | `disk disk-sum` |
| `watchdog` | watchdog 5.16 | 4 | `noact foreground` |
| `zip` | none | 48 | `sealed-ask sealed-differ` |

## Programs with no original, or no record of one

`psh` is Wonderland's own and stands in for no program. 150 of its cases are compared with
GNU Bash 5.2.37 (bash 5.2.37-2+b10).

No original gave the expected output of a case of the programs below, so they claim no
version. Their cases were written by hand.

| Program | Project | Debian 13 | Cases | Note |
|---|---|---|---|---|
| `beep` | [beep](https://github.com/spkr-beep/beep/releases) | 1.4.9 | 2 |  |
| `chroot` | [GNU Coreutils](https://ftp.gnu.org/gnu/coreutils/) | 9.7 | 7 | The other commands of GNU Coreutils are compared with the release that `userland/COREUTILS-REFERENCE` pins. |
| `clockdiff` | [iputils](https://github.com/iputils/iputils/releases) | 20240905 | 2 |  |
| `cron` | [cron](https://tracker.debian.org/pkg/cron) | 3.0pl1 | 2 |  |
| `cronnext` | [cronie](https://github.com/cronie-crond/cronie/releases) | 1.7.2 | 2 |  |
| `domainname` | [hostname](https://tracker.debian.org/pkg/hostname) | 3.25 | 2 |  |
| `findfs` | [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | 2.41.5 | 3 |  |
| `logoutd` | [shadow-utils](https://github.com/shadow-maint/shadow/releases) | no package | 1 | Debian 13's shadow-utils packages do not have it. |
| `nisdomainname` | [hostname](https://tracker.debian.org/pkg/hostname) | 3.25 | 2 |  |
| `ntpd` | [NTPsec](https://ftp.ntpsec.org/pub/releases/) | 1.2.3 | 5 |  |
| `openvt` | [kbd](https://www.kernel.org/pub/linux/utils/kbd/) | 2.7.1 | 6 |  |
| `sa1` | [sysstat](https://github.com/sysstat/sysstat/tags) | 12.7.5 | 3 |  |
| `setpgid` | [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | no package | 2 | Debian 13's util-linux packages do not have it. |
| `telinit` | [sysvinit](https://github.com/slicer69/sysvinit/releases) | 3.14 | 3 |  |
| `vigr` | [shadow-utils](https://github.com/shadow-maint/shadow/releases) | 4.17.5 | 7 |  |
| `vipw` | [shadow-utils](https://github.com/shadow-maint/shadow/releases) | 4.17.5 | 7 |  |
| `visudo` | [sudo](https://www.sudo.ws/releases/stable/) | 1.9.16p2 | 21 |  |
| `vlock` | [vlock](https://tracker.debian.org/pkg/vlock) | 2.2.2 | 4 |  |
| `ypdomainname` | [hostname](https://tracker.debian.org/pkg/hostname) | 3.25 | 2 |  |

## Where the option lists came from

[`tools/breplay/options.tsv`](../tools/breplay/options.tsv) lists each program's options,
but not the version of the manual that the list was made from. A suite's notes show that
version for 45 names, below. The lists of `crond` and `klogd` are of our own manuals'
options, and `psh` has no original manual. For the other 547 names the version is unknown.

| Project | Manual | Commands |
|---|---|---|
| GNU tar | 1.35 | `tar` |
| bzip2 | 1.0.8 | `bunzip2 bzcat bzcmp bzdiff bzegrep bzfgrep bzgrep bzip2 bzip2recover bzless bzmore` |
| XZ Utils | 5.8.1 | `lzcmp lzdiff lzegrep lzfgrep lzgrep lzless lzmadec lzmainfo lzmore xzcmp xzdec xzdiff xzegrep xzfgrep xzgrep xzless xzmore` |
| Zstandard | 1.5.7 | `zstd` |
| Zip | 3.0 | `zip` |
| UnZip | 6.0 | `unzip` |
| GNU less | 668 | `less` |
| man-db | 2.13.1 | `accessdb apropos catman lexgrog man-recode manconv mandb manpath whatis zsoelim` |
| GNU groff | 1.23.0 | `nroff` |
| GNU Accounting Utilities | 6.6.4 | `dump-utmp` |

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
| `bu-diff` | GNU Diffutils 3.12 (13), GNU patch 2.8.1 (3) |
| `bu-fmt` | GNU Coreutils 9.7 (9) |
| `bu-hash` | GNU Coreutils 9.7 (10) |
| `bu-human` | GNU Coreutils 9.7 (21) |
| `bu-locale` | GNU Coreutils 9.7 (2) |
| `bu-num` | GNU Coreutils 9.7 (1), GNU bc 1.08.2 (4) |
| `bu-opt` | GNU Coreutils 9.7 (14) |
| `bu-pcre` | GNU Grep 3.12 (24), GNU Grep 3.8 (2) |
| `bu-quote` | GNU Coreutils 9.7 (7) |
| `bu-regex` | GNU Grep 3.8 (14), GNU sed 4.9 (6) |
| `bu-syslog` | util-linux 2.41.5 (1) |
| `bu-time` | GNU Coreutils 9.7 (22) |
| `bu-utmp` | util-linux 2.38.1 (1) |
| `bu-uuid` | util-linux 2.41.5 (2) |
| `bu-walk` | GNU Coreutils 9.7 (3) |
| `archive-roundtrip` | GNU Coreutils 9.7 (23), GNU sed 4.9 (1), GNU Awk 5.2.1 (1), GNU Findutils 4.10.0 (1), GNU Diffutils 3.10 (2), file 5.46 (1), GNU tar 1.35 (1), GNU Gzip 1.13 (3), bzip2 1.0.8 (3), XZ Utils 5.8.1 (5), Zstandard 1.5.7 (3), Zip 3.0 (1), UnZip 6.0 (2), GNU cpio 2.15 (1), lzop 1.04 (1), GNU Sharutils 4.15.2 (2), dash 0.5.12 (1) |
| `bytes-tar` | GNU Coreutils 9.7 (19), GNU Findutils 4.10.0 (1), GNU tar 1.35 (1), dash 0.5.12 (1), GNU Binutils 2.44 (1) |
| `compare-merge` | GNU Coreutils 9.7 (13), GNU sed 4.9 (1), GNU Diffutils 3.10 (4), dash 0.5.12 (1) |
| `file-trees` | GNU Coreutils 9.7 (22), GNU sed 4.9 (1), GNU Awk 5.2.1 (1), GNU Findutils 4.10.0 (2), dash 0.5.12 (1) |
| `net-edit` | GNU Coreutils 9.7 (9), GNU Grep 3.11 (1), GNU Diffutils 3.10 (2), dash 0.5.12 (1), Vim 9.1.1230 (1), GNU ed 1.21.1 (1), curl 8.14.1 (1), GNU Wget 1.25.0 (1), GNU Inetutils 2.6 (2), BIND 9 9.20.30 (3), whois 5.6.3 (1), OpenBSD netcat 1.229 (1), tftp-hpa 5.2+20240610 (1) |
| `numbers-dates` | GNU Coreutils 9.7 (24), GNU sed 4.9 (1), GNU Diffutils 3.10 (1), GNU bc 1.07.1 (1), dash 0.5.12 (1), GNU C Library 2.41 (1) |
| `report-generator` | GNU Coreutils 9.7 (15), GNU Grep 3.11 (1), GNU sed 4.9 (1), GNU Awk 5.2.1 (1), dash 0.5.12 (1), util-linux 2.41.5 (1) |
| `text-pipeline` | GNU Coreutils 9.7 (31), GNU Grep 3.11 (1), GNU sed 4.9 (1), GNU Awk 5.2.1 (1), GNU Diffutils 3.10 (2), dash 0.5.12 (1), util-linux 2.41.5 (2) |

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
  no record, and `own` for `psh`.

A program measured against several packages has a list in each of `project`, `version`,
`package`, `cases`, and `announced`, separated by a semicolon and a space, in one order:
the package with the most cases first. `systems` is a list of the same form, in an order
of its own. `none` means that there is nothing to name, and `unknown` that no record says.
Homebrew's records give a version but not the package's revision.
