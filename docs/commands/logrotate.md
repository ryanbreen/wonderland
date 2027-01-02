<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/logrotate.8. Do not edit it by hand. -->

# logrotate

Rotate, compress, and mail logs.

Compared with **logrotate 3.22.0**, the version in Debian 13, in 17 of its [19 test cases](../../userland/logrotate/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Usage](#usage) · [Options](#options) · [When to rotate](#when-to-rotate) · [Archives](#archives) · [The log file](#the-log-file) · [Scripts](#scripts) · [Other files](#other-files) · [Exit status](#exit-status) · [Limits](#limits) · [Related](#related)

## Usage

```
logrotate [-dfv] [-s STATE] [-l LOG] [-m COMMAND] CONFIG ...
```

Each CONFIG is a file, or a folder whose files are read in order. A block names logs before an opening brace, and holds the directives for them. A directive before the first block, or between blocks, sets the default for the blocks that follow. Start a name with a slash, or put it in double quotes. Patterns with \*, ?, and \[ ] match in every part of a path. A comment starts with # on a line of its own.

A wrong line in a block is reported, and the block is skipped, as is one without a brace at its end. Outside of a block, it ends the file: the blocks before it count, and those after it do not. An unknown directive is reported and ignored. A file that its group or others can write is refused when root runs the command, and so is one that is not root's.

## Options

- **`-f`**, **`--force`**\
  Rotate every log regardless of size or the last rotation.

- **`-d`**, **`--debug`**\
  Explain decisions on standard error without modifying logs or state, and print the scripts without running them.

- **`-m`**, **`--mail COMMAND`**\
  Send mail with this command. It gets `-s`, a subject, and the address, and reads the text. The default is `/usr/bin/mail`.

- **`-s`**, **`--state FILE`**\
  Store dates here. The default is `/var/lib/logrotate/status`. Use `/dev/null` to disable persistence.

- **`--skip-state-lock`**\
  Leave coordination to the caller.

- **`--wait-for-state-lock`**\
  Wait for the current state writer. Otherwise lock contention exits with status 3.

- **`-v`**, **`--verbose`**\
  Explain each decision.

- **`-l`**, **`--log FILE`**\
  Write progress to this file, which is emptied first. A new one has mode 0644, less the umask. It can be `/dev/stdout`, or another link in a folder that only root and the caller can change. Elsewhere it has to be a plain file with one name, so that no other account can have another file emptied. Scripts can write to it as descriptor 3, unless the caller has that open already. With the word syslog, use the system log.

## When to rotate

- **`hourly`**, **`daily`**, **`monthly`**, **`yearly`**\
  Rotate a log when the hour, the day, the month, or the year has changed since the last time.

- **`weekly [DAY]`**\
  Rotate on this day of the week, with 0 for Sunday, or after seven days. 7 always waits for seven days. The default is 0.

- **`size N`**\
  Rotate a log of N bytes or more, whatever its date. The suffixes k, M, and G count powers of 1024. The last of size and the intervals counts. Without any of them, the size is 1M.

- **`minsize N`**, **`maxsize N`**\
  With an interval, wait until the log has N bytes, or do not wait for the interval once it has more than N.

- **`minage DAYS`**\
  Leave a log that changed in the last DAYS days.

- **`notifempty`**, **`ifempty`**\
  Leave, or rotate, an empty log.

- **`missingok`**, **`nomissingok`**\
  Pass over a log that does not exist, or report it.

A log that is new to the state file counts as rotated in the current hour.

## Archives

- **`rotate N`**\
  Keep N archives. With 0, the default, the old log is removed. With `-1`, every archive stays.

- **`maxage DAYS`**\
  Remove an archive that is older when its log is rotated.

- **`start N`**\
  Give the newest archive this number. The default is 1.

- **`dateext`**, **`dateformat FORMAT`**, **`dateyesterday`**, **`datehourago`**\
  Name archives by date. FORMAT holds %Y, %m, %d, %H, %M, %S, %V, %s, and %z. The default is -%Y%m%d, and -%Y%m%d%H for hourly. The names must sort by date. A log whose archive exists already is not rotated.

- **`extension EXT`**, **`addextension EXT`**\
  Keep EXT at the end of a name that has it, or put it at the end of every name.

- **`olddir DIR`**, **`createolddir [MODE [OWNER [GROUP]]]`**\
  Keep archives in DIR, which is relative to the folder of the log. With createolddir, create it if needed, and the folders on the way to it, all with this mode and owner.

- **`compress`**, **`delaycompress`**\
  Compress archives. With delaycompress, the newest one stays plain until the next rotation. A compressed file that is in the way, such as one that an interrupted run left, is renamed to its name with `-YYYYMMDDHH.backup` after it, and reported. The rotation goes on, and nothing removes that file later.

- **`compresscmd COMMAND`**, **`compressoptions OPTIONS`**, **`compressext EXT`**, **`uncompresscmd COMMAND`**\
  Compress with another command, which reads standard input and writes standard output. The default is gzip at level 6, which needs no other program.

- **`mail ADDRESS`**, **`mailfirst`**, **`maillast`**\
  Mail each archive before it is removed, or, with mailfirst, each new one. An archive that cannot be mailed is reported and stays, but, as in the reference, it is not tried again: the next rotation moves the archives up, and the one past the last place is overwritten. With maxage, an old archive that cannot be mailed stops the rotation of its log until it can. With dateext, an archive stays, and is tried again at each rotation.

- **`shred`**, **`shredcycles N`**\
  Overwrite a file with [shred(1)](shred.md) before it is removed.

## The log file

- **`create [MODE [OWNER GROUP]]`**, **`create OWNER GROUP`**\
  Create a new log before the postrotate script runs. What is not given stays as it was. Without a MODE that includes the access control list, as [setfacl(1)](setfacl.md) sets it, and the list also goes to archives that are compressed or copied. With a MODE, the new log has the default list of its folder, if there is one.

- **`copy`**, **`copytruncate`**, **`renamecopy`**\
  Copy the log and leave it, copy it and then empty it, or rename it and copy it after the postrotate script. A program can write between the copy and the emptying, and those lines are lost.

- **`su USER GROUP`**\
  Work on the logs with this account's rights, which createolddir uses as well. When root runs the command, a log in a folder that others can write is refused without su.

- **`allowhardlink`**\
  Rotate a log that has several links.

Most of these directives have an opposite that starts with no, such as nocreate and nocompress.

## Scripts

`prerotate, postrotate, firstaction, lastaction,` and `preremove` start a script, which ends at a line that starts with endscript. After that word, the same line can have another directive or the brace that ends the block. `/bin/sh` runs it with the caller's rights.

prerotate and postrotate run for each log, with its name as `$1`. For postrotate, `$2` is the name of the archive. With sharedscripts, they run once for the block, and `$1` is the text before the brace. firstaction and lastaction run once, before and after everything else, if a log is due. lastaction also runs when none of them could be moved. preremove runs before an archive is removed, with its name as `$1`.

A prerotate or firstaction script that fails keeps the logs as they are. An archive whose preremove script fails is kept, like one that cannot be mailed. With sharedscripts, one log that fails a check stops the block before any log is moved. One that fails later is reported, and the scripts and the other steps still run for the logs that were moved.

## Other files

- **`include PATH`**\
  Read a file, or the files of a folder in order.

- **`tabooext [+] LIST`**, **`taboopat [+] LIST`**\
  Ignore files in a folder with these endings, or that match these patterns. With +, add to the list, which starts with the endings of backups and of files that package managers keep.

- **`ignoreduplicates`**\
  Pass over a log that an earlier block names. Otherwise the later block is an error.

## Exit status

0 if all went well, 1 if something was reported, 2 for a wrong option, and 3 if the state file cannot be opened or is locked.

## Limits

SELinux contexts of a log are not given to the new one.

In some cases the reference loses an archive that this command keeps. A plain archive from before compress was set moves up like the others, where the reference writes over it. Old archives with a date are removed after the new one is in place, not before. With rotate 0, all of them are removed, where the reference keeps the newest one. The LOG.tmp that an interrupted run with renamecopy left is renamed like a compressed file that is in the way, where the reference writes over it, and a second such file in the same hour gets a number after its name. A state file with an unknown first line is reported and replaced, so that logs still rotate, but the old one is kept with `.damaged` added to its name, or `.damaged.1` and so on if there is one already. A wrong line in it costs only that entry, not those after it.

As in the reference, the folders on the way to olddir are not checked. When root runs the command without su, an account that can change one of them can lead the archives elsewhere with a link. Use su, or a DIR below folders of root.

The account of su loses the groups of the caller. In the reference it keeps them, so that createolddir can name the group of root there, and not here.

A log that is not a regular file is refused. So is a link for `--log` in a folder that another account can change, which the reference follows. A block with a wrong line is always skipped, also where the reference goes on. include is refused inside a block.

## Related

[cron(8)](cron.md), [gzip(1)](gzip.md), [shred(1)](shred.md)

[Manual page](../../userland/man/pages/man8/logrotate.8) · [All commands](README.md)
