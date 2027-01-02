<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/sudoers.5. Do not edit it by hand. -->

# sudoers

The sudo policy.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Description](#description) · [Rules](#rules) · [Aliases](#aliases) · [Defaults](#defaults) · [Session logs](#session-logs) · [Includes](#includes) · [Mistakes](#mistakes) · [Limits](#limits) · [Files](#files) · [Related](#related)

## Examples

```
# Members of wheel may do everything.
%wheel ALL=(ALL:ALL) ALL
# The operators may look at two logs on the web servers.
User_Alias OPERATORS = ub, uc
Host_Alias WEB = www*, mirror.example.org
Cmnd_Alias LOGS = /bin/cat /var/log/web, /bin/cat /var/log/web.1
OPERATORS WEB = NOPASSWD: LOGS
# ua restarts one service, without a password.
ua ALL=(root) NOPASSWD: /usr/sbin/svc restart web
# The group ops runs the programs of one directory as the user www.
%ops ALL=(www) /srv/www/bin/
# ub runs a report for at most ten minutes, in the home directory of www.
ub ALL=(www) CWD=~ TIMEOUT=10m /usr/local/bin/report
# ub may list the packages of an image.
ub ALL=(root) CHROOT=/srv/image /usr/bin/dpkg -l
# The screen of what the operators do is logged, but not that of cat.
Defaults:OPERATORS log_output, !log_stdout
Defaults!/bin/cat !log_output
# uc may look at any log below /var/log, but not outside it.
uc ALL=(root) /usr/bin/tail ^-n [0-9]+ /var/log/[a-z]+\.log$
```

## Description

`/etc/sudoers` tells [sudo(8)](sudo.md) who may run what, and as whom. Change it with [visudo(8)](visudo.md), which checks it first.

Each line is a rule, an alias, a Defaults entry, or an include. A backslash at the end of a line continues it. A number sign starts a comment, except before a number that is a user ID and in #include and #includedir. A backslash takes away the special meaning of the next character.

Every file and include directory has to belong to user 0, must not be writable by others, and may be writable by its group only if that is group 0. If `/etc/sudoers` is not so, sudo refuses everyone. Another one that is not so is named and left out, and the other files count. [Mistakes](#mistakes) below says what an error in a file does.

## Rules

```
USERS HOSTS = [(RUNAS)] [OPTION=VALUE]... [TAG:]... COMMAND [, ...]
    [: HOSTS = ...]
```

When several rules match, the last one decides. So general rules come first, and exceptions follow them.

- **`USERS`**\
  A list, separated by commas, of user names, #UID, %GROUP, %#GID, +NETGROUP, `User_Alias` names, and ALL. An exclamation mark before a member excludes it, and the last member that matches decides. The case of ASCII letters does not count in names, unless a setting says so. Double quotes can hold a name with special characters, and \\xHH in a name is the byte with that hexadecimal number.

  A netgroup is a line NAME (HOST,USER,DOMAIN)... in `/etc/netgroup`, which can also have the names of other netgroups. An empty field means anyone. A list of users asks only for the USER, in this case and no other, and a list of hosts only for the HOST. DOMAIN counts if this machine has an NIS domain. sudo reads the file if the netgroup line of `/etc/nsswitch.conf` has files, or if there is no such line. Debian's own file has only nis there, which without an NIS domain has no netgroups. [Limits](#limits) says what happens with other services, and with a name that is not there.

- **`HOSTS`**\
  The machines that the rule is for, so that several can share one policy: a list of host names, +NETGROUP, `Host_Alias` names, and ALL. A name without a period is compared with the host name up to its first period, and one with a period with all of it, which the setting fqdn describes. The case of letters does not count, and \*, ?, and \[...] are patterns. A colon after the commands starts another host list for the same users.

  sudo does not ask a name server for the full name of the machine, as the original does. When `/etc/hosts` does not have it, a name with a period that could be that of this machine is in doubt, such as db1.example.com and `*.example.com` on a machine that is called db1. sudo then judges the whole policy more than once: as if this machine had none of these names, and as if it had each full name that the policy tells apart. It runs a command only if the rules allow it each time. So ALL, !db1.example.com alone allows nothing on db1.

  If different rules allow the command, what each of them asks for counts: PASSWD, NOEXEC, and the other tags that take something away, the shorter TIMEOUT, and the digests of each rule. Rules that name different directories with CWD, or not the same one with CHROOT, allow nothing together. Of a Defaults entry for a name in doubt, only what takes something away counts: a flag such as noexec, authenticate, or !setenv, and a lower `command_timeout`. sudo `-l` does not list a rule in doubt. sudo names each name in doubt at every call. A policy that tells more than 4096 combinations of such names apart is not judged: sudo then refuses every command to which they matter. To settle all this, put the full name into `/etc/hosts`.

  An IPv4 or IPv6 address is this machine when one of its network interfaces has that address, or is in the network of that address, as in 192.0.2.0 with the interface's own mask. ADDRESS/BITS and ADDRESS/MASK, such as 192.0.2.0/24, 192.0.2.0/255.255.255.0, and 2001:db8::/32, are networks, and match when an interface that is up has an address there. The loopback interface does not count. An address that is not correct, and a mask without any bits, are errors. The original takes them and then never matches, or always. With sudo `-l` `-h`, the addresses are still those of this machine, as in the original.

- **`RUNAS`**\
  The users that `-u` may name, and behind a colon the groups that `-g` may name. (ub) allows the user ub. (ub:adm) also allows the group adm. (`:adm`) allows the caller's own user with the group adm. (ALL:ALL) allows everything. With `-g` alone the command keeps the caller's own user, so a list of users has to name the caller too. `Runas_Alias` names can stand in both lists, and +NETGROUP in that of the users. Without a RUNAS the user is that of `runas_default`, which is root unless a setting changes it. It applies to the commands behind it too, until the next one.

- **`OPTION`**\
  An option applies to the commands behind it too, until the same one comes again.

  CHROOT is the root directory of the command, in the same forms as CWD, where \* is the one that the caller names with sudo `-R`, or else the usual one. It takes the place of the runchroot setting. The command starts in the top of that directory, unless CWD, `-D`, or `-i` names another place in it. sudo looks for the command below the root directory, and a path in the rule is one there, with the symbolic links that are there. If there is no such file, the rule is still for the path, so that an exclusion holds, and the command is not found. Whoever may choose the root directory with \* can put any program at any path, so such a rule gives as much as ALL, whatever commands it names. Nor is another root directory a jail: a program with the rights of root can leave it.

  CWD is the directory in which the command runs: an absolute path, one that starts with \~ or \~USER for a home directory, or \* for the one that the caller names with sudo `-D`, or else is in. It takes the place of the runcwd setting.

  TIMEOUT ends the command after a time: a number of seconds, or numbers with the units d, h, m, and s in this order, as in 1h30m. It takes the place of the `command_timeout` setting, and 0 leaves the time to that. The command gets SIGHUP and SIGTERM, and two seconds later SIGKILL. The option `-T` in [sudo(8)](sudo.md) says which programs that reaches.

  NOTBEFORE and NOTAFTER are the times from which and until which the rule counts, in the form YYYYMMDDHHMMSS, where the seconds, or the minutes too, may be absent. A Z behind it means UTC, +HHMM or `-HHMM` names a time zone, and without either the time is that of the machine.

- **`TAG`**\
  NOPASSWD runs the command without a password, and PASSWD asks for one. SETENV lets the caller choose the environment, with sudo `-E`, with `--preserve-env`, or with `VAR=VALUE`, and NOSETENV does not. A tag applies to the commands behind it too, until its opposite.

  NOEXEC keeps the command from starting other programs, and EXEC does not. The system refuses each attempt, also one of a program that is linked statically, which the original's library cannot stop. Shells, and editors that start one, then cannot run anything but themselves. This works on Linux and Breenix only. Elsewhere sudo refuses to run a command that has the tag.

  FOLLOW lets sudoedit edit a file through a symbolic link, and NOFOLLOW does not. MAIL mails a record of each call that the rule decides, as `mail_all_cmnds` does, and NOMAIL mails none of them.

  `LOG_INPUT` logs what the command reads, and `LOG_OUTPUT` what it writes, as [Session logs](#session-logs) says. They take the place of the settings `log_input` and `log_output` and of those for single streams. `NOLOG_INPUT` and `NOLOG_OUTPUT` log nothing of the kind.

  NOINTERCEPT is accepted and changes nothing, because sudo here does not intercept what a command starts.

- **`COMMAND`**\
  One of the following:

  - **`ALL`**\
    Every command. It implies SETENV.

  - **`/path/command`**\
    This command with any arguments.

  - **`/path/command ARGUMENTS`**\
    This command with exactly these arguments, joined by single spaces.

  - **`/path/command ""`**\
    This command without arguments.

  - **`/path/directory/`**\
    Any command directly in this directory.

  - **`^EXPRESSION$ ARGUMENTS`**\
    Any command whose path matches this extended regular expression, as in `^/usr/bin/(id|who)$`. It ends at the first \$ with a blank, a comma, or the end of the line behind it. The arguments may be such an expression too, for a path of either form, and so may the files behind sudoedit. (?i) after the ^ leaves the case of letters out of it. The next paragraphs say which path counts. When an expression takes too many steps to compare, which only one with a back-reference such as \\1 can do, sudo refuses the call and names the line.

    A command can have two paths, the one that the caller typed or that PATH gave, and the one without symbolic links in its directory. To allow a command, an expression has to match the second one. To take something away, with an exclamation mark, with a tag such as NOEXEC or PASSWD, or with a Defaults entry, it can match either. So where `/bin` is a link to `/usr/bin`, `!^/bin/sh$` stops sudo `/bin/sh`, and `^/bin/sh$` allows nothing. sudo judges the policy once by the second path alone and once by both, runs the command only if the rules allow it each time, and then takes what each rule asks for, as HOSTS describes. The original also allows a command by the path as it was typed.

    `!^/bin/sh$` does not stop sudo `/usr/bin/sh`, here or in the original. `/bin/sh` without an expression stands for both paths. A pattern in the name of a directory, as in /b\*/sh, is compared as an expression is.

  - **`sha256:DIGEST /path/command`**\
    This command as long as its file has the digest, in hexadecimal or in base64. sha224, sha384, and sha512 work too, and several digests with commas between them mean any one of these. ALL, a directory, a pattern, and an expression can follow as well. sudo checks the file again just before it runs it, and then runs the file that it checked, as the setting fdexec says.

  - **`list`**\
    Listing the rules of the users in RUNAS with `-l` and `-U`. ALL allows this too.

  - **`sudoedit`**\
    Editing any file with sudoedit, or with sudo `-e`. ALL allows this too. It does not allow a program of that name.

  - **`sudoedit /path/file ...`**\
    Editing exactly these files, in this order. The same patterns work as in the path of a command, and \*, ?, and \[...] do not match a slash, nor the names . and .. here.

  - **`NAME`**\
    The commands of this `Cmnd_Alias`.

A path and the arguments can have shell patterns: \*, ?, and \[...]. In a path they do not match a slash. In the arguments they match any character, spaces included, so a pattern there can allow more than it seems to.

What a pattern or an expression covers does not depend on the locale of the caller. Each is read twice, once with the characters of UTF-8 and once byte by byte, and one match is enough. So ? stands for one letter with an accent, and also for each of its two bytes. The original reads them as `sudoers_locale` says, which is byte by byte unless that setting is there.

An exclamation mark before a command forbids it. This does not confine a user who may run other commands, since a copy of the command under another name is allowed. List what is allowed instead.

A comma, colon, equals sign, number sign, or backslash in a command needs a backslash before it, and a blank in a path does too. A backslash in front of any other character is an error in a path, and so it is in the arguments, except in front of the characters of patterns.

## Aliases

```
User_Alias NAME = USER [, USER]... [: NAME = ...]
Runas_Alias NAME = USER [, USER]...
Host_Alias NAME = HOST [, HOST]...
Cmnd_Alias NAME = COMMAND [, COMMAND]...
```

An alias gives a list a name, which other lists of that kind can use, also in front of the definition and in another file. A name starts with a capital letter, and has capital letters, digits, and underscores. The last member that matches is the answer of the alias, and an exclamation mark before the name turns that answer around. Each kind has names of its own. `Cmd_Alias` is `Cmnd_Alias`.

A name that nobody defines, a name defined twice, and an alias that contains itself are errors, and then sudo refuses everyone. The original sudo goes on, and such a name matches nothing. In ALL, !NAME it then allows what NAME was to forbid.

## Defaults

```
Defaults SETTING [, SETTING]...
Defaults@HOSTS SETTING...
Defaults:USERS SETTING...
Defaults>RUNAS SETTING...
Defaults!COMMANDS SETTING...
```

Without a mark, the settings are for everyone. With one, they are for some hosts, callers, target users, or commands. The commands there have no arguments, but a `Cmnd_Alias` may. The entries apply in their order, and those for commands come after all others. Those for commands hold when sudo runs the command, also for whose password it asks and for the target. They do not hold for `-l` and `-v`, as in the original.

NAME turns a setting on, and !NAME turns it off. `NAME=VALUE` gives it a value. For a list, += adds words, and -= removes them. Put a value with spaces in double quotes.

- **`env_reset`**\
  Start commands with a fresh environment. On by default. Off, sudo removes only the variables that are known to be dangerous.

- **`env_keep`**\
  The variables that a fresh environment keeps from the caller. An asterisk matches any characters. The default is COLORS, DISPLAY, `DPKG_COLORS`, HOSTNAME, KRB5CCNAME, `LS_COLORS`, PATH, PS1, PS2, XAUTHORITY, XAUTHORIZATION, and `XDG_CURRENT_DESKTOP`. It keeps those of `env_check` as well. A value that could direct a program to a file of the caller's choice is dropped from the language, terminal, and time zone variables.

- **`env_file`**, **`restricted_env_file`**\
  A file of variables, one `NAME=VALUE` on each line, with export in front or without, and with one pair of quotation marks around the value or without. A number sign starts a comment. The command gets each one that it does not have yet. It always has a TERM: the caller's, or unknown. Those of `restricted_env_file` have to pass `env_keep` or `env_check` as the caller's do. The file has to belong to root and must not be writable by others, or sudo says so and goes on without it. The original takes any file. None by default.

- **`env_check`**\
  Variables that sudo removes when their value has a percent sign or a slash. Otherwise a fresh environment keeps them, as those of `env_keep`. The default is COLORTERM, LANG, LANGUAGE, `LC_*`, LINGUAS, TERM, and TZ. TZ has checks of its own. A function that a shell has put into the environment stays out, where the original lets one through that `env_check` names.

- **`env_delete`**\
  Variables that sudo removes from an environment that is not fresh. The default has those that change what a program loads or runs, such as `LD_*` and PYTHON\*.

- **`always_set_home`**, **`set_home`**\
  Set HOME to the target's home directory, as `-H` does: for every command, or with `-s` only. A fresh environment has that HOME anyway, unless `env_keep` names it. Off by default.

- **`set_logname`**\
  Set LOGNAME and USER to the target's name. On by default. Off, they are the caller's, except with `-i`.

- **`secure_path`**\
  Directories separated by colons. sudo looks for commands there, and gives commands this PATH. It has no effect for the members of `exempt_group`. While it is set, a caller without SETENV cannot name PATH on the command line.

- **`ignore_dot`**\
  Do not run a command that only the current directory in PATH has. Off by default.

- **`path_info`**\
  Tell callers that a command does not exist. On by default. They hear it after the password, if some rule is for them. Off, those who may not run a command of that name get the usual refusal, so nobody can look for files with sudo.

- **`setenv`**\
  Let every caller choose the environment, as the SETENV tag does. Off by default.

- **`use_pty`**\
  Run the command on a pseudo-terminal of its own, when the caller has a terminal. The command then cannot push input into the caller's terminal, and nothing that it leaves in the background keeps that terminal. [sudo(8)](sudo.md) describes this under TERMINALS. On by default, except on Breenix, where no command can push input into a terminal. There, set it to keep background commands away from the caller's terminal.

- **`authenticate`**\
  Ask for a password where a rule has neither the PASSWD nor the NOPASSWD tag. On by default. Off, `-l` and `-v` ask for none either.

- **`requiretty`**\
  Refuse a caller without a terminal, such as a job of [cron(8)](cron.md). Off by default.

- **`shell_noargs`**\
  Start a shell, as `-s` does, when sudo has no command. It can be for a target, a host, or the shell itself, as other settings can. Off by default.

- **`runas_check_shell`**\
  Refuse a target whose login shell is not in `/etc/shells`. Off by default.

- **`fqdn`**\
  Use the full name of this machine, which is the first name on its line in `/etc/hosts`. On by default. Off, or without such a line, the name is the one that [hostname(1)](hostname.md) shows. The original asks the name servers too. If `/etc/hosts` does not have the machine, sudo asks them only whether they know its name, says when they do not, to [syslogd(8)](syslogd.md) and by mail too, and goes on. HOSTS says what becomes of a rule that needs a full name that is not known. With this setting off, the short name is all there is, and names with a period then match nothing, as in the original.

- **`case_insensitive_user`**, **`case_insensitive_group`**\
  Take no account of the case of ASCII letters in the names of users, and of groups. On by default.

- **`root_sudo`**\
  Let root use sudo. On by default. Turning it off protects nothing.

- **`runas_default`**\
  The target where the caller names none, and that of a rule without RUNAS. The default is root. A user ID needs quotation marks or a backslash, as in "#1000", because # starts a comment. For a user who does not exist the target is root, but a rule without RUNAS then allows nothing.

- **`preserve_groups`**\
  Keep the caller's supplementary groups, as `-P` does. Off by default.

- **`umask`**\
  The permission bits, in octal, that new files of the command lack, in addition to those of the caller's umask. The default is 0022. Without the setting, and for a command but not for sudoedit, UMASK of `/etc/login.defs` replaces the result, as [su(1)](su.md) says. !umask and 0777 leave the caller's umask as it is, where the original lets UMASK replace it, or a group of the user's own change it. Where the setting and the caller's umask add up to 0777, that is the umask, and new files have no permissions; the original uses the caller's umask alone then.

- **`umask_override`**\
  Use the umask setting alone. Off by default.

- **`runchroot`**\
  The root directory of commands, in the form of the option CHROOT. By default it is the usual one. In a Defaults entry for some commands, the command has to be one of them in both root directories. If it cannot be told which root directory a command has, it does not run.

- **`netgroup_tuple`**\
  A user is in a netgroup only if one of its triples has both the user and this host, and so is a host. Off by default: then a triple is asked for the one or the other. If the triple has a longer form of the host's name, and the full name of the host is not known, the policy is refused.

- **`use_netgroups`**\
  Look for netgroups. On by default. Off, nobody is in one. This setting and `netgroup_tuple` count for the rules and for the Defaults entries behind them. An entry for a target or for a command cannot have them, and refuses the policy.

- **`runcwd`**\
  Where commands run, in the form of the option CWD. By default that is the directory of the caller, and with `-i` the target's home. If a directory that is set cannot be entered, the command does not run. A home that `-i` cannot enter only gets a message, and the command runs in the caller's directory.

- **`admin_flag`**\
  The empty file that sudo makes, with the caller's rights, when it first does something for a member of the group sudo or admin. Debian's bash explains sudo to those who have no such file. It is an absolute path, or one that starts with \~/ for the caller's home, and the default is `~/.sudo_as_admin_successful`. Turned off, sudo makes none.

- **`command_timeout`**\
  The time after which a command ends, in the form of the option TIMEOUT. The default is 0, which has no end.

- **`user_command_timeouts`**\
  Let callers choose the time with `-T`. They can only make it shorter than that of the policy. Off by default.

- **`rlimit_as`**, **`rlimit_core`**, **`rlimit_cpu`**, **`rlimit_data`**, **`rlimit_fsize`**, **`rlimit_locks`**, **`rlimit_memlock`**, **`rlimit_nofile`**, **`rlimit_nproc`**, **`rlimit_rss`**, **`rlimit_stack`**\
  Resource limits for commands, as in setrlimit(2): one number, or a soft and a hard one with a comma between them, all in quotation marks. infinity is no limit, and user is the caller's limit, whatever [limits.conf(5)](limits.conf.5.md) says. With default, or an exclamation mark before the setting, the limit of [limits.conf(5)](limits.conf.5.md) for the user who runs the command holds, or the caller's if that has none. This is the default for all but `rlimit_core`, which is 0. When the system refuses a limit, for example because sudo has no right to raise one in a container, the caller's hard limit is the most. If [limits.conf(5)](limits.conf.5.md) has a lower one that sudo cannot raise either, that one stays, and sudo says so and runs the command. Linux and Breenix take the limits `rlimit_locks` and `rlimit_rss`, but hold no program to them. On other systems [Limits](#limits) holds for these two and for `rlimit_memlock`.

- **`listpw`**, **`verifypw`**\
  When `-l`, or `-v`, asks for a password: always, never, any (not if one of the caller's commands needs none), or all (not if none of them needs one, nor if the caller has no command). The defaults are any for `-l`, and all for `-v`.

- **`passprompt`**\
  The question for the password, with the escapes of sudo `-p`. That option and `SUDO_PROMPT` come first.

- **`badpass_message`**\
  What sudo says after a wrong password. The default is Sorry, try again.

- **`insults`**\
  Say something rude instead. The texts are our own. Off by default.

- **`authfail_message`**\
  What sudo says when it gives up asking. %d is the number of wrong passwords, and %% is a percent sign.

- **`cmddenial_message`**\
  A line for callers behind the refusal of a command. None by default.

- **`pwfeedback`**\
  Show an asterisk for each byte of a password as it is typed. Off by default, because it tells onlookers the length.

- **`visiblepw`**\
  Read a password from standard input when there is no terminal, where nothing can hide it. Off by default.

- **`lecture`**\
  When sudo shows a short lecture before it asks for a password: never, once, until the caller has given the right password after it, or always. The default is never. In the original it is once. lecture alone means once, and !lecture never.

- **`lecture_file`**\
  A file whose text takes the place of the lecture. If it is not there, the lecture is the usual one. None by default.

- **`lecture_status_dir`**\
  The directory in which sudo notes who has had the lecture. It, and every directory above it, must be root's alone to change. The default is `/var/lib/sudo/lectured`.

- **`noexec`**\
  Run every command as with the NOEXEC tag, unless a rule has EXEC. Off by default.

- **`sudoedit_checkdir`**\
  Let sudoedit refuse a file in a directory that the caller can write or owns. On by default. Turning it off lets callers make sudoedit write to any file that the target can write.

- **`sudoedit_follow`**\
  Let sudoedit follow symbolic links, as the FOLLOW tag does. Off by default.

- **`closefrom`**\
  The lowest descriptor that sudo closes before a command. It is at least 3, the default, because a command always keeps its standard streams. The original accepts less, and then closes them.

- **`closefrom_override`**\
  Let callers choose the lowest descriptor with `-C`. Off by default.

- **`fdexec`**\
  Which commands run from the file that sudo has open, so that nobody can put another one in its place: `digest_only`, those with a digest, always, or never. The default is `digest_only`. The interpreter of a script then reads it as `/dev/fd/NUMBER`.

- **`syslog`**\
  The facility of the messages to [syslogd(8)](syslogd.md): auth, authpriv, daemon, user, or local0 to local7. The default is authpriv. !syslog sends none.

- **`syslog_goodpri`**, **`syslog_badpri`**\
  The priority of a message about a command that runs, and about one that is refused: emerg, alert, crit, err, warning, notice, info, debug, or none, which sends no such message. The defaults are notice and alert.

- **`syslog_maxlen`**\
  The length at which a message to syslogd is split into several. 0 does not split. The default is 960.

- **`syslog_pid`**\
  Put the process ID in these messages. Off by default.

- **`log_allowed`**, **`log_denied`**\
  Send a message to syslogd, and write a record to the log file, about calls that are allowed, and about those that are refused. On by default. RECORDS in [sudo(8)](sudo.md) has the exceptions. The authentication log has all of them in any case.

- **`log_exit_status`**\
  Record how a command ended too, to syslogd and in the log file, as SIGNAL and EXIT, also with `!log_allowed`. Off by default.

- **`mail_always`**\
  Mail a record of every call, and of the end of each command. As in the original, what is mailed goes into the log file too, if syslogd is asked as well. Off by default.

- **`mail_all_cmnds`**\
  Mail a record of every command that a caller runs, or tries to run. Off by default.

- **`mail_no_user`**\
  Mail a record when a caller without any rule uses sudo. On by default.

- **`mail_no_host`**\
  Mail a record when a caller has rules, but none for this machine. Off by default.

- **`mail_no_perms`**\
  Mail a record when no rule allows the command. Off by default.

- **`mail_badpass`**\
  Mail a record when a caller does not give the right password. Off by default.

- **`mailerpath`**\
  The program that takes the mail, with a message on its standard input. The default is `/usr/sbin/sendmail`. If it does not exist, or with !mailerpath, nothing is mailed. It runs as the caller, as in the original, but with a fresh environment, in the directory /, and in a session of its own. sudo does not wait for it. A caller can stop it, so the mail is a notice and not evidence. The authentication log is.

- **`mailerflags`**\
  Its arguments. The default is `-t`.

- **`mailto`**, **`mailfrom`**\
  Whom the mail is to, root by default, and whom it is from, the caller by default. !mailto mails nothing.

- **`mailsub`**\
  The subject. %h is the host name, which fqdn describes, %u is the caller, and %% is a percent sign. The default is \*\*\* SECURITY information for %h \*\*\*.

- **`logfile`**\
  A file for a second record of each command, and of each that sudo refuses, with the time, the caller, the directory, the target, and the command as the caller or the rule names it, as RECORDS in [sudo(8)](sudo.md) says. sudo creates it with mode 0600. If it cannot be written, sudo says so, and `ignore_logfile_errors` says whether it goes on. The first record is that in the authentication log, which no setting turns off. White space in a word is put in quotes, and a control character becomes # and three octal digits, as a semicolon does in the reason of a refusal, so nothing that a caller types looks like another field or record. None by default.

- **`ignore_logfile_errors`**\
  Run commands although the log file cannot be written. On by default.

- **`log_host`**, **`log_year`**\
  Put the host name, or the year, in the records of the log file. Off by default.

- **`loglinelen`**\
  The width at which lines of the log file are broken. 0 does not break them. The default is 80.

- **`timestamp_timeout`**\
  The minutes for which a password is remembered. A fraction such as 2.5 is possible. 0 asks every time, and a negative number remembers until the system restarts. The default is 5.

- **`timestamp_type`**\
  Which later calls of sudo a password is remembered for: tty, those in the same terminal session, or without a terminal those of the same parent process; ppid, those of the same parent process; or global, all calls of the user. The default is tty. `!tty_tickets` is the older name for global, and `tty_tickets` for tty.

- **`rootpw`**, **`runaspw`**, **`targetpw`**\
  Ask for the password of root, of the user that `runas_default` names, or of the target, in place of the caller's. If more than one is on, the first in this order counts. What is remembered is remembered for that password only. `-l` always asks for the caller's own. All are off by default.

- **`exempt_group`**\
  A group whose members sudo asks for no password, and who keep their own PATH. None by default.

- **`passwd_tries`**\
  The tries that a caller has to give the password. The default is 3.

- **`passwd_timeout`**\
  The minutes that sudo waits for a password, up to 1440. 0 waits without end. The default is 5.

- **`editor`**\
  The editors that visudo may use, as absolute paths separated by colons. The first that exists is also the one of a caller of sudoedit who names none. The default is `/usr/bin/editor:/bin/vi`.

- **`env_editor`**\
  Let visudo use the editor that the environment names. On by default.

- **`ignore_unknown_defaults`**\
  Say nothing about settings that this page does not know. Off by default.

These settings are about the rules in [pam.d(5)](pam.d.5.md), and mean something only on a Linux or Breenix system that has such rules.

- **`pam_service`**, **`pam_login_service`**, **`pam_askpass_service`**\
  The services whose rules count: for a command (sudo), for `-i` (sudo-i), and for a password from the program of `-A` (that of `pam_service`). On other systems sudo refuses a policy with other names than these.

- **`pam_acct_mgmt`**, **`pam_setcred`**, **`pam_session`**\
  Ask the rules whether the account may be used, have them give the credentials, and open a session for the command. On by default.

- **`pam_ruser`**, **`pam_rhost`**\
  Tell the modules the name of the caller as the remote user (on by default), and the name of this machine as the remote host (off by default).

- **`pam_silent`**\
  Show no texts of the modules but their questions. On by default.

The following settings are accepted and change nothing. Some say what is so in any case, such as those for SELinux. The others are details of log servers and of intercepting, none of which sudo has here, or have no effect in the original on Linux either: `always_query_group_plugin`, `fast_glob`, `ignore_audit_errors`, `ignore_local_sudoers`, `intercept_allow_setid`, `intercept_authenticate`, `intercept_type`, `intercept_verify`, limitprivs, `log_server_cabundle`, `log_server_keepalive`, `log_server_peer_cert`, `log_server_peer_key`, `log_server_timeout`, `log_server_verify`, `long_otp_prompt`, `match_group_by_gid`, `noninteractive_auth`, `passprompt_override`, privs, selinux, and `use_loginclass`.

## Session logs

sudo can keep what a command reads and writes, and when, in a directory for each command. [sudoreplay(8)](sudoreplay.md) lists and plays these logs, and those of the original. The record of the command in the authentication log and in logfile gets the ID of its log as TSID.

sudo stays behind while a command is logged, as [sudo(8)](sudo.md) says under TERMINALS. A command in a terminal then runs on a new pseudo-terminal, also with `use_pty` off. What it reads from or writes to a file or a pipe goes through sudo, and the command itself has a pipe there. When sudo cannot write what came out of it, for example to a full disk, it says so, and its status is 1. When nobody reads its output from a pipe any more, the command finds out at its next write, and if there is none, its own status counts. If sudo has no terminal and does not lead its process group, as in a pipeline of a script, the command gets the signal PIPE right away. Both are as in the original. sudo reads ahead, so the log of stdin can have more than the command read. If stdin is a file, the next program goes on where the command stopped, as in a loop of the shell over the lines of a file. What sudo has taken from a pipe is gone, as in the original, so give a command that needs no input `</dev/null` there. When sudo cannot make a log, or start what writes it, the command does not run. When it cannot write the log any more, for example on a full disk, it ends the command. For sudoedit, the log is that of the editor.

- **`log_input`**, **`log_output`**\
  Log what a command reads: ttyin and stdin. Log what it writes: ttyout, stdout, and stderr. Off by default. `log_output` also keeps what the terminal echoes, so typed text can be in it too.

- **`log_ttyin`**, **`log_stdin`**, **`log_ttyout`**, **`log_stdout`**, **`log_stderr`**\
  Log one stream. ttyin and ttyout are the keyboard and the screen of the command. The others are its standard streams that are no terminal. A later `log_input` or `log_output` counts for all of its streams.

- **`log_passwords`**\
  Put passwords that are typed at the terminal into the log of ttyin. On by default. With `!log_passwords`, what is typed becomes stars, up to the end of the typed line, if the last piece of output, the last whole line, or what came after that line has a question for a password. A question that comes in pieces counts too, which the original does not see. That is only a guess at what a password is.

- **`passprompt_regex`**\
  The questions for a password that `!log_passwords` looks for: a list of extended regular expressions, to which += adds one and from which -= takes one. (?i) in front of one leaves the case of letters out of it. The default is \[Pp]assword\[: ]\*. An expression that is wrong is a mistake for which sudo refuses everyone, as [Mistakes](#mistakes) says.

- **`iolog_dir`**\
  The directory of the logs. The default is `/var/log/sudo-io`, where sudoreplay looks.

- **`iolog_file`**\
  The path of each log below that. The default is `%{seq}`. If it ends with six or more X, they become letters and digits that no other log has. A log that is there already is overwritten if the path has neither them nor `%{seq}`. The ID is this path, or the six digits of `%{seq}` if there is nothing else.

  Both settings can have `%{user}` and `%{group}` for the caller and the caller's group, `%{runas_user}` and `%{runas_group}` for those of the target, `%{hostname}` for the host name up to its first period, `%{command}` for the name of the command, and the conversions of [date(1)](date.md) with one letter, such as %Y. %% is a percent sign. `iolog_file` can also have `%{seq}`, a number in base 36 such as 00/00/1A, which counts up for each log. The file seq in `iolog_dir` keeps it. A number is passed over if the directory of this name is there already. The path cannot go up again with .. after the number.

- **`maxseq`**\
  The highest number for `%{seq}`, in decimal digits. After it comes 1 again. When no number is left, each log takes the place of an old one, and seq has a plus sign in front of the number. When a number is free again, because maxseq was raised or a log was removed, it comes first. The default is 2176782335, which is ZZZZZZ in base 36.

- **`compress_io`**\
  Compress the logs in the format of [gzip(1)](gzip.md). On by default.

- **`iolog_flush`**\
  Write each event at once, so that sudoreplay `-F` can follow it. Without it, up to 64 KiB of each stream are kept back, or until the command stops or ends. The logs are larger with it. Off by default.

- **`iolog_mode`**\
  The permissions of the files, in octal digits. The default is 0600. The owner can always read and write. A directory can be searched by those who can read the files, and only its owner can change it.

- **`iolog_user`**, **`iolog_group`**\
  The owner and the group of the logs. The default is root, and with `iolog_user` the group of that user.

- **`ignore_iolog_errors`**\
  Run a command without its log if sudo cannot make the log, and let it go on if sudo cannot write it. Off by default.

These things are safer here than in the original. sudo refuses to put a log where somebody other than root, or than `iolog_user`, could change a directory on the way. A directory for all, such as `/tmp`, has to have the sticky bit. `iolog_mode` never lets the group or others change a directory of the logs, though the original does. If the file seq is lost or damaged, the first free number is next, and no log is overwritten while there is one. The original starts at 1 again and overwrites the first logs. sudo refuses a file seq that has another name, because that can be the name of a file elsewhere. Input from a file that a logged command leaves unread is there for the next program, and the original takes it. When the log cannot be written any more, the original ends a command in a terminal, but lets one without a terminal go on.

## Includes

`@include` PATH reads another file at this point. `@includedir` PATH reads the files of a directory in byte order, except those with a period in the name or a tilde at its end. #include and #includedir mean the same. A relative path starts at the directory of the including file, and %h is the host name up to its first period. Includes can nest 128 deep. A missing directory is not an error. A missing file is one, and sudo names it and goes on.

## Mistakes

sudo names each mistake with its file, line, and column at every call, also one with `-k`, `-K`, or `-V`, until it is repaired, and goes on without the line that has it. syslogd, the log file, and the mail of mailto get it as well. Several mistakes are named in the order of their lines, where the original names those of the syntax first. In a Defaults entry whose form is right, only the setting with a wrong name or value is left out. For visudo every mistake is an error.

A line that is left out must not let anybody do more than its author meant. So sudo refuses everyone, root too, when a mistake is one of these:

- In a rule with an exclamation mark, or with one of PASSWD, NOSETENV, NOEXEC, MAIL, NOFOLLOW, CHROOT, CWD, TIMEOUT, NOTBEFORE, NOTAFTER, a digest, and the tags and options below that are not supported.
- In a Defaults entry that names a setting that keeps somebody from something, or that keeps a record, such as requiretty, noexec, `timestamp_timeout`, `secure_path`, logfile, `log_output`, or `passprompt_regex`. Where only one direction of a setting does that, only that one counts, so a mistake next to !authenticate does not.
- In an include directive itself. A file or directory that it names well, and that is not there or that sudo does not trust, is left out alone, also with rules in it that keep somebody from something.
- An alias that a rule or a Defaults entry uses and that nobody defines. That is also so when its definition is left out because of a mistake, where the original keeps the members in front of the mistake.

A rule that is left out, or that has a netgroup that is not known, can have asked its users for a password where an earlier one does not. So for the users that it names, the earlier rules lose NOPASSWD, SETENV, EXEC, NOMAIL, and FOLLOW. If sudo cannot tell whom it was for, that goes for everyone.

The original goes on without the line in all these cases, whoever then may do more.

## Limits

sudo refuses the whole policy, and names the place, when it has one of the following parts of the language. Each of them restricts somebody or keeps a record, so going on without it would be wrong:

- The tag INTERCEPT.
- The options `APPARMOR_PROFILE`, LIMITPRIVS, PRIVS, ROLE, and TYPE.
- The settings `apparmor_profile`, `group_plugin`, intercept, `log_servers`, `log_subcmds`, role, `stay_setuid`, and type, and `rlimit_memlock` on systems other than Linux and Breenix. The same goes there for `pam_service`, `pam_login_service`, and `pam_askpass_service` with another name than sudo, sudo-i, and sudo.

It names the following ones and goes on without them, because nobody can do more then:

- The settings `exec_background`, `log_format` other than sudo, `runas_allow_unknown_id`, `set_utmp`, `sudoers_locale` other than C.UTF-8, timestampdir, timestampowner other than root, and `utmp_runas`, and `rlimit_locks` and `rlimit_rss` on systems other than Linux and Breenix.
- Rules, aliases, and Defaults entries with a group of another database (%:NAME). The line is left out, also for its other members, and what [Mistakes](#mistakes) says about a line holds for it.

A netgroup that is not known has nobody in it. sudo names it and goes on, and the earlier rules lose what [Mistakes](#mistakes) says, for everyone if the name stands among the users of its rule. But it refuses the whole policy when the name stands in an alias, or in a line that [Mistakes](#mistakes) says must not be left out, such as one with an exclamation mark. That goes for each netgroup when `/etc/nsswitch.conf` has another service for them than files, such as sss, or nis with an NIS domain, because sudo asks no server, and for each one in such a line when `use_netgroups` is off.

A script with a digest and another root directory runs only if `/dev/fd` is there too, or with `fdexec=never`, and so does any command with NOEXEC, or on Breenix. sudoedit does not edit files in another root directory, and refuses a call for which a rule, a setting, or [limits.conf(5)](limits.conf.5.md) has one: an editor that runs there has no way to the copies, which are outside.

## Files

- **`/etc/sudoers`**\
  The policy.

- **`/etc/sudoers.d`**\
  The directory that the installed policy includes.

- **`/etc/netgroup`**\
  The netgroups.

## Related

[sudo(8)](sudo.md), [limits.conf(5)](limits.conf.5.md), [sudoedit(8)](sudoedit.md), [sudoreplay(8)](sudoreplay.md), [visudo(8)](visudo.md)

[Manual page](../../userland/man/pages/man5/sudoers.5) · [All commands](README.md)
