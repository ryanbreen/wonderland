<!-- Written by `python3 scripts/command-pages.py`. Do not edit it by hand. -->

# Commands

Each command has a page with its options, and with examples and what it lacks where its [manual page](../../userland/man/pages) has them.

- [Files, text, and everyday commands](#files-text-and-everyday-commands)
- [Archives and compression](#archives-and-compression)
- [Shell, editors, pagers, and manuals](#shell-editors-pagers-and-manuals)
- [Processes, users, and the running system](#processes-users-and-the-running-system)
- [Networking](#networking)
- [Binaries, file systems, and hardware](#binaries-file-systems-and-hardware)
- [Made for Breenix](#made-for-breenix)
- [Wonderland's own tools](#wonderlands-own-tools)
- [Files that the commands read](#files-that-the-commands-read)

## Files, text, and everyday commands

[GNU Coreutils](#gnu-coreutils) · [GNU Grep](#gnu-grep) · [GNU sed](#gnu-sed) · [GNU Awk](#gnu-awk) · [GNU Findutils](#gnu-findutils) · [ripgrep](#ripgrep) · [fd](#fd) · [GNU Diffutils](#gnu-diffutils) · [GNU patch](#gnu-patch) · [GNU bc](#gnu-bc) · [GNU M4](#gnu-m4) · [GNU which](#gnu-which) · [GNU Time](#gnu-time) · [file](#file) · [jq](#jq) · [tree](#tree) · [ncdu](#ncdu) · [pv](#pv) · [moreutils](#moreutils) · [dos2unix](#dos2unix)

### GNU Coreutils

Files, text, checksums, and the rest of the basics.

- [`[`](bracket.md): Evaluate a condition enclosed in brackets
- [`arch`](arch.md): Print the machine architecture
- [`b2sum`](b2sum.md): Compute or verify BLAKE2b file digests
- [`base32`](base32.md): Encode bytes as base32 or decode base32 text
- [`base64`](base64.md): Encode bytes as base64 or decode base64 text
- [`basename`](basename.md): Extract the last component of a path
- [`basenc`](basenc.md): Encode binary data using a selected alphabet
- [`cat`](cat.md): Join files on standard output
- [`chcon`](chcon.md): Change the SELinux security context of files
- [`chgrp`](chgrp.md): Change the group of a file
- [`chmod`](chmod.md): Change permission bits
- [`chown`](chown.md): Change file ownership
- [`chroot`](chroot.md): Run a program with a different filesystem root
- [`cksum`](cksum.md): Compute checksums or verify saved digests
- [`comm`](comm.md): Separate common and unique lines of sorted files
- [`cp`](cp.md): Copy files or directory trees
- [`csplit`](csplit.md): Cut a file into numbered pieces at line boundaries
- [`cut`](cut.md): Select bytes, characters or fields from each record
- [`date`](date.md): Format a date or set the system clock
- [`dd`](dd.md): Copy and convert a file in blocks
- [`df`](df.md): Report space on mounted filesystems
- [`dir`](dir.md): List directory entries in columns
- [`dircolors`](dircolors.md): Translate file color rules into shell commands
- [`dirname`](dirname.md): Extract the directory part of a path
- [`du`](du.md): Measure space under files and directories
- [`echo`](echo.md): Print words separated by spaces
- [`env`](env.md): Edit the environment for a command
- [`expand`](expand.md): Replace tabs with spaces at tab stops
- [`expr`](expr.md): Evaluate integer or string expressions
- [`factor`](factor.md): Print prime factors
- [`false`](false.md): Return a failing exit status
- [`fmt`](fmt.md): Fill lines of prose
- [`fold`](fold.md): Wrap long input lines at a width
- [`groups`](groups.md): List group memberships by name
- [`head`](head.md): Read the beginning of a file or stream
- [`hostid`](hostid.md): Display the numeric host identifier
- [`id`](id.md): Display user and group credentials
- [`install`](install.md): Copy files with selected permissions and ownership
- [`join`](join.md): Pair sorted records with equal fields
- [`link`](link.md): Add another directory entry for a file
- [`ln`](ln.md): Make hard links or symbolic links
- [`logname`](logname.md): Print the login account for the terminal
- [`ls`](ls.md): List files and directory contents
- [`md5sum`](md5sum.md): Compute or verify MD5 file digests
- [`mkdir`](mkdir.md): Create directories and missing parents
- [`mkfifo`](mkfifo.md): Create named pipes
- [`mknod`](mknod.md): Create a device entry or named pipe
- [`mktemp`](mktemp.md): Create a private temporary file or directory
- [`mv`](mv.md): Rename files or move them between directories
- [`nice`](nice.md): Read niceness or adjust it for a new command
- [`nl`](nl.md): Number selected lines by page section
- [`nohup`](nohup.md): Start a command that ignores hangups
- [`nproc`](nproc.md): Count processors available to a command
- [`numfmt`](numfmt.md): Convert numbers between scaled units
- [`od`](od.md): Display bytes as numbers or characters
- [`paste`](paste.md): Combine records from parallel inputs
- [`pathchk`](pathchk.md): Check path names and portability
- [`pinky`](pinky.md): Display login and account details
- [`pr`](pr.md): Arrange text in pages or columns
- [`printenv`](printenv.md): Print environment values in operand order
- [`printf`](printf.md): Format arguments as text and numbers
- [`ptx`](ptx.md): Display a sorted index of words in context
- [`pwd`](pwd.md): Print the current directory as an absolute path
- [`readlink`](readlink.md): Read symbolic link text or resolve a path
- [`realpath`](realpath.md): Resolve absolute paths or express them relative to a directory
- [`rm`](rm.md): Remove file names and directory trees
- [`rmdir`](rmdir.md): Remove empty directories
- [`runcon`](runcon.md): Run a command in another SELinux security context
- [`seq`](seq.md): Print an arithmetic sequence
- [`sha1sum`](sha1sum.md): Compute or verify SHA-1 file digests
- [`sha224sum`](sha224sum.md): Compute or verify SHA-224 file digests
- [`sha256sum`](sha256sum.md): Compute or verify SHA-256 file digests
- [`sha384sum`](sha384sum.md): Compute or verify SHA-384 file digests
- [`sha512sum`](sha512sum.md): Compute or verify SHA-512 file digests
- [`shred`](shred.md): Overwrite files in place
- [`shuf`](shuf.md): Sample records in random order
- [`sleep`](sleep.md): Pause for the sum of several durations
- [`sort`](sort.md): Order, merge or check records by key
- [`split`](split.md): Divide a stream into named pieces
- [`stat`](stat.md): Show file metadata or filesystem statistics
- [`stdbuf`](stdbuf.md): Run a command with other buffers for its standard streams
- [`stty`](stty.md): Inspect or change terminal settings
- [`sum`](sum.md): Compute legacy checksums
- [`sync`](sync.md): Flush pending writes to storage
- [`tac`](tac.md): Reverse records within each file
- [`tail`](tail.md): Read the end of a file and follow new data
- [`tee`](tee.md): Copy standard input to files and standard output
- [`test`](test.md): Evaluate a condition and return its truth status
- [`timeout`](timeout.md): Limit how long a command runs
- [`touch`](touch.md): Set access and modification times
- [`tr`](tr.md): Translate, delete or squeeze input bytes
- [`true`](true.md): Return a successful exit status
- [`truncate`](truncate.md): Shrink or extend files to a specified length
- [`tsort`](tsort.md): Order items by their dependencies
- [`tty`](tty.md): Identify the terminal on standard input
- [`uname`](uname.md): Show kernel and machine information
- [`unexpand`](unexpand.md): Replace runs of blanks with tabs
- [`uniq`](uniq.md): Collapse or select adjacent equal records
- [`unlink`](unlink.md): Remove a single file name
- [`users`](users.md): List login names
- [`vdir`](vdir.md): List directory entries with permissions and sizes
- [`wc`](wc.md): Count lines, words, characters and bytes
- [`who`](who.md): List active sessions and system events
- [`whoami`](whoami.md): Print the effective account name
- [`yes`](yes.md): Repeat a line until the output closes

### GNU Grep

- [`egrep`](egrep.md): Search records with extended regular expressions
- [`fgrep`](fgrep.md): Search records for literal strings
- [`grep`](grep.md): Search records for matching patterns

### GNU sed

- [`sed`](sed.md): Edit a stream with addressed commands

### GNU Awk

- [`awk`](awk.md): Process records with the Wonderland awk interpreter
- [`gawk`](gawk.md): Apply pattern and action rules to input fields

### GNU Findutils

- [`find`](find.md): Walk directory trees and act on matching entries
- [`locate`](locate.md): Find indexed names by substring, shell pattern, or regular expression
- [`updatedb`](updatedb.md): Write the database of path names that locate reads
- [`xargs`](xargs.md): Run a command with batches of input arguments

### ripgrep

Searches a tree of source.

- [`rg`](rg.md): Look for text in a tree of files

### fd

Finds files by name.

- [`fd`](fd.md): Find files by name
- [`fdfind`](fd.md): Find files by name

### GNU Diffutils

- [`cmp`](cmp.md): Locate byte differences between two streams
- [`diff`](diff.md): Compare files or directory trees line by line
- [`diff3`](diff3.md): Compare three versions of a file
- [`sdiff`](sdiff.md): Display two files in parallel and optionally merge their changes

### GNU patch

- [`patch`](patch.md): Apply text changes to files

### GNU bc

Arbitrary-precision calculators.

- [`bc`](bc.md): Evaluate decimal calculator statements
- [`dc`](dc.md): Calculate with a stack and registers

### GNU M4

Macro processor.

- [`m4`](m4.md): Expand macros in a stream of text

### GNU which

- [`which`](which.md): Find executable files along the search path

### GNU Time

- [`time`](time.md): Measure elapsed time and resource use

### file

- [`file`](file.md): Say what a file holds

### jq

Reading, filtering, and changing JSON.

- [`jq`](jq.md): Filter, change, and format JSON

### tree

- [`tree`](tree.md): Draw a directory hierarchy with entry counts

### ncdu

What fills the disk.

- [`ncdu`](ncdu.md): See what fills the disk, and delete it

### pv

Pipe progress.

- [`pv`](pv.md): Copy input to standard output and show progress on the terminal

### moreutils

- [`ts`](ts.md): Prefix each input line with a timestamp

### dos2unix

- [`dos2unix`](dos2unix.md): Convert CRLF endings to newlines
- [`mac2unix`](dos2unix.md): Convert CRLF endings to newlines
- [`unix2dos`](unix2dos.md): Convert newlines to CRLF endings
- [`unix2mac`](unix2dos.md): Convert newlines to CRLF endings

## Archives and compression

[GNU tar](#gnu-tar) · [GNU Gzip](#gnu-gzip) · [bzip2](#bzip2) · [XZ Utils](#xz-utils) · [Zstandard](#zstandard) · [Zip](#zip) · [UnZip](#unzip) · [GNU cpio](#gnu-cpio) · [lzop](#lzop) · [GNU Sharutils](#gnu-sharutils)

### GNU tar

- [`tar`](tar.md): Create, edit, compare, list, or extract archives

### GNU Gzip

- [`gunzip`](gunzip.md): Expand gzip members and Unix compress files
- [`gzexe`](gzexe.md): Compress executables in place
- [`gzip`](gzip.md): Compress files or expand compressed data
- [`uncompress`](uncompress.md): Decode Unix compress and gzip data
- [`zcat`](zcat.md): Write decompressed files to standard output
- [`zcmp`](zcmp.md): Compare compressed files byte by byte
- [`zdiff`](zdiff.md): Show line differences between compressed files
- [`zegrep`](zegrep.md): Search compressed text with extended regular expressions
- [`zfgrep`](zfgrep.md): Find literal strings in plain or compressed files
- [`zforce`](zforce.md): Restore missing gzip suffixes
- [`zgrep`](zgrep.md): Search plain or compressed files for matching lines
- [`zless`](zless.md): Browse compressed text with less
- [`zmore`](zmore.md): Page compressed or plain text with more
- [`znew`](znew.md): Convert compress files to gzip

### bzip2

- [`bunzip2`](bunzip2.md): Restore files from bzip2 streams
- [`bzcat`](bzcat.md): Write decompressed bzip2 data to standard output
- [`bzcmp`](bzcmp.md): Compare the bytes of bzip2 files
- [`bzdiff`](bzdiff.md): Show line differences between bzip2 files
- [`bzegrep`](bzegrep.md): Search bzip2 or plain files with extended regular expressions
- [`bzfgrep`](bzfgrep.md): Search bzip2 or plain files for fixed strings
- [`bzgrep`](bzgrep.md): Search bzip2 or plain files for matching lines
- [`bzip2`](bzip2.md): Compress files or restore bzip2 streams
- [`bzip2recover`](bzip2recover.md): Save the blocks of a damaged bzip2 file
- [`bzless`](bzless.md): Page bzip2 compressed or plain text with less
- [`bzmore`](bzmore.md): Page bzip2 compressed or plain text with more

### XZ Utils

- [`lzcat`](lzcat.md): Stream decoded legacy LZMA data to standard output
- [`lzcmp`](lzcmp.md): Compare the bytes of compressed files
- [`lzdiff`](lzdiff.md): Show line differences between compressed files
- [`lzegrep`](lzegrep.md): Search compressed or plain files with extended regular expressions
- [`lzfgrep`](lzfgrep.md): Search compressed or plain files for fixed strings
- [`lzgrep`](lzgrep.md): Search compressed or plain files for matching lines
- [`lzless`](lzless.md): Browse xz or lzma compressed text with less
- [`lzma`](lzma.md): Compress files in the legacy LZMA format
- [`lzmadec`](lzmadec.md): Expand `.lzma` files to standard output
- [`lzmainfo`](lzmainfo.md): Show the settings stored in `.lzma` files
- [`lzmore`](lzmore.md): Page compressed or plain text with more
- [`unlzma`](unlzma.md): Unpack legacy LZMA files
- [`unxz`](unxz.md): Unpack XZ or LZMA files
- [`xz`](xz.md): Compress files or inspect XZ streams
- [`xzcat`](xzcat.md): Write the contents of XZ or LZMA files to standard output
- [`xzcmp`](xzcmp.md): Compare the bytes of compressed files
- [`xzdec`](xzdec.md): Expand `.xz` files to standard output
- [`xzdiff`](xzdiff.md): Show line differences between compressed files
- [`xzegrep`](xzegrep.md): Search compressed or plain files with extended regular expressions
- [`xzfgrep`](xzfgrep.md): Search compressed or plain files for fixed strings
- [`xzgrep`](xzgrep.md): Search compressed or plain files for matching lines
- [`xzless`](xzless.md): Browse xz or lzma compressed text with less
- [`xzmore`](xzmore.md): Page compressed or plain text with more

### Zstandard

- [`unzstd`](unzstd.md): Restore files compressed with Zstandard
- [`zstd`](zstd.md): Compress or restore Zstandard files
- [`zstdcat`](zstdcat.md): Decode Zstandard files to standard output
- [`zstdgrep`](zstdgrep.md): Search the decoded contents of Zstandard files
- [`zstdless`](zstdless.md): Page Zstandard streams through less
- [`zstdmt`](zstdmt.md): Compress with Zstandard on every core

### Zip

- [`zip`](zip.md): Create, change, or repair a ZIP archive
- [`zipnote`](zipnote.md): Read or change ZIP comments and member names
- [`zipsplit`](zipsplit.md): Partition a ZIP archive into independent archives

### UnZip

- [`funzip`](funzip.md): Write the first member of a ZIP archive to standard output
- [`unzip`](unzip.md): List, test, or extract the members of a ZIP archive
- [`zipinfo`](zipinfo.md): List names and attributes in a ZIP archive

### GNU cpio

- [`cpio`](cpio.md): Copy files into an archive, out of one, or to another directory

### lzop

- [`lzop`](lzop.md): Compress files quickly or restore lzop files

### GNU Sharutils

Shell archives and uuencoding.

- [`shar`](shar.md): Write files as a shell script that makes them again
- [`unshar`](unshar.md): Unpack shell archives, such as those in mail
- [`uudecode`](uudecode.md): Recover an attachment from printable mail text
- [`uuencode`](uuencode.md): Wrap a binary file in printable mail text

## Shell, editors, pagers, and manuals

[psh](#psh) · [GNU Bash](#gnu-bash) · [dash](#dash) · [tmux](#tmux) · [GNU screen](#gnu-screen) · [Vim](#vim) · [GNU nano](#gnu-nano) · [GNU ed](#gnu-ed) · [hexedit](#hexedit) · [dialog](#dialog) · [newt](#newt) · [GNU less](#gnu-less) · [man-db](#man-db) · [GNU groff](#gnu-groff) · [GNU Texinfo](#gnu-texinfo)

### psh

Wonderland's own POSIX shell, with no counterpart package.

- [`psh`](psh.md): Run shell commands from a script, a string, or a terminal

### GNU Bash

- [`bash`](bash.md): Run shell commands in the language of bash

### dash

The small shell for scripts, `/bin/sh` on Debian.

- [`dash`](dash.md): Run the shell scripts of a system

### tmux

Sessions and split windows that outlast a connection.

- [`tmux`](tmux.md): Keep programs running in sessions that a terminal can leave and come back to

### GNU screen

Windows that outlast a connection.

- [`screen`](screen.md): Run programs in windows that stay when the terminal goes away

### Vim

- [`ex`](ex.md): Edit text with line commands
- [`vi`](vi.md): Edit text on a terminal screen
- [`view`](view.md): Open a file in the editor for reading
- [`vimdiff`](vimdiff.md): Show where files differ, side by side, and edit them
- [`xxd`](xxd.md): Write a hex dump or reconstruct bytes from one

### GNU nano

- [`nano`](nano.md): Edit files in a terminal
- [`rnano`](rnano.md): Edit only the files named at startup

### GNU ed

- [`ed`](ed.md): Edit a file with numbered line commands
- [`red`](red.md): Edit lines in restricted mode

### hexedit

- [`hexedit`](hexedit.md): Edit bytes in a file or a device

### dialog

Boxes for shell scripts.

- [`dialog`](dialog.md): Ask questions in boxes on the terminal, from a shell script

### newt

Simpler boxes for shell scripts.

- [`whiptail`](whiptail.md): Ask questions in boxes on the terminal, from a shell script

### GNU less

- [`less`](less.md): Page through text and follow growing files
- [`lessecho`](lessecho.md): Escape metacharacters for less
- [`lesskey`](lesskey.md): Choose the keys and variables of less

### man-db

Manual pages, their index, and their search.

- [`accessdb`](accessdb.md): Show the entries of a manual page index
- [`apropos`](apropos.md): Search the names and summaries of manual pages
- [`catman`](catman.md): Format manual pages ahead of time
- [`lexgrog`](lexgrog.md): Show the names and summary in a manual page
- [`man`](man.md): Read manual pages or search their summaries
- [`man-recode`](man-recode.md): Convert manual pages to another character set
- [`manconv`](manconv.md): Convert a manual page to another character set
- [`mandb`](mandb.md): Create or update the index of the manual pages
- [`manpath`](manpath.md): Show the search path for manual pages
- [`whatis`](whatis.md): Print the summaries of manual pages
- [`zsoelim`](zsoelim.md): Satisfy the include requests of a manual page

### GNU groff

Documents for paper, terminals, and the web.

- [`eqn`](eqn.md): Set equations for troff, or as MathML
- [`groff`](groff.md): Format documents for a printer, a terminal, or a browser
- [`gropdf`](gropdf.md): Turn the output of troff into a PDF
- [`grops`](grops.md): Turn the output of troff into PostScript
- [`grotty`](grotty.md): Print the output of troff on a terminal
- [`neqn`](neqn.md): Set equations for a terminal
- [`nroff`](nroff.md): Format documents for a terminal
- [`pic`](pic.md): Draw pictures for troff or TeX
- [`post-grohtml`](post-grohtml.md): Turn the output of troff into a page of the web
- [`preconv`](preconv.md): Make documents in any character set ready for troff
- [`soelim`](soelim.md): Put the files that a document names into it
- [`tbl`](tbl.md): Lay out tables for troff
- [`troff`](troff.md): Format documents for the driver of a device

### GNU Texinfo

- [`info`](info.md): Read manuals in the Info format

## Processes, users, and the running system

[util-linux](#util-linux) · [ncal](#ncal) · [procps](#procps) · [htop](#htop) · [psmisc](#psmisc) · [lsof](#lsof) · [strace](#strace) · [sysstat](#sysstat) · [shadow-utils](#shadow-utils) · [adduser](#adduser) · [sudo](#sudo) · [Linux-PAM](#linux-pam) · [Google Authenticator](#google-authenticator) · [cron](#cron) · [cronie](#cronie) · [anacron](#anacron) · [at](#at) · [logrotate](#logrotate) · [sysvinit](#sysvinit) · [systemd](#systemd) · [init-system-helpers](#init-system-helpers) · [lsb-release](#lsb-release) · [GNU Accounting Utilities](#gnu-accounting-utilities) · [sysklogd](#sysklogd) · [dpkg](#dpkg) · [debianutils](#debianutils) · [watchdog](#watchdog) · [adjtimex](#adjtimex) · [GNU C Library](#gnu-c-library) · [GNU gettext](#gnu-gettext)

### util-linux

Disks, mounts, logins, namespaces, scheduling, and more.

- [`addpart`](addpart.md): Tell the kernel about a new partition
- [`agetty`](agetty.md): Ask for a login name on a terminal line
- [`bits`](bits.md): Combine bit lists and masks
- [`blkdiscard`](blkdiscard.md): Discard a block device's sectors
- [`blkid`](blkid.md): Identify file systems on block devices and in image files
- [`blockdev`](blockdev.md): Ask the kernel about block devices, and change their settings
- [`cfdisk`](cfdisk.md): Inspect disk layouts and edit partition tables in images
- [`chcpu`](chcpu.md): Change the state of CPUs
- [`chmem`](chmem.md): Set memory online or offline
- [`choom`](choom.md): Show or change a process's out-of-memory adjustment
- [`chrt`](chrt.md): Run a command with a scheduling policy, or show or change that of a process
- [`col`](col.md): Reorder lines after reverse cursor motion
- [`colcrt`](colcrt.md): Show underlines and half-line motion on a terminal
- [`colrm`](colrm.md): Remove a range of text columns
- [`column`](column.md): Arrange lines in columns, or line up their fields as a table
- [`coresched`](coresched.md): Show or change the core scheduling cookie of tasks
- [`ctrlaltdel`](ctrlaltdel.md): Show or set what Ctrl-Alt-Del does
- [`delpart`](delpart.md): Tell the kernel to forget a partition
- [`dmesg`](dmesg.md): Read kernel messages or change console logging
- [`enosys`](enosys.md): Run a program for which chosen system calls fail
- [`exch`](exch.md): Swap two files' names in one step
- [`fadvise`](fadvise.md): Advise the kernel about file access
- [`fallocate`](fallocate.md): Reserve file space or discard data in a range
- [`fdisk`](fdisk.md): Show or edit the partition table of a disk
- [`fincore`](fincore.md): Report how much of each file is in memory
- [`findfs`](findfs.md): Locate a filesystem by label or UUID
- [`findmnt`](findmnt.md): Query the mount tree
- [`flock`](flock.md): Run a command while holding a file lock
- [`fsck`](fsck.md): Check file systems, each with the program for its type
- [`fsck.minix`](fsck.minix.md): Check and repair a MINIX image
- [`fsfreeze`](fsfreeze.md): Suspend or resume writes to a mounted filesystem
- [`fstrim`](fstrim.md): Discard a mounted filesystem's unused blocks
- [`getino`](getino.md): Print the inode number of a process's pidfd or namespace
- [`getopt`](getopt.md): Arrange command options for a shell script
- [`getty`](getty.md): Ask for a login name on a terminal line
- [`hardlink`](hardlink.md): Share storage between identical regular files
- [`hd`](hd.md): Display hexadecimal bytes alongside printable text
- [`hexdump`](hexdump.md): Inspect input as bytes or formatted words
- [`hwclock`](hwclock.md): Read and set the hardware clock
- [`i386`](setarch.md): Run a program with another execution domain or personality flags
- [`ionice`](ionice.md): Read or assign I/O priority
- [`ipcmk`](ipcmk.md): Make objects that processes use to communicate
- [`ipcrm`](ipcrm.md): Remove objects that processes use to communicate
- [`ipcs`](ipcs.md): List the System V objects that processes use to communicate
- [`irqtop`](irqtop.md): Watch how often each interrupt comes
- [`isosize`](isosize.md): Measure an ISO 9660 volume
- [`lastb`](lastb.md): List failed logins
- [`linux32`](setarch.md): Run a program with another execution domain or personality flags
- [`linux64`](setarch.md): Run a program with another execution domain or personality flags
- [`logger`](logger.md): Send messages to the system log, a log server, or the journal
- [`login`](login.md): Start a session
- [`look`](look.md): Find dictionary entries by prefix
- [`losetup`](losetup.md): Set up and control loop devices
- [`lsblk`](lsblk.md): List block devices
- [`lsclocks`](lsclocks.md): List the clocks of the system
- [`lscpu`](lscpu.md): Show the processors and how they are arranged
- [`lsfd`](lsfd.md): List the files that processes have open or mapped
- [`lsipc`](lsipc.md): List IPC objects and the limits on them
- [`lsirq`](lsirq.md): List how often each interrupt came
- [`lslocks`](lslocks.md): List the locks that processes have on files
- [`lslogins`](lslogins.md): List accounts and login activity
- [`lsmem`](lsmem.md): List the ranges of memory blocks and whether each is online
- [`lsns`](lsns.md): List namespaces
- [`mcookie`](mcookie.md): Generate a random X authority cookie
- [`mesg`](mesg.md): Control messages to a terminal
- [`mkfs`](mkfs.md): Make a file system, with the program for its type
- [`mkfs.minix`](mkfs.minix.md): Format a MINIX image
- [`mkswap`](mkswap.md): Set up a swap area on a file or a disk
- [`more`](more.md): Read text one screen at a time
- [`mount`](mount.md): List or attach filesystems
- [`mountpoint`](mountpoint.md): Test a mount boundary
- [`namei`](namei.md): Trace a pathname through directories and symbolic links
- [`newgrp`](newgrp.md): Start a shell with the selected group. A dash requests a login environment
- [`nologin`](nologin.md): Refuse a login
- [`nsenter`](nsenter.md): Run a program in the namespaces of another process
- [`partx`](partx.md): List a partition table, or tell the kernel about its partitions
- [`pipesz`](pipesz.md): Set or report pipe buffer sizes
- [`prlimit`](prlimit.md): Read or change resource limits
- [`readprofile`](readprofile.md): Read the kernel's profiling information
- [`rename`](rename.md): Substitute text in file names or link targets
- [`renice`](renice.md): Change niceness for existing processes
- [`resizepart`](resizepart.md): Tell the kernel a partition's new length
- [`rev`](rev.md): Reverse the characters of each input line
- [`rtcwake`](rtcwake.md): Sleep until a real-time clock's alarm wakes the system
- [`runuser`](runuser.md): Run a shell or a command as another user without a password
- [`script`](script.md): Record a terminal session
- [`scriptlive`](scriptlive.md): Execute recorded terminal input
- [`scriptreplay`](scriptreplay.md): Play a terminal recording using its timing log
- [`setarch`](setarch.md): Run a program with another execution domain or personality flags
- [`setpgid`](setpgid.md): Run a command in a new process group
- [`setpriv`](setpriv.md): Run a program with other privileges
- [`setsid`](setsid.md): Launch a command in a new session
- [`setterm`](setterm.md): Change terminal settings
- [`sfdisk`](sfdisk.md): Change partition tables from scripts
- [`sg`](sg.md): Run a command under a selected group through newgrp
- [`su`](su.md): Run a shell or a command as another user
- [`sulogin`](sulogin.md): Ask for the root password before a maintenance shell
- [`swaplabel`](swaplabel.md): Show or change the label and UUID of a swap area
- [`swapoff`](swapoff.md): Stop swapping to devices and files
- [`swapon`](swapon.md): Start swapping to devices and files, or list the areas in use
- [`switch_root`](switch_root.md): Transfer control to a mounted root
- [`taskset`](taskset.md): Inspect or set CPU affinity
- [`uclampset`](uclampset.md): Show or change the utilization clamps of tasks
- [`ul`](ul.md): Render overstruck text for a terminal
- [`umount`](umount.md): Detach mounted filesystems
- [`uname26`](setarch.md): Run a program with another execution domain or personality flags
- [`unshare`](unshare.md): Run a program in new namespaces
- [`utmpdump`](utmpdump.md): Convert binary login records to and from text
- [`uuidgen`](uuidgen.md): Generate UUIDs in canonical text form
- [`uuidparse`](uuidparse.md): Inspect UUID variants, generation methods, and timestamps
- [`waitpid`](waitpid.md): Wait for arbitrary processes to exit
- [`wall`](wall.md): Broadcast a notice to login terminals
- [`wdctl`](wdctl.md): Show the status of a hardware watchdog
- [`whereis`](whereis.md): Locate commands, manuals, and sources
- [`wipefs`](wipefs.md): List or erase the signatures on a device
- [`write`](write.md): Send input to a logged-in user
- [`x86_64`](setarch.md): Run a program with another execution domain or personality flags

### ncal

The calendar.

- [`cal`](cal.md): Print the calendar of a month or a year

### procps

Processes and memory.

- [`free`](free.md): Report memory and swap use
- [`hugetop`](hugetop.md): Show the huge pages of the system and of each process
- [`kill`](kill.md): Send a signal by process ID or list signals
- [`pgrep`](pgrep.md): List process IDs matching a name or other criteria
- [`pidwait`](pidwait.md): Wait for processes selected by name or ID
- [`pkill`](pkill.md): Signal processes selected by name and attributes
- [`pmap`](pmap.md): List the memory mappings of processes
- [`ps`](ps.md): Show a snapshot of processes and threads
- [`pwdx`](pwdx.md): Show the working directories of running processes
- [`skill`](skill.md): Send a signal to chosen processes
- [`slabtop`](slabtop.md): Monitor kernel object caches
- [`snice`](snice.md): Change the priority of chosen processes
- [`sysctl`](sysctl.md): Read or change kernel parameters
- [`tload`](tload.md): Plot load averages
- [`top`](top.md): Watch what processes use, and act on them
- [`uptime`](uptime.md): Show running time and system load
- [`vmstat`](vmstat.md): Sample memory, process, disk, and CPU activity
- [`w`](w.md): Show system load and terminal activity
- [`watch`](watch.md): Refresh a terminal with successive command results

### htop

- [`htop`](htop.md): Watch and manage processes on one screen

### psmisc

- [`fuser`](fuser.md): Find processes using a file or socket
- [`killall`](killall.md): Signal processes by program name
- [`peekfd`](peekfd.md): Show what a running process reads and writes
- [`prtstat`](prtstat.md): Show the statistics of a process
- [`pslog`](pslog.md): List open log paths
- [`pstree`](pstree.md): Display process families as a tree

### lsof

- [`lsof`](lsof.md): List open files and sockets by process

### strace

The system calls of a program.

- [`strace`](strace.md): Show the system calls and the signals of a program

### sysstat

Performance history.

- [`iostat`](iostat.md): Sample processor and device activity
- [`mpstat`](mpstat.md): Report what each processor did
- [`pidstat`](pidstat.md): Report what each process or thread did
- [`sa1`](sa1.md): Collect the daily activity log
- [`sa2`](sa2.md): Write a daily activity report, and tidy up old files
- [`sadc`](sadc.md): Append binary activity samples
- [`sadf`](sadf.md): Export recorded system activity
- [`sar`](sar.md): Display current or recorded system activity

### shadow-utils

Accounts, groups, and passwords.

- [`chage`](chage.md): Display or set account aging dates
- [`chfn`](chfn.md): Change the public profile fields
- [`chgpasswd`](chgpasswd.md): Set group passwords in one batch
- [`chpasswd`](chpasswd.md): Read login:password pairs from standard input and commit them together
- [`chsh`](chsh.md): Select a login shell
- [`expiry`](expiry.md): Check the caller’s password age
- [`faillog`](faillog.md): Inspect or change failed login records
- [`getsubids`](getsubids.md): List a user's subordinate ID ranges
- [`gpasswd`](gpasswd.md): Maintain group access and protected group records
- [`groupadd`](groupadd.md): Allocate a group
- [`groupdel`](groupdel.md): Remove a group without primary users
- [`groupmems`](groupmems.md): Manage a group membership list
- [`groupmod`](groupmod.md): Rename a group or change its numeric ID
- [`grpck`](grpck.md): Check group files, repair them, or sort them by ID
- [`grpconv`](grpconv.md): Move password fields into gshadow
- [`grpunconv`](grpunconv.md): Restore password fields to group
- [`lastlog`](lastlog.md): Report the most recent login per account
- [`logoutd`](logoutd.md): Log off those who may not be here at this time
- [`newgidmap`](newgidmap.md): Set the group ID map of a user namespace
- [`newuidmap`](newuidmap.md): Set the user ID map of a user namespace
- [`newusers`](newusers.md): Create or update accounts in a batch
- [`passwd`](passwd.md): Change a password or inspect its status
- [`pwck`](pwck.md): Check password files, repair them, or sort them by ID
- [`pwconv`](pwconv.md): Move password fields into shadow
- [`pwunconv`](pwunconv.md): Restore password fields to passwd
- [`useradd`](useradd.md): Create an account, or show or change the defaults for new ones
- [`userdel`](userdel.md): Remove an account and its memberships
- [`usermod`](usermod.md): Change an account
- [`vigr`](vigr.md): Edit the group database under the password lock
- [`vipw`](vipw.md): Edit the password database under the password lock

### adduser

- [`addgroup`](addgroup.md): Create a group
- [`adduser`](adduser.md): Create a local user or group, or enroll an existing user
- [`delgroup`](delgroup.md): Remove a group
- [`deluser`](deluser.md): Remove a user, or take one out of a group

### sudo

- [`sudo`](sudo.md): Run a command as another user
- [`sudoedit`](sudoedit.md): Edit files as another user
- [`sudoreplay`](sudoreplay.md): Play or list the sessions that sudo logged
- [`visudo`](visudo.md): Edit the sudo policy safely

### Linux-PAM

- [`faillock`](faillock.md): Show failed logins, and end the locks that they lead to

### Google Authenticator

A second factor for logins.

- [`google-authenticator`](google-authenticator.md): Make a secret for one-time codes, and show it to the app on a phone

### cron

- [`cron`](cron.md): Run scheduled commands
- [`crontab`](crontab.md): Install or edit a personal schedule

### cronie

- [`crond`](crond.md): Run scheduled commands
- [`cronnext`](cronnext.md): Find scheduled job times

### anacron

- [`anacron`](anacron.md): Run overdue periodic jobs

### at

Jobs that run once.

- [`at`](at.md): Run commands once, at a later time
- [`atd`](atd.md): Run the jobs of at and batch when they are due
- [`atq`](atq.md): List the jobs that wait for their time
- [`atrm`](atrm.md): Remove jobs that wait for their time
- [`batch`](batch.md): Run commands when the system has little to do

### logrotate

- [`logrotate`](logrotate.md): Rotate, compress, and mail logs

### sysvinit

- [`halt`](halt.md): Stop the system with power on
- [`killall5`](killall5.md): Signal processes outside this session
- [`pidof`](pidof.md): Look up process IDs by program name
- [`poweroff`](poweroff.md): Turn off the system
- [`reboot`](reboot.md): Restart the system
- [`runlevel`](runlevel.md): Report the last run level change
- [`shutdown`](shutdown.md): Announce and schedule a system transition
- [`telinit`](telinit.md): Ask init for another run level

### systemd

Services, logs, the clock, and names.

- [`hostnamectl`](hostnamectl.md): Show and set the name of the machine
- [`journalctl`](journalctl.md): Show the logs of the system in the order in which they were written
- [`localectl`](localectl.md): Show and set the locale and the keyboard that sessions begin with
- [`systemctl`](systemctl.md): Show and control services
- [`timedatectl`](timedatectl.md): Show and set the clock, the time zone, and network time

### init-system-helpers

- [`service`](service.md): Control a service with the older words

### lsb-release

- [`lsb_release`](lsb_release.md): Show which system this is

### GNU Accounting Utilities

Login and process accounting.

- [`ac`](ac.md): Total the time users were logged in
- [`accton`](accton.md): Turn process accounting on or off
- [`dump-acct`](dump-acct.md): Print process accounting records field by field
- [`dump-utmp`](dump-utmp.md): Print login records
- [`lastcomm`](lastcomm.md): List recently run commands from the accounting file
- [`sa`](sa.md): Summarize process accounting by command or user

### sysklogd

Kernel log.

- [`klogd`](klogd.md): Forward kernel messages

### dpkg

- [`start-stop-daemon`](start-stop-daemon.md): Start, stop, or look for the processes of a service

### debianutils

- [`run-parts`](run-parts.md): Run executable files from a directory

### watchdog

- [`watchdog`](watchdog.md): Restart the machine when it is no longer healthy

### adjtimex

- [`adjtimex`](adjtimex.md): Show, set, or estimate the rate of the system clock

### GNU C Library

Locales, time zones, and system queries.

- [`getconf`](getconf.md): Read system and path configuration values
- [`getent`](getent.md): Print entries from account and network databases
- [`iconv`](iconv.md): Convert text between character encodings
- [`ldd`](ldd.md): Resolve shared library names without running a program
- [`locale`](locale.md): Show the settings of the locale and the values of its categories
- [`localedef`](localedef.md): Compile a locale, or change the archive of locales
- [`tzselect`](tzselect.md): Choose a time zone for the TZ variable
- [`zdump`](zdump.md): Display local times and zone changes
- [`zic`](zic.md): Compile civil time rules into zone files

### GNU gettext

- [`envsubst`](envsubst.md): Fill in environment variables in text
- [`gettext`](gettext.md): Translate a message for a shell script
- [`ngettext`](ngettext.md): Translate a message that depends on a number

## Networking

[curl](#curl) · [GNU Wget](#gnu-wget) · [nginx](#nginx) · [Certbot](#certbot) · [OpenSSH](#openssh) · [GnuPG](#gnupg) · [OpenSSL](#openssl) · [rsync](#rsync) · [nftables](#nftables) · [iproute2](#iproute2) · [ethtool](#ethtool) · [net-tools](#net-tools) · [iputils](#iputils) · [traceroute](#traceroute) · [tcpdump](#tcpdump) · [wtmpdb](#wtmpdb) · [GNU Inetutils](#gnu-inetutils) · [BIND 9](#bind-9) · [whois](#whois) · [OpenBSD netcat](#openbsd-netcat) · [socat](#socat) · [tftp-hpa](#tftp-hpa) · [hostname](#hostname) · [ifupdown](#ifupdown) · [ipcalc-ng](#ipcalc-ng) · [NTPsec](#ntpsec) · [rdate](#rdate) · [Sendmail](#sendmail) · [bsd-mailx](#bsd-mailx)

### curl

- [`curl`](curl.md): Transfer data to or from a URL

### GNU Wget

- [`wget`](wget.md): Retrieve files over HTTP, HTTPS, FTP, and FTPS

### nginx

- [`teapot`](teapot.md): Web server compatible with nginx: serve files over HTTP, and give requests to other servers

### Certbot

- [`waxseal`](waxseal.md): Get, renew, and revoke certificates for web sites, compatible with Certbot

### OpenSSH

`sshd` serves connections on Linux, FreeBSD, and Breenix.

- [`scp`](scp.md): Copy files between computers
- [`sftp`](sftp.md): Copy and manage files on another computer
- [`sftp-server`](sftp-server.md): Serve files over SFTP
- [`ssh`](ssh.md): Log in on another computer, and run commands there
- [`ssh-add`](ssh-add.md): Give private keys to the agent, and list or remove those that it has
- [`ssh-agent`](ssh-agent.md): Keep private keys in memory, and sign with them for ssh
- [`ssh-copy-id`](ssh-copy-id.md): Let your keys log in to an account on another computer
- [`ssh-keygen`](ssh-keygen.md): Make, show, change, convert, and certify keys for SSH, and sign files
- [`ssh-keyscan`](ssh-keyscan.md): Ask SSH servers for their host keys
- [`sshd`](sshd.md): Serve SSH logins, commands, file transfers, and forwarding

### GnuPG

Keys, encryption, signatures, and the agent that remembers passphrases.

- [`gpg`](gpg.md): Encrypt, sign, and check files with OpenPGP keys
- [`gpg-agent`](gpg-agent.md): Keep private keys for gpg and ssh, and remember their passphrases for a while
- [`gpg-connect-agent`](gpg-connect-agent.md): Send commands to the agent of gpg, and print its answers
- [`gpgconf`](gpgconf.md): Tell where gpg has its files, change its options, and start or end its agent
- [`gpgv`](gpgv.md): Check OpenPGP signatures with a keyring of trusted keys
- [`pinentry`](pinentry.md): Ask for a passphrase on a terminal for another program

### OpenSSL

Keys, certificates, digests, and tests of TLS.

- [`openssl`](openssl.md): Make, show, and check keys and certificates, and try servers with TLS

### rsync

- [`rsync`](rsync.md): Make files the same in two places, and send only what differs
- [`rsync-ssl`](rsync-ssl.md): Copy files to and from an rsync daemon behind TLS

### nftables

The rules of the firewall.

- [`nft`](nft.md): Set, show, and change the rules of the firewall

### iproute2

- [`ip`](ip.md): Show, watch, and change addresses, links, routes, neighbours, rules, next hops, tunnels, and network namespaces
- [`ss`](ss.md): Show sockets

### ethtool

- [`ethtool`](ethtool.md): Show how a network port runs, or set it

### net-tools

- [`arp`](arp.md): Show or change the table of IPv4 neighbors
- [`ifconfig`](ifconfig.md): Inspect or configure an interface
- [`ipmaddr`](ipmaddr.md): Show and change an interface's multicast addresses
- [`iptunnel`](iptunnel.md): Show and change IP tunnels
- [`nameif`](nameif.md): Name network interfaces after their hardware addresses
- [`netstat`](netstat.md): Show sockets, routes, interfaces, groups, and protocol counters
- [`route`](route.md): List the kernel's routes, or change one

### iputils

- [`arping`](arping.md): Send ARP requests to a neighbour
- [`clockdiff`](clockdiff.md): Measure clock offset with ICMP
- [`ping`](ping.md): Measure echo delivery and delay
- [`ping6`](ping6.md): Measure IPv6 echo delivery and delay
- [`tracepath`](tracepath.md): Find the path MTU and the hops to a host

### traceroute

- [`traceroute`](traceroute.md): Show the routers on the way to a host

### tcpdump

- [`tcpdump`](tcpdump.md): Show the packets of a network interface or of a file

### wtmpdb

- [`last`](last.md): List past sessions

### GNU Inetutils

`ftpd` serves only anonymous clients on macOS.

- [`ftp`](ftp.md): Transfer files over FTP
- [`ftpd`](ftpd.md): Serve FTP file transfers
- [`inetd`](inetd.md): Dispatch configured services on incoming socket activity
- [`syslogd`](syslogd.md): Write the messages of the system log where they belong
- [`telnet`](telnet.md): Open a network terminal
- [`telnetd`](telnetd.md): Conduct a remote terminal login

### BIND 9

DNS lookups.

- [`dig`](dig.md): Ask name servers, and show their replies
- [`host`](host.md): Ask name servers about a name or an address
- [`nslookup`](nslookup.md): Ask name servers, one name at a time or in a conversation

### whois

- [`mkpasswd`](mkpasswd.md): Print the hash of a password
- [`whois`](whois.md): Ask a registry about a domain, an address, or a handle

### OpenBSD netcat

- [`nc`](nc.md): Copy bytes over TCP, UDP, and Unix sockets

### socat

- [`socat`](socat.md): Relay bytes between two addresses

### tftp-hpa

- [`tftp`](tftp.md): Transfer files over TFTP
- [`tftpd`](tftpd.md): Serve files over TFTP

### hostname

- [`dnsdomainname`](dnsdomainname.md): Print the DNS domain
- [`domainname`](domainname.md): Read or set the NIS domain
- [`hostname`](hostname.md): Show or change the system node name
- [`nisdomainname`](nisdomainname.md): Read or set the NIS domain
- [`ypdomainname`](ypdomainname.md): Read or set the NIS domain

### ifupdown

- [`ifdown`](ifdown.md): Deconfigure network interfaces
- [`ifquery`](ifquery.md): Show the configuration of network interfaces
- [`ifup`](ifup.md): Configure network interfaces

### ipcalc-ng

- [`ipcalc`](ipcalc.md): Calculate the fields of an IPv4 or IPv6 network

### NTPsec

- [`ntpd`](ntpd.md): Keep the system clock right with NTP servers, and give the time to others

### rdate

- [`rdate`](rdate.md): Set the system clock from a network server

### Sendmail

- [`sendmail`](sendmail.md): Send a prepared message, run the mail server, or run and list the mail queue

### bsd-mailx

Reading and writing mail.

- [`mail`](mail.md): Send messages, and read the ones that came

## Binaries, file systems, and hardware

[GNU Binutils](#gnu-binutils) · [GNU Make](#gnu-make) · [e2fsprogs](#e2fsprogs) · [dosfstools](#dosfstools) · [GNU Parted](#gnu-parted) · [acl](#acl) · [attr](#attr) · [pciutils](#pciutils) · [usbutils](#usbutils) · [GNU ncurses](#gnu-ncurses) · [kbd](#kbd) · [vlock](#vlock) · [fbset](#fbset) · [beep](#beep) · [xterm](#xterm)

### GNU Binutils

Object files and archives.

- [`addr2line`](addr2line.md): Map an ELF address to a source location
- [`ar`](ar.md): Build, inspect, and extract static libraries
- [`c++filt`](c++filt.md): Decode C++ and Rust symbol names
- [`elfedit`](elfedit.md): Change ELF identification fields
- [`nm`](nm.md): List symbols in ELF objects
- [`objcopy`](objcopy.md): Copy ELF objects and transform sections or symbols
- [`objdump`](objdump.md): Display ELF headers, tables, instructions, and bytes
- [`ranlib`](ranlib.md): Refresh the symbol index of an archive
- [`readelf`](readelf.md): Inspect ELF files
- [`size`](size.md): Measure ELF section sizes
- [`strings`](strings.md): Print the printable runs of characters in files
- [`strip`](strip.md): Remove symbolic or debugging information from ELF files

### GNU Make

- [`make`](make.md): Bring files up to date by the rules of a makefile

### e2fsprogs

Making, tuning, checking, and repairing ext2, ext3, and ext4.

- [`badblocks`](badblocks.md): Find the blocks of a disk that do not keep their data
- [`chattr`](chattr.md): Change files' inode flags
- [`debugfs`](debugfs.md): Inspect and edit ext2, ext3, and ext4 images
- [`dumpe2fs`](dumpe2fs.md): Show the metadata and free ranges of ext2, ext3, and ext4
- [`e2freefrag`](e2freefrag.md): Measure the free block runs of ext2, ext3, or ext4
- [`e2fsck`](e2fsck.md): Check or repair an ext2, ext3, or ext4 file system
- [`e2image`](e2image.md): Save the metadata of an ext2, ext3, or ext4 volume, or clone its blocks in use
- [`e2label`](e2label.md): Read or replace the volume name of ext2, ext3, or ext4
- [`e2undo`](e2undo.md): Replay saved filesystem blocks in an image or on a device
- [`filefrag`](filefrag.md): Report how a file's blocks lie on disk
- [`fsck.ext2`](fsck.ext2.md): Check or repair an ext2, ext3, or ext4 file system
- [`fsck.ext3`](fsck.ext3.md): Check or repair an ext2, ext3, or ext4 file system
- [`fsck.ext4`](fsck.ext4.md): Check or repair an ext2, ext3, or ext4 file system
- [`logsave`](logsave.md): Copy command output to a timestamped log
- [`lsattr`](lsattr.md): List files' inode flags
- [`mke2fs`](mke2fs.md): Create an ext2, ext3, or ext4 file system
- [`mkfs.ext2`](mkfs.ext2.md): Create an ext2 file system
- [`mkfs.ext3`](mkfs.ext3.md): Create an ext3 file system
- [`mkfs.ext4`](mkfs.ext4.md): Create an ext4 file system
- [`mklost+found`](mklost+found.md): Prepare a recovery directory
- [`resize2fs`](resize2fs.md): Change the size of an ext2, ext3, or ext4 filesystem
- [`tune2fs`](tune2fs.md): Show or change the settings of ext2, ext3, or ext4

### dosfstools

FAT file systems.

- [`dosfsck`](dosfsck.md): Check and repair a FAT file system
- [`dosfslabel`](dosfslabel.md): Show or change the label or volume ID of a FAT file system
- [`fatlabel`](fatlabel.md): Show or change the label or volume ID of a FAT file system
- [`fsck.fat`](fsck.fat.md): Check and repair a FAT file system
- [`fsck.msdos`](fsck.msdos.md): Check and repair a FAT file system
- [`fsck.vfat`](fsck.vfat.md): Check and repair a FAT file system
- [`mkdosfs`](mkdosfs.md): Make a FAT file system
- [`mkfs.fat`](mkfs.fat.md): Make a FAT file system
- [`mkfs.msdos`](mkfs.msdos.md): Make a FAT file system
- [`mkfs.vfat`](mkfs.vfat.md): Make a FAT file system

### GNU Parted

- [`parted`](parted.md): Partition a disk or an image file
- [`partprobe`](partprobe.md): Refresh partition information

### acl

- [`chacl`](chacl.md): Change or list the access control lists of files
- [`getfacl`](getfacl.md): Show the access control lists of files
- [`setfacl`](setfacl.md): Change the access control lists of files

### attr

- [`attr`](attr.md): Manage extended attributes using short names
- [`getfattr`](getfattr.md): Inspect extended attributes on files and directories
- [`setfattr`](setfattr.md): Write, restore, or remove extended attributes

### pciutils

- [`lspci`](lspci.md): List PCI functions, their drivers, and their registers

### usbutils

- [`lsusb`](lsusb.md): List USB devices

### GNU ncurses

Terminal descriptions.

- [`captoinfo`](captoinfo.md): Translate termcap into terminfo
- [`clear`](clear.md): Erase the terminal display
- [`infocmp`](infocmp.md): Print or compare terminal descriptions
- [`infotocap`](infotocap.md): Translate terminfo into termcap
- [`reset`](reset.md): Restore a terminal that a program left unusable
- [`tabs`](tabs.md): Set hardware tab stops
- [`tic`](tic.md): Compile terminal descriptions
- [`toe`](toe.md): List the terminals that have a description
- [`tput`](tput.md): Query terminal features or emit control sequences
- [`tset`](tset.md): Select a terminal type and initialize the terminal

### kbd

Keyboard, fonts, and virtual consoles.

- [`chvt`](chvt.md): Switch the visible virtual terminal
- [`deallocvt`](deallocvt.md): Release an unused virtual terminal
- [`dumpkeys`](dumpkeys.md): Write the keyboard map of the text console
- [`fgconsole`](fgconsole.md): Print the foreground virtual terminal number
- [`getkeycodes`](getkeycodes.md): Print the table from scancodes to keycodes
- [`kbd_mode`](kbd_mode.md): Inspect or select how the console reports keys
- [`kbdinfo`](kbdinfo.md): Read or test the state of a virtual console
- [`kbdrate`](kbdrate.md): Report or set the keyboard's repeat rate and delay
- [`loadkeys`](loadkeys.md): Load a keyboard map for the text console
- [`loadunimap`](loadunimap.md): Load the console's Unicode map
- [`mapscrn`](mapscrn.md): Load the console's screen map
- [`openvt`](openvt.md): Start a program on a spare virtual terminal
- [`psfaddtable`](psfaddtable.md): Add a Unicode table to a console font
- [`psfgettable`](psfgettable.md): Write out a console font's Unicode table
- [`psfstriptable`](psfstriptable.md): Remove a console font's Unicode table
- [`psfxtable`](psfxtable.md): Add, read out, or remove a console font's Unicode table
- [`resizecons`](resizecons.md): Change the size of the text consoles
- [`setfont`](setfont.md): Load a bitmap font for the text console
- [`setkeycodes`](setkeycodes.md): Associate a keyboard scan code with a key code
- [`setleds`](setleds.md): Report or change the console's NumLock, CapsLock, and ScrollLock
- [`setvtrgb`](setvtrgb.md): Load the virtual consoles' 16 colors
- [`showconsolefont`](showconsolefont.md): Show the glyphs of the console's font
- [`showkey`](showkey.md): Display keyboard events or character codes
- [`unicode_start`](unicode_start.md): Put the console in UTF-8 mode
- [`unicode_stop`](unicode_stop.md): Take the console out of UTF-8 mode

### vlock

Console locking.

- [`vlock`](vlock.md): Lock a terminal

### fbset

- [`fbset`](fbset.md): Show and change the settings of a frame buffer device

### beep

- [`beep`](beep.md): Play tones on the speaker

### xterm

- [`resize`](resize.md): Query the terminal and print its dimensions for a shell

## Made for Breenix

[Wonderland](#wonderland)

### Wonderland

Commands of our own, with no counterpart package.

- [`bsh`](bsh.md): A shell whose language is JavaScript
- [`tones`](tones.md): Play notes on the sound device of Breenix

## Wonderland's own tools

- [`battery`](battery.md): Run an integration battery and compare it with its goldens
- [`fixtured`](fixtured.md): Serve canned network replies for tests
- [`pam_modules`](pam_modules.md): The modules that the rules in `/etc/pam.d` can name

## Files that the commands read

- [`adduser.conf`](adduser.conf.5.md): The settings of adduser, addgroup, deluser, and delgroup
- [`at.allow`](at.allow.5.md): Who may use at and batch
- [`deluser.conf`](deluser.conf.5.md): The settings of deluser and delgroup
- [`faillock.conf`](faillock.conf.5.md): How many failed logins lock an account, and for how long
- [`inetd.conf`](inetd.conf.5.md): Network service definitions
- [`interfaces`](interfaces.5.md): Network interfaces for ifup and ifdown
- [`limits.conf`](limits.conf.5.md): The limits of sessions, for each user
- [`magic`](magic.5.md): Pattern files for [file(1)](file.md)
- [`manpath`](manpath.5.md): Configuration of the manual page path
- [`namespace.conf`](namespace.conf.5.md): Which folders each user has for themselves
- [`pam.d`](pam.d.5.md): The rules for who gets in, and for what a session gets
- [`passwd`](passwd.5.md): Account names and login settings
- [`pwquality.conf`](pwquality.conf.5.md): What a new password must be like
- [`rsyncd.conf`](rsyncd.conf.5.md): What rsync serves to other computers, and to whom
- [`ssh_config`](ssh_config.5.md): Settings of the SSH client
- [`sshd_config`](sshd_config.5.md): Settings of the SSH server
- [`sudoers`](sudoers.5.md): The sudo policy
- [`sysstat`](sysstat.5.md): Settings of the daily activity files
- [`teapot.conf`](teapot.conf.5.md): Settings of the web server teapot, which are those of nginx.conf
- [`vimscript`](vimscript.5.md): The script language of [vi(1)](vi.md)
- [`watchdog.conf`](watchdog.conf.5.md): The settings of watchdog
