<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/rsync.1. Do not edit it by hand. -->

# rsync

Make files the same in two places, and send only what differs.

Compared with **rsync 3.5.0**, the version in Debian 13, in 177 of its [213 test cases](../../userland/rsync/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Filter rules](#filter-rules) · [Daemons](#daemons) · [Batch files](#batch-files-1) · [Output](#output) · [Exit status](#exit-status) · [Environment](#environment) · [Limits](#limits) · [Related](#related)

## Examples

See what a backup would do, and then do it.

```sh
rsync -avn --delete ~/Documents/ /mnt/backup/Documents/
rsync -av --delete ~/Documents/ /mnt/backup/Documents/
```

Send a folder to another computer, go on after an interruption, and show one line of progress.

```sh
rsync -a --partial --info=progress2 photos host:
```

Fetch the logs, compressed on the way.

```sh
rsync -az 'host:/var/log/*.log' logs/
```

Keep a backup for each day, in which files that did not change take no space.

```sh
rsync -a --delete --link-dest=../monday/ ~/ /mnt/backup/tuesday/
```

Copy a project without what can be built again.

```sh
rsync -a --exclude=/target/ --exclude='*.o' project host:src/
```

See what a daemon has, and fetch one folder.

```sh
rsync rsync://host/
rsync -av rsync://host/module/folder/ folder/
```

Copy a whole system, as root.

```sh
rsync -aHAXx --numeric-ids / /mnt/new/
```

## Usage

```
rsync [options] source... [destination]
rsync [options] [user@]host:source... [destination]
rsync [options] source... [user@]host:destination
rsync [options] rsync://[user@]host[:port]/module/path [destination]
rsync [options] source... rsync://[user@]host[:port]/module/path
rsync [options] --read-batch=file destination
rsync --daemon [options]
```

rsync makes the files of the destination the same as those of the source. It leaves out files whose size and time are the same already, and of the others it sends only the parts that differ. The source, or the destination, can be on another computer. There rsync has to be installed as well, and [ssh(1)](ssh.md) makes the connection.

A source that ends with a slash stands for what is in the folder. Without the slash it is the folder itself: `rsync -a photos/ /backup` puts the pictures into /backup, and `rsync -a photos /backup` makes /backup/photos.

A path on another computer begins in the user's home folder, unless it begins with a slash. Blanks in it need no more than the quotes of your own shell. The characters \* and ? and a set in \[ ] stand for names there; quote them too, so that your shell leaves them alone. Further sources of the same computer can go without its name, as in `host:a :b`. A path of this computer that has a colon needs ./ ahead of it.

With one source and no destination, rsync lists the files, as `--list-only` does.

Some computers have rsync as a daemon, which needs no login. What it offers are modules, each with a name. `rsync://host/module/path` and host::module/path are the same, as a source or as the destination, and `rsync host::` lists the modules. A module can want a user and a password. See [Daemons](#daemons).

A new file gets a name of its own that begins with a point, and takes the place of the old one when it is complete. An interruption leaves the old file as it was. `--inplace` and `--append` give that up.

Without options, only files are copied, and no folders. Most people want `-a`, often with `-v` to see the names, and `-n` at first to see what would be done.

## Options

An option that can be turned off has a second form with `--no-` ahead of its name or letter, as in `-a --no-o`. A size is a number of bytes, or one with K, M, G, T, or P for units of 1024, or with KB, MB, and so on for units of 1000. It can have a fraction, and +1 or `-1` at its end.

### What is copied

- **`-a`**, **`--archive`**\
  The same as `-rlptgoD`: folders with all that is in them, symbolic links, modes, times, owners, and special files. Hard links (`-H`), access control lists (`-A`), extended attributes (`-X`), and the times of the last use (`-U`) are not part of it.

- **`-r`**, **`--recursive`**\
  Go into folders.

- **`-R`**, **`--relative`**\
  Keep the whole path of each source: a/b/c becomes a/b/c at the destination. A /./ in the path is where the kept part begins. A link to a folder that is named with a slash at its end counts as the folder.

- **`--no-implied-dirs`**\
  With `-R`, do not give the folders above a source the attributes that they have at the source.

- **`-d`**, **`--dirs`**\
  Copy folders, but not what is in them, unless the source ends with a slash.

- **`--old-dirs`**, **`--old-d`**\
  `-r`, without going below the first level. An old rsync at the other end needs it to list one folder.

- **`-m`**, **`--prune-empty-dirs`**\
  Leave out folders in which nothing would be.

- **`-x`**, **`--one-file-system`**\
  Do not go into other file systems. A folder where one is mounted is copied empty; with `-xx` it is left out.

- **`--files-from=file`**\
  Copy the files that this file names, one on each line, with paths that begin in the source. `-` is standard input, and `host:file` is a file of the other computer. This turns on `-R` and `-d`, and `-r` is not part of `-a` then.

- **`-0`**, **`--from0`**\
  In the files of the options `--files-from`, `--exclude-from`, and `--include-from`, and in merge files, a zero byte ends each name.

- **`--max-size=size`**\
  Leave out files that are larger.

- **`--min-size=size`**\
  Leave out files that are smaller.

- **`--ignore-missing-args`**\
  A source that is not there is no error.

- **`--delete-missing-args`**\
  Delete at the destination a source that is not there.

- **`--remove-source-files`**\
  Delete each file at the source when it is at the destination, whole and with all attributes that were asked for. A file that has changed since it was read stays, and so do folders.

- **`--list-only`**\
  List the files, and copy none.

### Which files are left out

- **`-f rule`**, **`--filter=rule`**\
  Add a rule. See [Filter rules](#filter-rules).

- **`-F`**\
  Read rules from the file `.rsync-filter` in each folder, as with `-f ': /.rsync-filter'`. With `-FF` these files are not copied.

- **`--exclude=pattern`**\
  Leave out what the pattern matches.

- **`--include=pattern`**\
  Do not leave out what the pattern matches, although a later rule would.

- **`--exclude-from=file`**, **`--include-from=file`**\
  The same with the patterns of a file, one on each line. Lines that begin with ; or # are comments. `-` is standard input.

- **`-C`**, **`--cvs-exclude`**\
  Leave out the files of version control and what compilers and editors make, such as `.git`, \*.o, and \*\~, and also what `.cvsignore` in each folder, `.cvsignore` in the home folder, and the variable CVSIGNORE name.

### Which files count as the same

- **`-c`**, **`--checksum`**\
  Compare what is in the files, and not the times. All files of the same size are read on both sides.

- **`-I`**, **`--ignore-times`**\
  Look also at files whose size and time are the same.

- **`--size-only`**\
  Files of the same size are the same.

- **`-@ seconds`**, **`--modify-window=seconds`**\
  Times are the same if they differ by no more than this. 1 helps with file systems that keep only even seconds. With `-1`, parts of a second count too, which they do not otherwise if one side has none.

- **`-u`**, **`--update`**\
  Leave files alone that are newer at the destination.

- **`--existing`**, **`--ignore-non-existing`**\
  Make no new files.

- **`--ignore-existing`**\
  Do not change files that are there.

- **`--compare-dest=folder`**\
  Leave out files that are the same in this folder. The option can stand up to 20 times, and so can the next two. A folder without a slash at its beginning begins at the destination.

- **`--copy-dest=folder`**\
  Take files that are the same from this folder.

- **`--link-dest=folder`**\
  Make a hard link to files that are the same in this folder, with the attributes that are kept. This is how a new backup shares its files with that of the day before. The older backup does not change: a file that is there already as a link to the older one gets a file of its own before anything of it changes, also with `--inplace` and `--append`. With `-U`, a file whose time of the last use differs is copied and not linked.

- **`-y`**, **`--fuzzy`**\
  If a file is not there yet, look in its folder for one with a similar name, and send only what differs from it. With `-yy`, look also in the folders of the three options above.

### Attributes and special files

- **`-l`**, **`--links`**\
  Copy symbolic links as links. Without this or one of the next options they are left out.

- **`-L`**, **`--copy-links`**\
  Copy what symbolic links lead to.

- **`--copy-unsafe-links`**\
  Do so only for links that lead out of the source.

- **`--safe-links`**\
  Leave out links that lead out of the source, and all with a slash at their beginning.

- **`--munge-links`**\
  At the destination, write /rsyncd-munged/ ahead of what each link has, so that it leads nowhere. At the source, take it away again.

- **`-k`**, **`--copy-dirlinks`**\
  Copy the folder to which a link leads, and other links as links.

- **`-K`**, **`--keep-dirlinks`**\
  If a link to a folder is at the destination where the source has a folder, use what it leads to. Otherwise a folder takes its place.

- **`-H`**, **`--hard-links`**\
  Keep hard links between the files that are copied.

- **`-p`**, **`--perms`**\
  Keep modes. Without it, a new file gets the mode of the source without what the umask takes away, and one that is there keeps its own.

- **`-E`**, **`--executability`**\
  Without `-p`, keep whether a file can be run.

- **`--chmod=changes`**\
  Change the modes on their way, as [chmod(1)](chmod.md) writes it. D ahead of a change is for folders, and F for files: `--chmod=Dg+s,Fgo-w,D2755`.

- **`-A`**, **`--acls`**\
  Keep access control lists. This turns on `-p`.

- **`-X`**, **`--xattrs`**\
  Keep extended attributes: for root all but those of the system, and for others those of the user. On macOS these are all.

- **`-o`**, **`--owner`**\
  Keep the owner, which only root can do.

- **`-g`**, **`--group`**\
  Keep the group. A user who is not root can do so for the groups that they are in.

- **`--numeric-ids`**\
  Use the numbers of users and groups. Without it, a name counts more than its number where both sides have it.

- **`--usermap=map`**, **`--groupmap=map`**\
  Give the files of one user, or group, to another: *from:to* with commas between them. *from* is a name with \* and ?, a number, a range of numbers, or nothing, which is for those without a name. The first that matches counts.

- **`--chown=user:group`**\
  Give all files to this user, group, or both.

- **`--copy-as=user[:group]`**\
  As root, become this user, and the group or the user's own groups, before any file is read or written. It holds for this computer, and `-M--copy-as=user` does the same on the other one. In a copy on one computer it holds for both sides. A batch that is written stays one of root.

- **`--devices`**\
  As root, make devices.

- **`--specials`**\
  Make sockets and pipes.

- **`-D`**\
  Both of these.

- **`--drop-D`**\
  Make neither, whatever else was asked for.

- **`--copy-devices`**\
  Copy what is in a device into a file.

- **`--write-devices`**\
  Write into a device as if it were a file. This turns on `--inplace`.

- **`-t`**, **`--times`**\
  Keep the times of the last change. Without it, the next run cannot see which files are the same, and looks into all of them.

- **`-U`**, **`--atimes`**\
  Keep the times of the last use as well. With `-UU`, reading does not change them at the source.

- **`--open-noatime`**\
  Do not change the times of the last use by reading, where the system can do so.

- **`-O`**, **`--omit-dir-times`**, **`-J`**, **`--omit-link-times`**\
  `-t` does not mean folders, or symbolic links.

- **`--super`**\
  Do what root can do, although another user runs the receiving side.

- **`--fake-super`**\
  Write the owner, the mode, and the device number into the extended attribute `user.rsync.%stat` of a file, and take them from there, so that a user who is not root can keep a whole backup. For the other computer alone, write `-M--fake-super`.

### Deleting

- **`--delete`**\
  Delete at the destination what is not at the source, in the folders that are copied. What the filter rules leave out stays, by the rules that were there before the run. It needs `-r` or `-d`. When something of the source, or a file with rules, could not be read, nothing more is deleted. With `-x`, folders on which another file system is mounted stay. Try it with `-n` first.

- **`--delete-before`**, **`--delete-during`**, **`--del`**, **`--delete-delay`**, **`--delete-after`**\
  Choose when: ahead of the copying, folder by folder while it goes on (what `--delete` does), found then and deleted at the end, or found and deleted at the end.

- **`--delete-excluded`**\
  Delete also what the rules leave out.

- **`--max-delete=number`**\
  Delete no more files and folders than this, and end with the status 25 if there were more. With 0 none is deleted, but the status tells of them. A daemon of this rsync tells it too, from protocol 31 on.

- **`--force`**\
  Delete a folder with contents where a file takes its place. `--delete` does this too.

- **`--ignore-errors`**\
  Delete although something of the source could not be read.

### How files are written

- **`-W`**, **`--whole-file`**\
  Send whole files, and not their differences. This is so when both sides are on this computer. `--no-W` compares them there too.

- **`-B size`**, **`--block-size=size`**\
  The size of the parts that are compared, up to 128K. Without it, it depends on the size of the file.

- **`--inplace`**\
  Write into the file that is there, for a large file on a full disk, or for a file system with snapshots. If it is interrupted, the file is partly old and partly new. All hard links to the file change with it, so do not use this if some of them are to become different files. With one of the three options for other folders above, a file with several links is copied first.

- **`--append`**\
  A file that is shorter at the destination gets the rest at its end. What is there is not looked at, so `--remove-source-files` does not go well with it. Files that are as long or longer are left alone.

- **`--append-verify`**\
  The same, but the sum of the whole file is compared, and the file is sent again if it is wrong.

- **`-S`**, **`--sparse`**\
  Write a hole where a file has many zeros.

- **`--preallocate`**\
  Ask for the space of a file before writing it.

- **`--partial`**\
  When it is interrupted, keep the part of a file that has come, so that the next run needs only the rest. It takes the place of a file that is not longer, which is lost unless `-b` keeps it. `--partial-dir` leaves it alone.

- **`--partial-dir=folder`**\
  Keep that part in this folder, which is made next to the file and goes away again. The next run looks for it there. With "." or nothing as the folder, this is `--partial`.

- **`--delay-updates`**\
  Keep all new files in .\~tmp\~, or the folder of `--partial-dir`, and put them in their places at the end.

- **`-T folder`**, **`--temp-dir=folder`**\
  Write new files into this folder. If it is on another file system, a file is copied from there to its place.

- **`-b`**, **`--backup`**\
  Keep what is replaced or deleted, with \~ at the end of its name.

- **`--backup-dir=folder`**\
  Keep it in this folder, in the same tree. Give it a place outside the destination, or a rule that protects it from `--delete`. This turns on `-b`. If the backup of a file cannot be made, the file stays as it was, and the status is 23.

- **`--suffix=suffix`**\
  What to put at the end of the name.

- **`--mkpath`**\
  Make the folders above the destination, too.

- **`--fsync`**\
  Have each file on the disk before its name is given to it.

- **`--max-alloc=size`**\
  No single thing may take more memory than this, such as the table of the sums of one file, nor may the lists, the access control lists, and the attributes that the other side sends take more together. The default is 1G. 0 is no limit for one thing, and 64G for all that is sent.

### Batch files

- **`--write-batch=file`**\
  Copy, and also write all that was sent into this file, to do the same to other copies of the old files. See [Batch files](#batch-files-1).

- **`--only-write-batch=file`**\
  Write the file, and leave the destination as it is.

- **`--read-batch=file`**\
  Do to the destination what the file says. `-` is standard input. No source is named.

### What is shown

- **`-v`**, **`--verbose`**\
  Print the names of the files, and a summary. `-vv` says more, as which files are up to date.

- **`-q`**, **`--quiet`**\
  Print only errors.

- **`-i`**, **`--itemize-changes`**\
  Print what changes about each file. See [Output](#output). `-ii` shows also those that do not change.

- **`--out-format=format`**\
  Print this for each file. See [Output](#output).

- **`--progress`**\
  Print how far each file is, how fast it goes, and how long it takes. Without it, the signal SIGVTALRM, or SIGINFO (`Ctrl-T`) on macOS and FreeBSD, asks for one line about the whole copy, which comes when the present file is done.

- **`-P`**\
  `--partial` and `--progress`.

- **`--stats`**\
  Print numbers about the files and the connection at the end.

- **`--info=flags`**\
  Choose what is said: names with commas between them, each with a level behind it or 0 for nothing, as in `--info=progress2,stats`. `progress2` is one line for the whole copy. `--info=help` lists the names.

- **`--debug=flags`**\
  Say what this side does, step by step, as in `--debug=del2,filter`. It takes names and levels as `--info` does, and `-vv` and more turn some of them on. `--debug=none` keeps them out of what `-vv` says. The other computer hears of `-vv`, and not of this option, which `-M` can tell it. `--debug=help` lists the names.

- **`--stderr=errors`**, **`--stderr=all`**, **`--stderr=client`**\
  What goes to standard error: the errors, all messages, or the errors after they have gone through the connection to this side.

- **`--log-file=file`**\
  Write what is done into this file, with the time. For the other computer, write `-M--log-file=file`.

- **`--log-file-format=format`**\
  Write this for each file.

- **`-h`**, **`--human-readable`**\
  Print large numbers with K, M, and G for units of 1000. `-hh` takes 1024, and `--no-h` leaves out the commas too.

- **`-8`**, **`--8-bit-output`**\
  Print bytes of names that are no text as they are, and not as \\#ooo.

- **`--outbuf=mode`**\
  When output is written: `N` at once, `L` with each line, or `B` in blocks.

- **`-n`**, **`--dry-run`**\
  Show what would be done, and change nothing.

### The connection

- **`-e command`**, **`--rsh=command`**\
  The command that connects, with its options: `-e 'ssh -p 2222'`. Quotes in it keep blanks.

- **`--rsync-path=program`**\
  What to start on the other computer. As a shell reads it, it can be more than a name: `--rsync-path='sudo rsync'`.

- **`-M option`**, **`--remote-option=option`**\
  An option for the other computer only.

- **`-s`**, **`--secluded-args`**\
  Send the paths and most options through the connection, where no shell sees them.

- **`--old-args`**\
  Do not quote paths for the shell of the other computer, so that one argument can hold several of them. Given twice, nothing is quoted at all.

- **`--trust-sender`**\
  Do not check that the other computer sends only what was asked for. Without this, a name that no source, no line of `--files-from`, and no wildcard stands for ends the run. It cannot be checked when the other computer reads the list (`--files-from=host:file`), nor when its shell reads more than words and wildcards with `--old-args`.

- **`--insecure-links`**\
  In the paths of the destination and of options such as `--backup-dir` and `--link-dest`, follow a symbolic link whoever owns it. Without this, only links of root and of the user who runs rsync are followed.

- **`--confine-root=folder`**\
  Refuse what leads out of *folder*, an absolute path: the paths of `--backup-dir`, `--partial-dir`, `--temp-dir`, and the folders to compare with or to link from, the files with rules in the folders of a copy and those that they name, and the names of a `--files-from` list, also with `-L`. Such a file with rules is a regular file of at most 4 MiB. A backup that is refused leaves the file as it was, and `--delete` never removes *folder* itself. The source and the destination themselves can be anywhere, and so can the files that are read ahead of the copy. The option protects against links and names, and not against somebody who may move the folders above. It is for this side only, and a daemon refuses it from a client.

- **`-z`**, **`--compress`**\
  Compress what is sent. This helps on a slow connection.

- **`--compress-choice=name`**, **`--zc=name`**\
  `zstd`, `lz4`, `zlibx`, `zlib`, or `none`. Without it, the first that both sides have.

- **`--compress-level=number`**, **`--zl=number`**\
  How hard to try: 1 to 9 for zlib and zlibx (6), and 1 to 22 for zstd (3).

- **`--checksum-choice=name`**, **`--cc=name`**\
  `xxh128`, `xxh3`, `xxh64`, `md5`, `md4`, `sha1`, or `none`. Two names with a comma are for the content that was sent and for `-c`. With none, files are sent whole.

- **`--checksum-seed=number`**\
  A number that goes into the sums. Without it, each run has another one.

- **`--bwlimit=rate`**\
  Send no more than this in a second, in KiB without a letter, as in 500 or 1.5m.

- **`--timeout=seconds`**\
  Give up when no byte has come or gone for so long, also at the end, as long as the remote shell keeps the connection open.

- **`--stop-after=minutes`**, **`--stop-at=time`**\
  Stop after so many minutes, or at a time such as 2026-12-31T23:59, 12/31, or 23:59.

- **`--iconv=here,there`**\
  Change the character set of names between the two sides, as in `--iconv=utf8,latin1`. A point is that of the locale, and `-` turns off what `RSYNC_ICONV` has.

- **`--protocol=number`**\
  Speak an older protocol, from 27 on. Two of these programs find out by themselves which one they share.

- **`--no-inc-recursive`**, **`--no-i-r`**\
  Make the whole list of files ahead of the copying. Otherwise it comes in parts, folder by folder, except with `-m`, `--delay-updates`, `--delete-before`, and `--delete-after`.

- **`-4`**, **`-6`**, **`--ipv4`**, **`--ipv6`**\
  Reach a daemon by IPv4 or IPv6 only. ssh gets the option of the same name.

### Daemons only

- **`--port=number`**\
  The port of the daemon, if the address has none. It is 873 without this.

- **`--password-file=file`**\
  The first line of this file is the password. Nobody but its owner and group may have access to it, and for root it has to be a file of root. `-` is standard input.

- **`--no-motd`**\
  Do not print what the daemon says at first, nor the list of modules.

- **`--contimeout=seconds`**\
  Give up when there is no connection after so long.

- **`--address=address`**\
  The address of this computer to connect from.

- **`--sockopts=options`**\
  Options of the socket, with commas between them, such as `SO_SNDBUF=65536`.

- **`--early-input=file`**\
  Send up to 5 KB of this file to the daemon ahead of the name of the module, for a program that it runs.

### Being a daemon

- **`--daemon`**\
  Serve the modules of a file to other computers. It has to be the first option, and with it only these are known. `--daemon` `--help` lists them.

- **`--config=file`**\
  The file, instead of `/etc/rsyncd.conf`. See [rsyncd.conf(5)](rsyncd.conf.5.md).

- **`--no-detach`**\
  Stay in the foreground.

- **`--address=address`**, **`--port=number`**, **`-4`**, **`-6`**\
  Where to listen, and with which kind of address.

- **`--sockopts=options`**\
  The options of the connections.

- **`--bwlimit=rate`**\
  The most that each connection sends. A client can ask for less.

- **`--log-file=file`**, **`--log-file-format=format`**\
  The log, and what it says of each file, whatever the file with the modules says. An empty format is no line for each file.

- **`-M name=value`**, **`--dparam=name=value`**\
  A parameter for the daemon as a whole, or what each module begins with, as if it were a line at the start of the file.

### Help

- **`-h`**, **`--help`**\
  Print the list of options. `-h` means this only when it is alone.

- **`-V`**, **`--version`**\
  Print the version, the protocol, and the sums and compressions there are.

## Filter rules

For each file and folder, the first rule that matches counts, and what no rule matches is copied. A folder that is left out is not looked into, so that rules for its files are of no use. To take only some files, include the folders too:

```sh
rsync -am -f '+ */' -f '+ *.jpg' -f '- *' photos/ /backup
```

A rule is a word or a letter, marks, a blank or an underline, and a pattern:

- **`exclude`**, **`-`**\
  Leave it out.

- **`include`**, **`+`**\
  Take it.

- **`merge`**, **`.`**\
  Read more rules from this file.

- **`dir-merge`**, **`:`**\
  Read more rules from the file of this name in each folder. They count for that folder and those below it, and ahead of the ones from above.

- **`hide`**, **`H`**\
  Leave it out at the source, so that `--delete` deletes it.

- **`show`**, **`S`**\
  Take it at the source.

- **`protect`**, **`P`**\
  Do not delete it at the destination.

- **`risk`**, **`R`**\
  Let it be deleted.

- **`clear`**, **`!`**\
  Forget the rules until here.

A pattern without a slash is for the last part of a path, wherever it is. A slash at its beginning is the root of the transfer, which for the source `photos/` is what is in photos, and for `photos` the folder in which photos is. A slash at its end is for folders only. With a slash or \*\* inside, it is compared with the end of the whole path. \* stands for any characters but a slash, \*\* for any at all, ? for one but a slash, and \[ ] for one of a set. `folder/***` is the folder and all that is in it.

Marks behind the letter, or behind the word and a comma: `/` compares with the whole path on this computer, `!` turns around what matches, `C` adds what `-C` leaves out, `s` and `r` are for the sending or the receiving side only, `p` lets a folder be deleted although the file is in it, and `x` is for the names of extended attributes. merge and dir-merge have also `-` and `+` (the file has only patterns), `e` (leave out the file itself), `n` (not for folders below), and `w` (words, and not lines).

## Daemons

The connection to a daemon is not encrypted, so anybody on the way can read and change what is copied. The password itself is not sent, only a sum of it and of a word that the daemon chose. With `-e ssh`, [ssh(1)](ssh.md) logs in at the host as the user of its own command, and starts a daemon for this one copy, which reads its configuration there:

```sh
rsync -a -e 'ssh -l backup' host::module/ copy/
```

The password comes from `--password-file`, or else from `RSYNC_PASSWORD`, or else rsync asks for it. There is no option for the password itself, as others could read it. The user is the one of the address, or else USER, LOGNAME, or nobody.

A path can hold patterns, and further sources of the same daemon can go without its name, as in `host::module/a ::module/b`. All of them are read by one run.

What a daemon says is shown with \\# and a number for each control character. Lines of more than 5 KB end the run.

`rsync --daemon` makes this computer one. [rsyncd.conf(5)](rsyncd.conf.5.md) says what it serves, and how a client is kept in its folder.

## Batch files

A batch is for many copies of the same old files. The first run finds out what differs, and writes it down. The others need only that file:

```sh
rsync -a --write-batch=july new/ /srv/one/
rsync -a --read-batch=july /srv/two/
```

Beside the file is a script, here july.sh, with the options of the first run. It takes another destination as its argument, as in `./july.sh /srv/two/`. Where the old files are other ones than in the first run, their new sums do not fit, and they stay as they are, with the status 23. A file takes the place of the old one only when it is whole and its sum is right, with `--inplace` too. A batch that has `--inplace` does not turn it on: give it again, or use the script.

Only you can read the file and the script. They take their names at the end of the run, so that one that is stopped or breaks off leaves an older batch as it was. A run that ends with 23 or 24, since some files were left out, does give its batch, which holds what was copied. A pipe or a device gets the batch at once.

Give the options of the first run again if you do not use the script. The file knows of `-r`, `-d`, `-l`, `-o`, `-g`, `--devices`, `-H`, `-A`, `-X`, `-c`, `-z`, `--inplace`, and `--append`, and not of the others. In 27 to 29 it knows of the first nine only.

A batch is as much a stranger as another computer: read only one that you trust to say what is to be in the destination. Whatever is in it, nothing is written outside of that. Batches go between this rsync and the original in both directions.

## Output

`-i` prints eleven characters and the name, as in `>f.st...... name`. The first says what is done: `<` sent to the other computer, `>` received, `c` made or changed here, `h` a hard link, `.` only attributes, or nothing, and `*` a message such as `*deleting`. The second is the kind: `f` file, `d` folder, `L` link, `D` device, and `S` other. Then a letter shows for each thing that differs: `c` contents (with `-c`), or what a link leads to,  `s` size, `t` time ( `T` if it becomes the time of the copying), `p` mode, `o` owner, `g` group, `u` time of the last use,  `a` access control list, and `x` extended attributes. A new file has + in all these places, a point means that nothing differs, and ? that the other side is too old to tell.

In a format, `%n` is the name, `%f` the longer name, `%L` the target of a link, `%l` the size, `%i` what `-i` prints, `%o` send, recv, or del., `%M` the time of the file, `%t` the time now, `%b` the bytes that were sent, `%c` those of the sums, `%C` the sum of the file, `%B` the mode, `%U` and `%G` the numbers of the owner and the group, and `%p` the number of the process. A number between % and the letter is a width, and an apostrophe adds commas.

## Exit status

- **`0`**\
  All went well.

- **`1`**\
  The options are wrong.

- **`2`**\
  The two sides share no protocol.

- **`3`**\
  A folder that is needed is not there.

- **`4`**\
  The other side cannot do what was asked.

- **`5`**\
  The daemon refused, or was none.

- **10, 12**\
  The connection was lost, or what came makes no sense.

- **`11`**\
  A file could not be read or written, and nothing more was done.

- **`14`**\
  A program could not be started.

- **`20`**\
  It was interrupted.

- **`22`**\
  Something would have taken more memory than it may.

- **`23`**\
  Some files were not copied.

- **`24`**\
  Some files went away while they were copied.

- **`25`**\
  `--max-delete` kept files from being deleted.

- **`30`**\
  `--timeout`, `--stop-after`, or `--stop-at`.

- **`35`**\
  `--contimeout`.

If ssh fails, its status is that of rsync: 255 when there is no connection, and 127 when the other computer has no rsync.

## Environment

- **`RSYNC_RSH`**\
  The command of `-e`.

- **`RSYNC_ICONV`**\
  The character sets of `--iconv`.

- **`RSYNC_PROTECT_ARGS`**, **`RSYNC_OLD_ARGS`**\
  A number that is not 0 turns on `-s`, or `--old-args`. 2 is `--old-args` twice.

- **`RSYNC_PARTIAL_DIR`**\
  The folder of `--partial-dir`, if there is `--partial`.

- **`RSYNC_CHECKSUM_LIST`**, **`RSYNC_COMPRESS_LIST`**\
  The names to choose from, in their order, with blanks between them. An & is ahead of the names for a server.

- **`RSYNC_PASSWORD`**\
  The password for a daemon. No program that rsync starts sees it. Other programs of the same user can read it from the one that set it, so `--password-file` is better.

- **`USER`**, **`LOGNAME`**\
  The user for a daemon, if the address names none.

- **`RSYNC_PROXY`**\
  A web proxy to reach a daemon through, as host:port or user:password@host:port.

- **`RSYNC_CONNECT_PROG`**\
  A command whose standard input and output are the connection to a daemon. %H in it is the host, and %% is a %. `RSYNC_SHELL` is the shell for it.

- **`RSYNC_MAX_ALLOC`**\
  The size of `--max-alloc`.

- **`CVSIGNORE`**\
  More patterns for `-C`.

## Limits

- `--crtimes` is refused.
- The flags ACL, BIND, HASH, and IO of `--debug` are taken and say nothing.
- Refused, where the original goes on or tries: an address with a port that is no number, a daemon that asks twice for a password, a line break in the name of a module, a user, or, below protocol 30, a path, and a folder for `--early-input`.
- The names of a list that the other computer has (`--files-from=host:file`) go through no symbolic link below the source and not above it, except for a last one with `-L`. Such a name is left out, with the status 23.
- In 27 and 28 a batch is refused with filter rules that its script cannot have: merge files, rules with the modifiers /, !, x, and p, and P and R with `--delete-excluded`.
- With `RSYNC_CHECKSUM_LIST` or `RSYNC_COMPRESS_LIST` a batch is written as without them. Only `--checksum-choice` and `--compress-choice` change what it has.
- Protocols older than 27, from before 2004, are not spoken.
- `--compress-threads` is taken, but one thread compresses. `--skip-compress` does nothing, as in the original.
- `-A` and `-X` need protocol 30, and so does `-y` with `--protocol=28` or less, in a copy on this computer. The original takes them.
- `-S` with `--append`, and `-y` with `--append`, write the right contents. With the original the file is wrong.
- `--link-dest` without `-p` does not change the mode of the file in the other folder. Symbolic links below that folder are not followed.
- These keep a file that the original loses: `-u` with `-H` leaves each name alone that is newer, `-b` also keeps the old file when `--link-dest`, `--copy-dest`, or `--compare-dest` has the new one, `--append` with `-H` leaves each name alone that is as long already, `--delete-delay` deletes nothing after an error of reading, and `--remove-source-files` leaves a file whose attributes could not be set, or that only the folder of `--compare-dest` has. A backup does not take the place of a folder that is not empty. What `--partial` keeps does not take the place of a longer file.
- `--remove-source-files` also leaves a file of which something could not be read, and `--delete` deletes nothing where a file with rules could not be read, or did not come. Nothing of such a folder is sent. The original goes on without the rules.
- `--backup-dir` and `--partial-dir` are refused together if a backup could get the name of a file that waits, and so is a `--partial-dir` with "..". The original takes them, and can lose files.
- In a `--partial-dir` with a whole path, the names end in a sum of the path of the file, so that files with one name do not share a part. The original does not find these parts, and ours does not find those of the original.
- The backup of one file can have the name of another one, as f\~ when the source has both f and f\~. The last of them stays. This is so in the original as well, and `--backup-dir` avoids it.
- `--delete` leaves the backup of a backup in a `--backup-dir` inside the destination. The original moves it one folder deeper with each run.
- With `--size-only`, `--remove-source-files` deletes a file when the one at the destination is as long, whatever is in it. This is so in the original as well.
- A file whose data is right gets its new mode, owner, and times in its place. If it has another name by a hard link, even outside of the destination, they change there too. This is so in the original as well. With `--link-dest`, `--copy-dest`, or `--compare-dest` it gets a file of its own first, and the other names stay as they are. The original changes them.
- The folder of an option such as `--backup-dir` can be inside the destination. What the source has there under its name, and is no folder, is left out, with the status 23.
- `--copy-devices` reads as much as the size that the device tells, and nothing of one that tells none.
- `-H` with `--compare-dest` leaves out only the names that are in the other folder. The original can leave out the others of a group too.
- With `-X` and without `-p`, a new folder has a mode without what the umask takes away.
- For a link that is followed, the access control list of its target is copied, and its extended attributes are not. This is so in the original as well.
- A name that `--iconv` cannot change is left out, with the status 23.
- `-A` is for Linux and Breenix. macOS and FreeBSD have lists of another kind, and it is refused there.
- Symbolic links have modes and flags of their own on macOS and FreeBSD. They are not copied.
- Sockets are made on Linux and Breenix only.

## Related

[cp(1)](cp.md), [rsync-ssl(1)](rsync-ssl.md), [scp(1)](scp.md), [sftp(1)](sftp.md), [ssh(1)](ssh.md), [tar(1)](tar.md), [rsyncd.conf(5)](rsyncd.conf.5.md)

[Manual page](../../userland/man/pages/man1/rsync.1) · [All commands](README.md)
