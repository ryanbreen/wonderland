<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/rsyncd.conf.5. Do not edit it by hand. -->

# rsyncd.conf

What rsync serves to other computers, and to whom.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Description](#description) · [Limits](#limits) · [The file](#the-file) · [The whole daemon](#the-whole-daemon) · [A module](#a-module) · [Ways to start](#ways-to-start) · [Files](#files) · [Related](#related)

## Description

`rsync --daemon` reads `/etc/rsyncd.conf`, or the file of `--config`. The file names modules. A module is a folder with a name, and with rules for those who read it or write into it:

```
max connections = 20
log file = /var/log/rsyncd.log

[photos]
    path = /srv/photos
    comment = Pictures for everybody

[backup]
    path = /srv/backup
    read only = no
    uid = backup
    auth users = anna, ben
    secrets file = /etc/rsyncd.secrets
    hosts allow = 192.0.2.0/24
```

`rsync host::` then lists the two, and `rsync -a host::photos/ photos/` copies the first one.

The conversation is not encrypted, and only a password is kept from being read on the way. Between computers that do not trust the network, let ssh carry it. See [Ways to start](#ways-to-start) below.

## Limits

- The original goes on after a parameter that it does not know, and this one does not start.
- As in the original, a max connections of 20 counts connections, and not computers.
- A client can take at most 1 GiB of memory for one thing, also with `--max-alloc`.
- The daemon has no TLS of its own. Put a program such as stunnel ahead of it, or use ssh.

## The file

Each line is a comment that begins with #, the name of a module in brackets, or *parameter* = *value*. A \\ at the end of a line goes on in the next one. The case of the name of a parameter and the blanks in it do not matter, and blanks around a value are not part of it. A yes or no can also be true or false, and 1 or 0.

The lines ahead of the first module are for the daemon as a whole, or are what each module after them begins with. After `[global]` come such lines again. The name of a module can have blanks, and no / or ].

%NAME% in a value is the variable NAME of the environment, and %% is a percent sign. A name that is no variable stays as it is. The daemon sets some for each client: `RSYNC_MODULE_NAME`, `RSYNC_MODULE_PATH`, `RSYNC_HOST_ADDR`, `RSYNC_HOST_NAME`, `RSYNC_USER_NAME`, and `RSYNC_PID`. They count in values that are text, such as path and log file.

`&include` *path* reads another file, whose lines begin with the settings of this place and change nothing after it. `&merge` *path* reads one as if its lines were here. A path that is a folder stands for the files in it, in the order of their names: those that end in `.conf` for the first, and in `.inc` for the second.

The daemon reads the file again for each client, so a change needs no restart. That does not hold for port, address, pid file, socket options, listen backlog, and the limits of new connections, and for nothing at all with daemon chroot, daemon uid, or daemon gid.

A parameter that is not on this page, a value that makes no sense, and a file that is not there stop the daemon at its start, with the name of the file and the line. A client that comes when the file has become wrong is refused, and the log says why.

## The whole daemon

- **`port = number`**\
  Where to listen (873). `--port` counts more.

- **`address = address`**\
  Listen at this address, and not at all of them. `--address` counts more.

- **`motd file = file`**\
  A text that each client gets ahead of anything else.

- **`pid file = file`**\
  A file for the number of the daemon's process. It is locked and goes away at the end, and a second daemon with the same one does not start.

- **`socket options = options`**\
  As `--sockopts`, which counts more.

- **`listen backlog = number`**\
  How many connections can wait to be accepted (128).

- **`max new connections = number`**, **`max new connections per host = number`**\
  How many clients can be there at a time that have not yet told their module, their password, and their options: in all (256), and from one address (64), or for IPv6 from one /64 network. Any more are closed at once, and the log says so. 0 is any number. Behind a proxy only the first one counts. `--dparam` changes them too. This is not in the original.

- **`daemon chroot = folder`**\
  Make this folder the root of the daemon once it listens. All paths of modules begin there.

- **`daemon uid = user`**, **`daemon gid = group`**\
  Give up the rights of root for these once it listens. Then no module can have another user, and none can be a root of its own. The pid file goes away at the end only if this user can write to its folder.

- **`proxy protocol = yes|no`**\
  Each connection begins with a header of the proxy protocol, version 1 or 2, that says whose it is (no). A connection without one ends. Anybody who reaches the port can say any address, so set the next one too.

- **`proxy protocol hosts = hosts`**\
  Who may send such a header, as in hosts allow.

## A module

- **`path = folder`**\
  What the module serves. It must be there. With daemon chroot it is a path below that. For a part /./ in it, see use chroot.

- **`comment = text`**\
  What the list of modules says of it.

- **`list = yes|no`**\
  Whether the list has it (yes). With no, a client that may not come in hears that there is no such module.

- **`read only = yes|no`**\
  Whether nothing can be written (yes).

- **`write only = yes|no`**\
  Whether nothing can be read (no).

- **`max connections = number`**\
  How many clients the module has at a time. 0 is any number, and one below 0 turns the module off (0).

- **`lock file = file`**\
  Where they are counted (`/var/run/rsyncd.lock`). Modules with the same file share their places.

- **`timeout = seconds`**\
  End a connection on which nothing has moved for so long. 0 is never (0). A client can ask for less, and never for more. This rsync tells the other side that it is still there while it reads big files, and the original does not, so a short timeout can end a `--checksum` with that one. In any case a client has 15 seconds to name a module, 60 to give a password, and 30 to say what it wants. The 15 seconds begin with the connection, and looking up its name counts in them.

- **`max verbosity = number`**\
  How many `-v` of a client count (1).

- **`charset = name`**\
  The character set of the names in the module. Clients can use `--iconv` only if this is set.

- **`open noatime = yes|no|unset`**\
  Read files without a change of the time of their last use, never do, or as the client wants (unset).

- **`temp dir = folder`**\
  Where new files are written until they are whole, as with `--temp-dir`.

- **`dont compress = patterns`**\
  With \*, what a client fetches is compressed as little as its method allows, whatever level it asks for. Other patterns have no effect, as in the original.

- **`ignore errors = yes|no`**\
  Whether `--delete` goes on when some files could not be read (no).

- **`ignore nonreadable = yes|no`**\
  Leave out files that the module's user cannot read, without a word (no). For a client that names one, it is not there.

### Users and rights

- **`uid = user`**\
  Who reads and writes for the client if root started the daemon, as a name or a number (nobody).

- **`gid = groups`**\
  The groups of that user, with blanks or commas between them. A \* as the first one is all groups of uid. Without it the group is that of nobody, whoever uid is.

- **`numeric ids = yes|no|unset`**\
  Send owners as numbers only. unset is yes in a module that is a root of its own and has no name converter, and no in others (unset). With yes, a name converter is not asked.

- **`name converter = command`**\
  A program that turns numbers of users and groups into names, and back, for a module that is a root of its own. It gets lines such as `uid 1000`, `gid 100`, `usr anna`, and `grp users`, and answers each with one line, which is empty if it knows nothing. It runs ahead of the root being changed.

- **`fake super = yes|no`**\
  Keep owners, devices, and all modes in an attribute, as with `--fake-super` (no). A backup that needs no root.

- **`incoming chmod = modes`**, **`outgoing chmod = modes`**\
  Change the modes of what a client sends, after all else, or of what it gets, ahead of all else. They are written as for `--chmod`. A file that `--link-dest` finds with another mode than the first one gives is copied, and not linked.

### Who may come in

- **`hosts allow = hosts`**, **`hosts deny = hosts`**\
  Who is let in. A client that is in the first list is let in, one that is in the second is not, and any other is, unless there is only the first list. A host is an address, a network such as 192.0.2.0/24, 192.0.2.0/255.255.255.0, or 2001:db8::/32, or a name, which can have \* and ?. A name counts only if it leads back to the address. A list that has something else in it, such as 192.0.2.0/33 or `@group`, stops the start.

- **`reverse lookup = yes|no`**\
  Look for the names of clients (yes). Without it the log has UNDETERMINED for them, and no pattern for names fits.

- **`forward lookup = yes|no`**\
  Look for the addresses of the names in the two lists, if the client's own name does not fit (yes).

- **`auth users = rules`**\
  Who may come in with a password. Without it, everybody may. Each word is a user, who does not need an account here, or @ and a group of the system. Behind it can stand `:deny`, `:ro`, or `:rw`, which count more than read only. The first word that fits counts, and who fits none is refused: `auth users = joe:deny @staff:rw guest:ro`.

- **`secrets file = file`**\
  The passwords: a line `user:password` for each user, and `@group:password` for each group. Lines with a # at their start do not count. It is read again for each client, before any right is given up.

- **`strict modes = yes|no`**\
  Whether that file must not be open to others, and has to belong to root if root started the daemon (yes).

- **`auth digest = name`**\
  The one digest for passwords: sha512, sha256, sha1, md5, or md4. Without it the client chooses. The digest does not make a weak password strong: who hears a login can try passwords on it.

A client that is refused hears nothing of the module, and not whether the user or the password was wrong. The log says it.

### What a client may ask for

- **`refuse options = words`**\
  Options that a client may not have, with their long names or letters, and with \* and ? in them. An option that needs a refused one, as each form of deleting needs delete, is refused as well. So is one that stands for several, such as `-a` or `-D`, if one of them is refused. A word with ! ahead takes back what stood before it:

```
refuse options = c delete
refuse options = delete-* !delete-during
refuse options = * !a !v !z
```

`--copy-devices` and `--write-devices` need a word such as !write-devices. No word allows an option that is only for the start of a program or for files outside of the module, such as `--log-file` and `--insecure-links`. An option that this rsync does not know is refused.

### What it sees

- **`filter = rules`**, **`include = patterns`**, **`exclude = patterns`**\
  What is hidden, as for the options of the same names, with blanks between the rules. A / at the start is the module's folder.

- **`include from = file`**, **`exclude from = file`**\
  The same from a file. It is read ahead of all else, so it can be outside of the module.

They count in this order: filter, include from, include, exclude from, and exclude. The first rule that fits a name decides. For a client that reads, a hidden file is not there. For one that writes, it is refused with a message, and it is not deleted. What is in a hidden folder is hidden too, also by its own name. Rules of the client come after these.

A filter such as `filter = :e .rules` takes the rules of the file `.rules` in each folder, at the place where it stands in that order. The daemon reads them itself, whatever the client asks for. The e hides these files as well: without it, a client that can write to the module can change them. While one of them cannot be read, or has a wrong line, all in its folder is hidden, and the log says why.

### The wall

Whatever a client says, it reaches nothing outside of the folder of the module. A path of its own cannot climb out with .., and a symbolic link that leads out of the module leads nowhere, whoever made it, and also if a folder becomes one while files are copied. That holds for sources, the destination, the folders of `--backup-dir`, `--partial-dir`, `--temp-dir`, `--link-dest`, `--copy-dest`, and `--compare-dest`, for `--files-from`, and for files with rules.

- **`use chroot = yes|no|unset`**\
  Whether the module's folder becomes the root of the process as well, which needs root. unset does it if it can, and says in the log if not (unset). In the path /srv/./photos, /srv becomes the root, and the client sees only what is in /srv/photos. Links that begin with / then begin at that root.

- **`munge symlinks = yes|no|unset`**\
  Put /rsyncd-munged/ ahead of the target of each link that comes, and take it away as it goes, so that no program here follows it. unset is yes, except in a module that is all of its own root (unset). A module that has a folder /rsyncd-munged/ in the system's root is refused, as the links would lead there. With no, links come as they are, but a / at the start and each .. that would leave the module are cut off.

- **`insecure links = yes|no`**\
  Follow links in the module also if neither root nor the module's user made them (no). They still do not lead out of it.

### Programs

- **`early exec = command`**\
  Run this once the client may come in, before its options are known. What the client gives with `--early-input` is its standard input. If it fails, the client is refused.

- **`pre-xfer exec = command`**\
  Run this ahead of the copy. If it fails, the client is refused, and gets what the command printed.

- **`post-xfer exec = command`**\
  Run this at the end of the connection, whatever its status is.

The commands go to a shell, `RSYNC_SHELL` of the daemon's environment or `/bin/sh`, as the user that started the daemon. They have the variables above. The second one also has the client's words, in `RSYNC_REQUEST` the module and the paths, and in `RSYNC_ARG0`, `RSYNC_ARG1`, and so on each word. The last one has `RSYNC_EXIT_STATUS`, and `RSYNC_RAW_STATUS` as wait(2) gives it. Use them as `"$RSYNC_REQUEST"`, in quotes: a client chooses what is in them. %NAME% puts a text into the command itself, so it is refused if it has a character with a meaning for the shell. With `RSYNC_NO_XFER_EXEC` in the daemon's environment no command runs.

### The log

- **`log file = file`**\
  Where the log goes. Without it, and if it cannot be written, it goes to the system's log. A module can have its own. `--log-file` counts more.

- **`syslog facility = name`**, **`syslog tag = text`**\
  How the lines are marked there (daemon, rsyncd).

- **`transfer logging = yes|no`**\
  Write a line for each file (no). A file that is received is written down when it has its last name.

- **`log format = format`**\
  That line, with the letters of `--out-format`, and with %a for the client's address, %h for its name, %u for its user, %m for the module, and %P for the module's path (%o %h \[%a] %m (%u) %f %l).

Control characters of names and of what clients say are written as \\# and three octal digits, so no client can write a line of its own.

## Ways to start

- **`As a service`**\
  `rsync --daemon` goes to the background and listens, and with `--no-detach` it stays in front. SIGTERM ends it, and lets those that are being served finish. If the port is taken for IPv4 or IPv6 alone, the daemon says so and serves the other one. The unit rsync.service for systemd is in the source folder of rsync. Nothing turns it on by itself.

- **`For one connection`**\
  If standard input is a socket, only the client at its other end is served, as from inetd or from a socket of systemd with `Accept=yes`:

  ```sh
  rsync stream tcp nowait root /usr/bin/rsync rsync --daemon
  ```

- **`Over ssh`**\
  With `rsync -e ssh user@host::module/`, the user's own rsync serves the user's own rsyncd.conf in the home folder, or `/etc/rsyncd.conf` for root. No port and no service is needed. A key can be held to that one use, in `authorized_keys`:

  ```
  command="rsync --server --daemon .",restrict ssh-ed25519 ...
  ```

If root starts the daemon, it opens the port and what is outside of the module, and then gives up root for each client. The order is the root, the groups, and the user, and it makes sure that nothing of them is left.

One command copies from one module. Sources in two of them need two commands.

## Files

`/etc/rsyncd.conf`, `/etc/rsyncd.secrets`, `/var/run/rsyncd.lock`

## Related

[rsync(1)](rsync.md), [sshd\_config(5)](sshd_config.5.md), [inetd.conf(5)](inetd.conf.5.md)

[Manual page](../../userland/man/pages/man5/rsyncd.conf.5) · [All commands](README.md)
