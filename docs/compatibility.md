<!-- Written by `python3 scripts/reference-versions.py`. Do not edit it by hand. -->

# The versions Wonderland is compared with

Wonderland claims compatibility with the versions named here, not with whatever is newest.
When a project releases a new version, nothing here speaks for it until its output has
been captured and compared.

Each version was read from the records that captures keep, in
`userland/COMMAND/suite/golden/ORACLE`: a case's row names the original that gave the
expected output, or that read ours back, and its version. 595 names are installed, second
spellings such as `mkfs-ext2` for `mkfs.ext2` included. 578 of them have such records,
from 84 projects, and 16 have none. Being listed does not mean that every option works:
see the [status](../README.md#status).

## By project

A project's name links to where it announces new versions. The cases are the recorded
cases of these commands' suites. A name without a suite of its own, such as `linux32`,
which is `setarch`, shares its program's cases, which are counted once.

| Project | Version | Package it was run from | Cases | Commands |
|---|---|---|---|---|
| [GNU Coreutils](https://ftp.gnu.org/gnu/coreutils/) | 9.7 | coreutils 9.7-3 | 1,357 | `[ arch b2sum base32 base64 basename basenc bracket cat chcon chgrp chmod chown cksum comm cp csplit cut date dd df dir dircolors dirname du echo env expand expr factor false fmt fold groups head hostid id install join link ln logname ls md5sum mkdir mkfifo mknod mktemp mv nice nl nohup nproc numfmt od paste pathchk pinky pr printenv printf ptx pwd readlink realpath rm rmdir runcon seq sha1sum sha224sum sha256sum sha384sum sha512sum shred shuf sleep sort split stat stdbuf stty sum sync tac tail tee test timeout touch tr true truncate tsort tty uname unexpand uniq unlink users vdir wc who whoami yes` |
| [GNU Grep](https://ftp.gnu.org/gnu/grep/) | 3.8 | grep 3.8-5 | 4 | `egrep fgrep` |
| [GNU Grep](https://ftp.gnu.org/gnu/grep/) | 3.12 | unknown (Homebrew) | 90 | `grep` |
| [GNU sed](https://ftp.gnu.org/gnu/sed/) | 4.9 | sed 4.9-1+deb12u1 | 74 | `sed` |
| [GNU Awk](https://ftp.gnu.org/gnu/gawk/) | 5.4.2 | unknown (Homebrew) | 72 | `awk gawk` |
| [GNU Awk](https://ftp.gnu.org/gnu/gawk/) | 5.2.1 | gawk 1:5.2.1-2+b2 | 3 | `awk gawk` |
| [GNU Findutils](https://ftp.gnu.org/gnu/findutils/) | 4.10.0 | findutils 4.10.0-3, locate 4.10.0-3 | 33 | `find locate updatedb xargs` |
| [GNU Findutils](https://ftp.gnu.org/gnu/findutils/) | 4.9.0 | findutils 4.9.0-4 | 74 | `find xargs` |
| [GNU Diffutils](https://ftp.gnu.org/gnu/diffutils/) | 3.10 | diffutils 1:3.10-4 | 48 | `diff diff3 sdiff` |
| [GNU Diffutils](https://ftp.gnu.org/gnu/diffutils/) | 3.8 | diffutils 1:3.8-4 | 49 | `cmp diff` |
| [GNU patch](https://ftp.gnu.org/gnu/patch/) | 2.7.6 | patch 2.7.6-7+deb12u1 | 29 | `patch` |
| [GNU bc](https://ftp.gnu.org/gnu/bc/) | 1.08.2 | unknown (Homebrew) | 50 | `bc dc` |
| [GNU bc](https://ftp.gnu.org/gnu/bc/) | 1.07.1 | dc 1.07.1-4+b1 | 2 | `dc` |
| [GNU M4](https://ftp.gnu.org/gnu/m4/) | 1.4.19 | m4 1.4.19-8 | 11 | `m4` |
| [GNU which](https://ftp.gnu.org/gnu/which/) | 2.26 | unknown (Homebrew) | 6 | `which` |
| [GNU Time](https://ftp.gnu.org/gnu/time/) | 1.9 | time 1.9-0.2+b1 | 4 | `time` |
| [file](https://astron.com/pub/file/) | 5.46 | file 1:5.46-5 | 72 | `file` |
| [tree](https://gitlab.com/OldManProgrammer/unix-tree/-/tags) | 2.3.2 | unknown (Homebrew) | 7 | `tree` |
| [pv](https://www.ivarch.com/programs/pv.shtml) | 1.9.31 | pv 1.9.31-1 | 6 | `pv` |
| [moreutils](https://tracker.debian.org/pkg/moreutils) | 0.69 | moreutils 0.69-1+b1 | 3 | `ts` |
| [dos2unix](https://dos2unix.sourceforge.io/) | 7.4.3 | dos2unix 7.4.3-1 | 20 | `dos2unix unix2dos` |
| [GNU tar](https://ftp.gnu.org/gnu/tar/) | 1.35 | tar 1.35+dfsg-3.1 | 286 | `tar` |
| [GNU Gzip](https://ftp.gnu.org/gnu/gzip/) | 1.13 | gzip 1.13-1+deb13u1 | 162 | `gunzip gzexe gzip uncompress zcat zcmp zdiff zegrep zfgrep zforce zgrep zless zmore znew` |
| [bzip2](https://sourceware.org/bzip2/) | 1.0.8 | bzip2 1.0.8-6 | 174 | `bunzip2 bzcat bzcmp bzdiff bzegrep bzfgrep bzgrep bzip2 bzip2recover bzless bzmore` |
| [XZ Utils](https://github.com/tukaani-project/xz/releases) | 5.8.1 | xz-utils 5.8.1-1+deb13u2, xzdec 5.8.1-1+deb13u2 | 379 | `lzcat lzcmp lzdiff lzegrep lzfgrep lzgrep lzless lzma lzmadec lzmainfo lzmore unlzma unxz xz xzcat xzcmp xzdec xzdiff xzegrep xzfgrep xzgrep xzless xzmore` |
| [Zstandard](https://github.com/meta/zstd/releases) | 1.5.7 | zstd 1.5.7+dfsg-1+deb13u1 | 156 | `unzstd zstd zstdcat zstdgrep zstdless zstdmt` |
| [Zip](https://infozip.sourceforge.net/Zip.html) | 3.0 | zip 3.0-15+deb13u1 | 45 | `zip zipnote zipsplit` |
| [UnZip](https://infozip.sourceforge.net/UnZip.html) | 6.0 | unzip 6.0-29+deb13u1 | 28 | `funzip unzip zip zipinfo` |
| [GNU cpio](https://ftp.gnu.org/gnu/cpio/) | 2.15 | cpio 2.15+dfsg-2 | 26 | `cpio` |
| [lzop](https://www.lzop.org/) | 1.04 | lzop 1.04-2+b1 | 92 | `lzop` |
| [GNU Sharutils](https://ftp.gnu.org/gnu/sharutils/) | 4.15.2 | sharutils 1:4.15.2-12 | 79 | `shar unshar uudecode uuencode` |
| [Vim](https://github.com/vim/vim/tags) | 9.1.1230 | vim 2:9.1.1230-2+deb13u2 | 53 | `ex vi view` |
| [Vim](https://github.com/vim/vim/tags) | 9.0.1378 | xxd 2:9.0.1378-2+deb12u2 | 12 | `xxd` |
| [GNU nano](https://ftp.gnu.org/gnu/nano/) | 8.4 | nano 8.4-1+deb13u1 | 10 | `nano rnano` |
| [GNU ed](https://ftp.gnu.org/gnu/ed/) | 1.21.1 | ed 1.21.1-1 | 38 | `ed red` |
| [hexedit](https://github.com/pixel/hexedit/tags) | 1.6 | hexedit 1.6-2 | 7 | `hexedit` |
| [GNU less](https://www.greenwoodsoftware.com/less/) | 668 | less 668-1 | 80 | `less lessecho lesskey` |
| [man-db](https://download.savannah.nongnu.org/releases/man-db/) | 2.13.1 | man-db 2.13.1-1 | 231 | `accessdb apropos catman lexgrog man man-recode manconv mandb manpath whatis zsoelim` |
| [GNU groff](https://ftp.gnu.org/gnu/groff/) | 1.23.0 | groff-base 1.23.0-9 | 62 | `nroff` |
| [GNU Texinfo](https://ftp.gnu.org/gnu/texinfo/) | 7.1.1 | info 7.1.1-1+b1 | 57 | `info` |
| [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | 2.41.5 | bsdextrautils 2.41.5-0+deb13u1, bsdutils 1:2.41.5-0+deb13u1, fdisk 2.41.5-0+deb13u1, login 1:4.16.0-2+really2.41.5-0+deb13u1, mount 2.41.5-0+deb13u1, util-linux 2.41.5-0+deb13u1, util-linux-extra 2.41.5-0+deb13u1, uuid-runtime 2.41.5-0+deb13u1 | 1,170 | `agetty blkdiscard blkid blockdev cfdisk chcpu chmem choom chrt col colcrt colrm coresched ctrlaltdel dmesg enosys exch fadvise fallocate fdisk fincore findmnt flock fsck fsck-minix fsck.minix fsfreeze fstrim getty hardlink hwclock i386 ionice ipcmk ipcrm ipcs isosize linux32 linux64 logger login look losetup lsblk lscpu lsfd lsipc lsirq lslocks lslogins lsmem lsns mcookie mkfs mkfs-minix mkfs.minix mkswap more mount mountpoint namei newgrp nologin nsenter partx pipesz prlimit readprofile rename renice resizepart rtcwake runuser script scriptlive scriptreplay setarch setpriv setsid setterm sfdisk sg su sulogin swaplabel swapoff swapon switch_root taskset uclampset ul umount uname26 unshare uuidgen uuidparse waitpid wall wdctl whereis wipefs x86_64` |
| [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | 2.38.1 | bsdextrautils 2.38.1-5+deb12u4, util-linux 2.38.1-5+deb12u3, util-linux 2.38.1-5+deb12u4 | 71 | `column getopt hd hexdump last lastb mesg rev utmpdump write` |
| [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | 2.41.6 | util-linux 2.41.6-1.fc43 | 26 | `addpart cal chsh delpart irqtop` |
| [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | 2.42.4 | util-linux-extra 2.42.4-1 | 24 | `bits getino lsclocks` |
| [procps](https://gitlab.com/procps-ng/procps/-/tags) | 4.0.4 | procps 2:4.0.4-9 | 174 | `free kill pgrep pidwait pkill pmap ps pwdx skill slabtop snice sysctl tload top uptime vmstat w watch` |
| [procps](https://gitlab.com/procps-ng/procps/-/tags) | 4.0.7 | procps 4.0.7-2.1 | 10 | `hugetop` |
| [psmisc](https://gitlab.com/psmisc/psmisc/-/tags) | 23.7 | psmisc 23.7-2 | 34 | `fuser killall peekfd prtstat pslog pstree` |
| [lsof](https://github.com/lsof-org/lsof/releases) | 4.99.4 | lsof 4.99.4+dfsg-2 | 7 | `lsof` |
| [sysstat](https://github.com/sysstat/sysstat/tags) | 12.7.5 | sysstat 12.7.5-2+b2 | 21 | `iostat mpstat pidstat sa1 sa2 sadc sadf sar` |
| [shadow-utils](https://github.com/shadow-maint/shadow/releases) | 4.17.5 | passwd 1:4.17.5-0+deb13u1, uidmap 1:4.17.5-0+deb13u1 | 80 | `chage chfn chgpasswd chpasswd chsh expiry getsubids gpasswd groupadd groupdel groupmod grpck grpconv grpunconv newgidmap newuidmap newusers passwd pwck pwconv pwunconv useradd userdel usermod` |
| [shadow-utils](https://github.com/shadow-maint/shadow/releases) | 4.13.1 | login 1:4.13.1+dfsg1-0+deb12u1, passwd 1:4.13.1+dfsg1-0+deb12u1 | 15 | `faillog groupmems lastlog` |
| [adduser](https://tracker.debian.org/pkg/adduser) | 3.152 | adduser 3.152 | 22 | `addgroup adduser delgroup deluser` |
| [sudo](https://www.sudo.ws/releases/stable/) | 1.9.16p2 | sudo 1.9.16p2-3+deb13u5 | 14 | `sudo` |
| [cron](https://tracker.debian.org/pkg/cron) | 3.0pl1 | cron 3.0pl1-197 | 9 | `crond crontab` |
| [anacron](https://tracker.debian.org/pkg/anacron) | 2.3 | anacron 2.3-43 | 1 | `anacron` |
| [logrotate](https://github.com/logrotate/logrotate/releases) | 3.22.0 | logrotate 3.22.0-1+b2 | 1 | `logrotate` |
| [sysvinit](https://github.com/slicer69/sysvinit/releases) | 3.06 | sysvinit-core 3.06-4 | 16 | `halt poweroff reboot runlevel shutdown` |
| [sysvinit](https://github.com/slicer69/sysvinit/releases) | 3.14 | sysvinit-utils 3.14-4 | 11 | `killall5 pidof` |
| [GNU Accounting Utilities](https://ftp.gnu.org/gnu/acct/) | 6.6.4 | acct 6.6.4-8 | 156 | `ac accton dump-acct dump-utmp lastcomm sa` |
| [sysklogd](https://github.com/troglobit/sysklogd/releases) | 1.5.1 | sysklogd 1.5.1-r5 | 2 | `klogd` |
| [dpkg](https://tracker.debian.org/pkg/dpkg) | 1.22.22 | dpkg 1.22.22 | 7 | `start-stop-daemon` |
| [debianutils](https://tracker.debian.org/pkg/debianutils) | 5.23.2 | debianutils 5.23.2 | 10 | `run-parts` |
| [watchdog](https://sourceforge.net/projects/watchdog/files/watchdog/) | 5.16 | watchdog 5.16-1.1 | 6 | `watchdog` |
| [adjtimex](https://tracker.debian.org/pkg/adjtimex) | 1.29 | adjtimex 1.29-12 | 2 | `adjtimex` |
| [GNU C Library](https://ftp.gnu.org/gnu/glibc/) | 2.41 | libc-bin 2.41-12+deb13u5, libc-bin 2.41-12+deb13u6 | 38 | `getent iconv ldd locale localedef tzselect zdump zic` |
| [GNU C Library](https://ftp.gnu.org/gnu/glibc/) | 2.36 | libc-bin 2.36-9+deb12u14 | 6 | `getconf` |
| [GNU gettext](https://ftp.gnu.org/gnu/gettext/) | 0.23.1 | gettext-base 0.23.1-2 | 89 | `envsubst gettext ngettext` |
| [curl](https://curl.se/changes.html) | 8.14.1 | curl 8.14.1-2+deb13u7 | 88 | `curl` |
| [GNU Wget](https://ftp.gnu.org/gnu/wget/) | 1.25.0 | wget 1.25.0-2 | 55 | `wget` |
| [OpenSSH](https://www.openssh.org/releasenotes.html) | 10.0p1 | openssh-server 1:10.0p1-7+deb13u4 | 16 | `sshd` |
| [iproute2](https://www.kernel.org/pub/linux/utils/net/iproute2/) | 6.15.0 | iproute2 6.15.0-1 | 85 | `ip ss` |
| [net-tools](https://sourceforge.net/projects/net-tools/files/) | 2.10 | net-tools 2.10-1.3 | 68 | `arp ifconfig ipmaddr iptunnel nameif netstat route` |
| [iputils](https://github.com/iputils/iputils/releases) | 20240905 | iputils-arping 3:20240905-3, iputils-ping 3:20240905-3, iputils-tracepath 3:20240905-3 | 50 | `arping ping6 tracepath` |
| [GNU Inetutils](https://ftp.gnu.org/gnu/inetutils/) | 2.6 | inetutils-ftp 2:2.6-3+deb13u3, inetutils-ftpd 2:2.6-3+deb13u3, inetutils-inetd 2:2.6-3+deb13u3, inetutils-ping 2:2.6-3+deb13u3, inetutils-syslogd 2:2.6-3+deb13u3, inetutils-telnet 2:2.6-3+deb13u3, inetutils-telnetd 2:2.6-3+deb13u3, inetutils-traceroute 2:2.6-3+deb13u3 | 22 | `ftp ftpd inetd ping syslogd telnet telnetd traceroute` |
| [BIND 9](https://downloads.isc.org/isc/bind9/) | 9.20.30 | bind9-dnsutils 1:9.20.30-1~deb13u1, bind9-host 1:9.20.30-1~deb13u1 | 9 | `dig host nslookup` |
| [whois](https://tracker.debian.org/pkg/whois) | 5.6.3 | whois 5.6.3 | 7 | `mkpasswd whois` |
| [OpenBSD netcat](https://tracker.debian.org/pkg/netcat-openbsd) | 1.229 | netcat-openbsd 1.229-1 | 6 | `nc` |
| [socat](http://www.dest-unreach.org/socat/) | 1.8.0.3 | socat 1.8.0.3-1+deb13u1 | 4 | `socat` |
| [tftp-hpa](https://www.kernel.org/pub/software/network/tftp/) | 5.2+20240610 | tftp-hpa 5.2+20240610-3, tftpd-hpa 5.2+20240610-3 | 10 | `tftp tftpd` |
| [hostname](https://tracker.debian.org/pkg/hostname) | 3.25 | hostname 3.25 | 6 | `dnsdomainname hostname` |
| [ifupdown](https://tracker.debian.org/pkg/ifupdown) | 0.8.44 | ifupdown 0.8.44+deb13u1 | 9 | `ifdown ifup` |
| [ipcalc-ng](https://gitlab.com/ipcalc/ipcalc/-/tags) | 1.0.3 | ipcalc-ng 1.0.3-2+b1 | 4 | `ipcalc` |
| [NTPsec](https://ftp.ntpsec.org/pub/releases/) | 1.2.3 | ntpsec 1.2.3+dfsg1-8 | 2 | `ntpd` |
| [rdate](https://github.com/resurrecting-open-source-projects/openrdate/tags) | 1.11 | rdate 1:1.11-3+b1 | 3 | `rdate` |
| [Sendmail](https://ftp.sendmail.org/) | 8.18.1 | sendmail-bin 8.18.1-6+b1 | 4 | `sendmail` |
| [GNU Binutils](https://ftp.gnu.org/gnu/binutils/) | 2.44 | binutils 2.44-3 | 224 | `addr2line ar c++filt cxxfilt elfedit nm objcopy objdump ranlib readelf size strip` |
| [GNU Binutils](https://ftp.gnu.org/gnu/binutils/) | 2.40 | binutils 2.40-2 | 6 | `strings` |
| [e2fsprogs](https://www.kernel.org/pub/linux/kernel/people/tytso/e2fsprogs/) | 1.47.2 | e2fsprogs 1.47.2-3+b12, logsave 1.47.2-3+b12 | 96 | `badblocks chattr debugfs dumpe2fs e2freefrag e2fsck e2image e2label e2undo filefrag fsck-ext2 fsck.ext2 logsave lsattr mke2fs mkfs-ext2 mkfs.ext2 mklost+found mklost-found resize2fs tune2fs` |
| [dosfstools](https://github.com/dosfstools/dosfstools/releases) | 4.2 | dosfstools 4.2-1.2 | 65 | `dosfsck dosfslabel fatlabel fsck-fat fsck-msdos fsck-vfat fsck.fat fsck.msdos fsck.vfat mkdosfs mkfs-fat mkfs-msdos mkfs-vfat mkfs.fat mkfs.msdos mkfs.vfat` |
| [GNU Parted](https://ftp.gnu.org/gnu/parted/) | 3.6 | parted 3.6-5+deb13u1 | 3 | `partprobe` |
| [acl](https://download.savannah.nongnu.org/releases/acl/) | 2.3.2 | acl 2.3.2-2+b1 | 129 | `chacl getfacl setfacl` |
| [attr](https://download.savannah.nongnu.org/releases/attr/) | 2.5.2 | attr 1:2.5.2-3 | 13 | `attr getfattr setfattr` |
| [pciutils](https://www.kernel.org/pub/software/utils/pciutils/) | 3.13.0 | pciutils 1:3.13.0-2 | 4 | `lspci` |
| [usbutils](https://www.kernel.org/pub/linux/utils/usb/usbutils/) | 018 | usbutils 1:018-2 | 5 | `lsusb` |
| [GNU ncurses](https://ftp.gnu.org/gnu/ncurses/) | 6.5+20250216 | ncurses-bin 6.5+20250216-2 | 50 | `captoinfo clear infocmp infotocap tabs tic toe tput` |
| [GNU ncurses](https://ftp.gnu.org/gnu/ncurses/) | 6.4 | ncurses-bin 6.4-4 | 6 | `reset tput tset` |
| [GNU ncurses](https://ftp.gnu.org/gnu/ncurses/) | 6.6 | unknown (Homebrew) | 18 | `clear tput` |
| [kbd](https://www.kernel.org/pub/linux/utils/kbd/) | 2.7.1 | kbd 2.7.1-2 | 197 | `chvt deallocvt dumpkeys fgconsole getkeycodes kbd_mode kbdinfo kbdrate loadkeys loadunimap mapscrn openvt psfaddtable psfgettable psfstriptable psfxtable resizecons setfont setkeycodes setleds setvtrgb showconsolefont showkey unicode_start unicode_stop` |
| [fbset](https://tracker.debian.org/pkg/fbset) | 2.1 | fbset 2.1-34 | 8 | `fbset` |
| [xterm](https://invisible-island.net/xterm/xterm.log.html) | 398 | xterm 398-1 | 6 | `resize` |

`crond`: The record is of Debian's cron. README.md lists `crond` with cronie, which no
case has run.

## Programs measured against more than one version

Where these are versions of one project, the program should settle on one of them, with
its other cases captured again.

| Program | Versions, with the cases from each | Note |
|---|---|---|
| `awk` | GNU Awk 5.4.2 (14), GNU Awk 5.2.1 (2) |  |
| `chsh` | shadow-utils 4.17.5 (2), util-linux 2.41.6 (1) | Debian's `chsh` has no `-l`, so that case ran util-linux's. |
| `clear` | GNU ncurses 6.5+20250216 (5), GNU ncurses 6.6 (3) |  |
| `dc` | GNU bc 1.08.2 (23), GNU bc 1.07.1 (2) |  |
| `diff` | GNU Diffutils 3.8 (31), GNU Diffutils 3.10 (19) |  |
| `find` | GNU Findutils 4.9.0 (58), GNU Findutils 4.10.0 (14) |  |
| `gawk` | GNU Awk 5.4.2 (58), GNU Awk 5.2.1 (1) |  |
| `tput` | GNU ncurses 6.6 (15), GNU ncurses 6.4 (3), GNU ncurses 6.5+20250216 (1) |  |
| `xargs` | GNU Findutils 4.9.0 (16), GNU Findutils 4.10.0 (7) |  |
| `zip` | Zip 3.0 (37), UnZip 6.0 (3) | Zip gave the expected output. UnZip read back archives that our `zip` made. |

## Programs with no original, or no record of one

`psh` is Wonderland's own and stands in for no program. 150 of its cases are compared with
GNU Bash 5.2.37 (bash 5.2.37-2+b10).

No case of the programs below was captured from an original, so they claim no version.
Their cases were written by hand.

| Program | Project | Cases | Note |
|---|---|---|---|
| `beep` | [beep](https://github.com/spkr-beep/beep/releases) | 2 |  |
| `chroot` | [GNU Coreutils](https://ftp.gnu.org/gnu/coreutils/) | 7 | The other commands of GNU Coreutils are compared with the release that `userland/COREUTILS-REFERENCE` pins. |
| `clockdiff` | [iputils](https://github.com/iputils/iputils/releases) | 2 |  |
| `cron` | [cron](https://tracker.debian.org/pkg/cron) | 2 |  |
| `cronnext` | [cronie](https://github.com/cronie-crond/cronie/releases) | 2 |  |
| `domainname` | [hostname](https://tracker.debian.org/pkg/hostname) | 2 |  |
| `findfs` | [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | 3 |  |
| `logoutd` | [shadow-utils](https://github.com/shadow-maint/shadow/releases) | 1 |  |
| `nisdomainname` | [hostname](https://tracker.debian.org/pkg/hostname) | 2 |  |
| `setpgid` | [util-linux](https://www.kernel.org/pub/linux/utils/util-linux/) | 2 |  |
| `telinit` | [sysvinit](https://github.com/slicer69/sysvinit/releases) | 3 |  |
| `vigr` | [shadow-utils](https://github.com/shadow-maint/shadow/releases) | 7 |  |
| `vipw` | [shadow-utils](https://github.com/shadow-maint/shadow/releases) | 7 |  |
| `visudo` | [sudo](https://www.sudo.ws/releases/stable/) | 21 |  |
| `vlock` | [vlock](https://tracker.debian.org/pkg/vlock) | 4 |  |
| `ypdomainname` | [hostname](https://tracker.debian.org/pkg/hostname) | 2 |  |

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
the tables above leave out. A battery's row counts commands, not cases.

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
- `cases`: how many recorded cases came from that package;
- `announced`: where the project announces new versions;
- `option_list`: the version of the manual that the option list came from, or `own` for
  our own manual.

A program measured against several packages has a list in each of `project`, `version`,
`package`, `cases`, and `announced`, separated by a semicolon and a space, in one order:
the package with the most cases first. `none` means that there is nothing to name, and
`unknown` that no record says. Homebrew's records give a version but not the package's
revision.
