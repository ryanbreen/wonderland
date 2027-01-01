<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/sudo.8. Do not edit it by hand. -->

# sudo

Run a command as another user.

Compared with **sudo 1.9.16p2**, the version in Debian 13, in 19 of its [34 test cases](../../userland/sudo/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: no · FreeBSD: yes, without PAM · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

> [!WARNING]
> This command has had no outside audit. Outside Breenix, do not install it set-user-ID or set-group-ID, and do not put it in place of the system's own.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Terminals](#terminals) · [Environment](#environment) · [Rules of pam](#rules-of-pam) · [Records](#records) · [Files](#files) · [Exit status](#exit-status) · [Where it works](#where-it-works) · [Related](#related)

## Examples

List a directory as the user www with the primary group adm.

```sh
sudo -u www -g adm ls /srv
```

Work in root's login shell.

```sh
sudo -i
```

Let root's shell, not the caller's, open the output file.

```sh
sudo sh -c 'du -s /home/* | sort -n > /root/usage'
```

## Usage

```
sudo [OPTION]... [VAR=VALUE]... COMMAND [ARGUMENT]...
sudo [OPTION]... [VAR=VALUE]... -i|-s [COMMAND [ARGUMENT]...]
sudo -l [-U USER] [[-u USER] [-g GROUP] COMMAND [ARGUMENT]...]
sudo -e [OPTION]... FILE...
sudo -v | -k | -K | -V | -h
```

sudo runs COMMAND with the IDs of another user, root by default, when a rule in `/etc/sudoers` allows it. [sudoers(5)](sudoers.5.md) describes the rules.

Unless the rule says otherwise, sudo asks for the caller's own password, not the target's. The settings rootpw, runaspw, and targetpw of [sudoers(5)](sudoers.5.md) change that. The answer is remembered for five minutes for the same user on the same terminal and in the same session. Without a terminal it is remembered for the same parent process. root, and a caller who asks to stay the same user, are not asked.

sudo checks passwords hashed with SHA512 (`$6$`), SHA256, bcrypt, scrypt, MD5, DES, or the NT hash. For the yescrypt (`$y$`) that Debian's passwd writes, it needs another program, `/usr/libexec/yescrypt-hash`. With any other hash, sudo says that it cannot check the password, and does not ask again. [passwd(5)](passwd.5.md) says more.

A mistake in a file of the policy is named with its line and column at every call, and sudo goes on without that line, unless somebody could then do more than the policy means. In that case it refuses everyone. [sudoers(5)](sudoers.5.md) describes this under MISTAKES. [visudo(8)](visudo.md) finds mistakes before they count.

The rules judge the path of the command after the symbolic links in its directory are resolved, and sudo runs that path. So a script gets the whole path as its name, and `SUDO_COMMAND` has it too, also after sudo ./script, where the original keeps what was written. A name without a slash is searched for in the `secure_path` of the policy, or else in PATH, with the current directory last.

A file without a #! line that is no program runs with `/bin/sh`, as in the original.

A caller whose account has expired, or whose password is past its grace period, cannot use sudo, and hears so after the password. The original lets such a caller run a command with rootpw, targetpw, or runaspw. One whose password is due for a change chooses a new one after the password, and the command runs then. That holds too when sudo remembers the password, when the caller stays the same user, and for root, whose account and password can be past their end like any other. A rule without a password does not ask for a new one.

## Options

- **`-u`**, **`--user=USER`**\
  Run as USER, a name or # and a user ID. The account has to exist.

- **`-g`**, **`--group=GROUP`**\
  Run with the primary group GROUP, a name or # and a group ID. Without `-u` the user stays the same.

- **`-i`**, **`--login`**\
  Run the target's login shell, from the password database, as a login shell in the target's home directory. COMMAND goes to the shell's `-c` option, with every character escaped except letters, digits, underscores, hyphens, and dollar signs. The rule has to allow the shell with those arguments. With a COMMAND, a shell whose file is named bash gets `--login` too, so that it reads the files of a login. The records show that. If the home cannot be entered, sudo says so, and the shell starts in the caller's directory, or, with a CHROOT, at the top of that one. As with the original, the records still name the home then.

- **`-s`**, **`--shell`**\
  Run the shell that SHELL names, or else the caller's login shell. COMMAND is passed on as with `-i`.

- **`-E`**, **`--preserve-env`**\
  Keep the caller's environment. The rule has to have the SETENV tag or the command ALL, or the policy the setenv setting.

- **`--preserve-env=LIST`**\
  Keep the variables in LIST, separated by commas. Each one needs the same permission, unless the policy keeps it anyway. The option can be repeated.

- **`-H`**, **`--set-home`**\
  Set HOME to the target's home directory even where the policy or `-E` would keep the caller's.

- **`-P`**, **`--preserve-groups`**\
  Keep the caller's supplementary groups.

- **`-b`**, **`--background`**\
  Run COMMAND in the background. The password is read first. No shell can continue or stop the command as a job. The status is 0 once the command is on its way, as in the original. When it then cannot start, for example because its user has too many logins, only a message says so.

- **`-C`**, **`--close-from=NUM`**\
  Close the descriptors from NUM up before COMMAND runs, and not those from the policy's closefrom setting up. NUM is at least 3. A NUM other than that setting needs the `closefrom_override` setting.

- **`-D`**, **`--chdir=DIRECTORY`**\
  Run COMMAND in DIRECTORY, an absolute path, or one that starts with \~ or \~USER. The rule has to have `CWD=*`, or the policy the setting `runcwd=*`. If COMMAND cannot get into DIRECTORY, it does not run.

- **`-R`**, **`--chroot=DIRECTORY`**\
  Run COMMAND with the root directory DIRECTORY, an absolute path, or one that starts with \~ or \~USER. The rule has to have `CHROOT=*`, or the policy the setting `runchroot=*`. COMMAND is looked for in there, by an absolute path or in PATH, and starts in the top of it, or in the DIRECTORY of `-D` there. With `-l` and no COMMAND, and with `-v`, only the setting counts. If the settings for single commands give COMMAND no single root directory, sudo refuses it, also with `-l`.

- **`-T`**, **`--command-timeout=TIME`**\
  End COMMAND after TIME, a number of seconds, or numbers with the units d, h, m, and s, as in 1h30m. The policy has to have the `user_command_timeouts` setting, and a shorter time of the policy counts. COMMAND gets SIGHUP and SIGTERM, and two seconds later SIGKILL. On a terminal of its own, the programs of its process group get them too. Without one, only COMMAND itself does, as in the original, so a program that a script started can go on and keep a pipe open.

- **`-e`**, **`--edit`**\
  Edit each FILE instead of running a command. [sudoedit(8)](sudoedit.md) does the same and describes it. `-b`, `-D`, `-E`, `-H`, `-i`, `-P`, `-R`, `-s`, and `VAR=VALUE` do not go with it.

- **`-l`**, **`--list`**\
  List the rules of the caller. With a COMMAND, print its path and arguments if they are allowed, and exit with status 1 if not. As in the original, the word sudoedit is no exception there: it names a program, so a rule that allows only sudoedit, and not ALL, gives status 1. `-l` without a COMMAND shows such a rule. `-u` and `-g` need a COMMAND here. `-ll` gives each rule in a longer form. A long line is broken at a blank before it passes the width of the terminal, or without one that of COLUMNS, or 80. What `-l` prints for a COMMAND, and all that goes to a pipe, stays whole.

- **`-U`**, **`--other-user=USER`**\
  With `-l`, list the rules of USER. This takes root, or a rule that allows ALL as root or as USER. The settings of [sudoers(5)](sudoers.5.md), `runas_default` among them, are those for you and not for USER, as in the original. So if USER has a `runas_default` of their own, name that user with `-u`, and a COMMAND.

- **`-h`**, **`--host=HOST`**\
  With `-l`, list the rules for HOST. The policy is that of this machine.

- **`-v`**, **`--validate`**\
  Authenticate if necessary, and remember it for another five minutes. No command runs. If no password was necessary, there is nothing to remember, and a command that needs one asks for it.

- **`-k`**, **`--reset-timestamp`**\
  Forget the authentication of this session, and one that `timestamp_type=global` in [sudoers(5)](sudoers.5.md) made for all sessions. This needs no password. With a COMMAND, or with `-l` or `-v`, ask for the password whatever is remembered, and do not remember the answer.

- **`-K`**, **`--remove-timestamp`**\
  Forget all of the caller's authentications. No other option or command goes with it.

- **`-N`**, **`--no-update`**\
  Do not remember this authentication. This does not go with `-k` or `-K`.

- **`-n`**, **`--non-interactive`**\
  Fail with an error where sudo would ask for a password.

- **`-p`**, **`--prompt=PROMPT`**\
  Ask with PROMPT. %H is the host name, %h is its first part, %u is the caller, %U is the target, %p is the user whose password is asked for, which rootpw, runaspw, and targetpw in [sudoers(5)](sudoers.5.md) can change, and %% is a percent sign.

- **`-S`**, **`--stdin`**\
  Write the prompt to standard error and read the password from standard input. If that is a terminal, the password does not show, and there are no stars with pwfeedback. It does not go with `-A`.

- **`-A`**, **`--askpass`**\
  Let a program ask for the password, also when there is a terminal: the one that `SUDO_ASKPASS` names, or else the one in `/etc/sudo.conf`. It runs as the caller, gets the prompt as its argument, and writes the password to its standard output, where a line end ends it. sudo waits for the program to end. One that still runs when the time of `passwd_timeout` in [sudoers(5)](sudoers.5.md) is over, or when a signal ends sudo, gets SIGTERM, where the original goes on waiting. If sudo has no terminal, what the program started gets the signal too, such as the dialog that a script opened. With one, only the program itself gets it. sudo does this without `-A` too if there is no terminal, such a program is named, and DISPLAY is set.

- **`-B`**, **`--bell`**\
  Ring the bell with the prompt.

- **`-h`**, **`--help`**\
  Show help. The short form works only as the sole argument.

- **`-V`**, **`--version`**\
  Show the version. For root, the original also lists how it was built and its settings.

- **`--`**\
  End the options. A word behind it that has an equals sign is a command.

`-b`, `-D`, `-E`, `--preserve-env=LIST`, `-H`, and `-P` are errors with `-l` or `-v`, and with `-k` when no command follows.

`-r` (role) and `-t` (type) are for SELinux, and are not options here.

## Limits

A caller whose account has no password is asked for one, and refused. Debian's sudo runs the command. With rules in [pam.d(5)](pam.d.5.md), `pam_unix` lets such a caller in with nullok, as there.

Once the rules have let the caller in, credentials that a module cannot give do not keep the command from running, as with the original. It then runs without them. If a required module of the session fails, for whatever reason, the command does not run. SIGINT at the question for the password ends sudo by that signal.

A command of which there is no record at all does not run. The original runs it when the log file cannot be written and there is no syslogd.

## Terminals

With the policy's `use_pty` setting, and when the caller has a terminal, the command runs on a new pseudo-terminal that belongs to the target user. It starts with the size and the modes of the caller's terminal, and follows a change of the size. Its standard streams that were terminals are the new one. A pipe or a file goes to the command as it is.

sudo stays behind and copies what is typed and what is shown. When the command stops, for example at Control-Z, sudo stops with the caller's whole job, and the shell can continue it in the foreground or in the background. In a pipeline, or behind "sudo COMMAND &", the command gets the keyboard when it first asks for it. With `-b` its standard input is empty if it was the terminal.

sudo passes the signals HUP, INT, QUIT, TERM, TSTP, USR1, USR2, and ALRM on to the command, except those that the caller ignores, and including one that the command itself sent. If the command ends by a signal, sudo ends by the same one. If sudo is killed, the command gets HUP, then TERM, and then KILL.

Without a terminal, or with `use_pty` off, the command takes the place of sudo, unless the setting `mail_always` or `log_exit_status`, a limit for its time, or a log of the session needs sudo to wait for its end. With such a log, a command in a terminal always gets the new pseudo-terminal, and a stream that is logged and is no terminal becomes a pipe between sudo and the command. Then sudo passes on the same signals, and TTIN and TTOU, but not one that the command itself sent, nor one that the terminal sent to the whole job, such as INT, QUIT, and TSTP for its keys, which the command gets anyway. On macOS, which does not tell a key from another process, that is every INT, QUIT, TSTP, TTIN, and TTOU when there is a terminal. sudo stops only when the command does. The time goes on then, and a command that is still stopped when it is over is killed two seconds later.

Control-Z at the question for a password stops sudo, and it asks again when the shell continues it. Control-C and Control-\\ end sudo there by their signals, without a word, so a shell shows the status 130 or 131. The original says that a password is required, and ends with status 1.

While sudo waits for a command, on either kind of terminal, or without one, only root can send it a signal, and the keys of the terminal can. The original lets callers do so without a terminal of its own, and then they can end or stop the sudo that keeps the time. sudo adds no utmp(5) record for the new terminal.

## Environment

The command gets a fresh environment. HOME, LOGNAME, MAIL, SHELL, and USER describe the target. PATH is the policy's `secure_path`. The variables that `env_keep` and `env_check` in [sudoers(5)](sudoers.5.md) name come from the caller, but for those that steer a loader or a library, such as `LD_LIBRARY_PATH`, LOCPATH, and TMPDIR. The settings `env_file` and `restricted_env_file` can add those of a file. `VAR=VALUE` words add variables, with the permission that `--preserve-env=LIST` needs.

sudo adds `SUDO_COMMAND`, `SUDO_GID`, `SUDO_HOME`, `SUDO_TTY`, `SUDO_UID`, and `SUDO_USER`.

The modules of the rules in [pam.d(5)](pam.d.5.md) add variables too. They do not change what is said above: HOME, LOGNAME, MAIL, SHELL, USER, and the six names with `SUDO_` stay as they are, and so do the PATH of `secure_path` and the variables that the caller may keep. A module's value counts for more than that of `env_file`, and than that of a `VAR=VALUE` word. Of what they add, sudo leaves out the names of `env_delete`, and values that `env_check` does not let through.

- **`COLUMNS`**\
  The width for `-l` where there is no terminal.

- **`SHELL`**\
  The shell of `-s`.

- **`SUDO_ASKPASS`**\
  The program for `-A`. sudo looks for it at this path, not through PATH.

- **`SUDO_PROMPT`**\
  The prompt when `-p` gives none.

- **`SUDO_PS1`**\
  PS1 for the command, if the rule lets the caller choose variables.

## Rules of pam

Where a Linux or Breenix system has the folder `/etc/pam.d` or `/usr/lib/pam.d`, or the file `/etc/pam.conf`, sudo asks the rules in [pam.d(5)](pam.d.5.md) for the password, whether the account may be used, and what the session of the command gets, such as its limits, groups, and umask. The service is sudo, and sudo-i with `-i`. [sudoers(5)](sudoers.5.md) can name other services, and leave out the account (`pam_acct_mgmt`), the credentials (`pam_setcred`), and the session (`pam_session`). Unless it has `!pam_silent`, the modules show no texts but their questions.

sudo then stays behind the command, closes the session when that ends, and ends as it did. The rules do not say which commands a user may run: that is for [sudoers(5)](sudoers.5.md) alone.

## Records

sudo writes a record of each command and each refusal to the authentication log, with the path of the file that runs. [syslogd(8)](syslogd.md) gets one too, as do the log file and the mail of the settings in [sudoers(5)](sudoers.5.md), except in two cases. If `-n` forbids the question for the password, they get one only if a rule allows the command, and none for `-l` and `-v`. If a rule allows it, but there is no terminal for the question, or no answer, only the mail has that.

If the authentication log cannot be written, as on a full disk, sudo says so in one line, and the command runs, as in the original. The record then goes to syslogd, with the facility authpriv, also with !syslog and `!log_allowed`, and to the messages of the kernel, which are in memory. [dmesg(1)](dmesg.md) shows those. A command whose record none of the three takes does not run. The settings `ignore_logfile_errors` and `ignore_iolog_errors` in [sudoers(5)](sudoers.5.md) decide about the other log files.

These other records have the command as the caller named it, or with the directory as the rule names it: `/bin/ls` for `/usr/bin/ls`, if the rule has `/bin/ls` or `/bin/l*`. If the command runs in another directory than the caller's, a relative path becomes the whole one, where the original keeps it.

If the policy logs the session, with `log_output` for example, the record has the ID of that log as TSID, which [sudoreplay(8)](sudoreplay.md) takes. When a refusal has been mailed, sudo says that the incident has been reported to the administrator.

## Files

- **`/etc/sudoers`**\
  The policy.

- **`/etc/sudo.conf`**\
  A line "Path askpass FILE" names the program for `-A`, and the last such line counts. sudo takes nothing else from this file: it has no plugins and no debug files, and it does not say that it left such a line out. A file that is not root's own, or that others can write, does not count, with a message.

- **`/etc/security/limits.conf`**, **`/etc/security/limits.d/*.conf`**\
  The limits of the user who runs the command, and how many sessions there can be. With too many, sudo says so and ends with 1. The settings `rlimit_` of the policy count for more. See [limits.conf(5)](limits.conf.5.md). With rules in [pam.d(5)](pam.d.5.md), these files count only where a rule has `pam_limits`.

- **`/etc/pam.d/sudo`**, **`/etc/pam.d/sudo-i`**\
  The rules, if this system has any. See [Rules of pam](#rules-of-pam).

- **`/run/sudo/sessions`**\
  The remembered authentications. They do not survive a restart.

- **`/var/lib/sudo/lectured`**\
  One empty file for each user who has had the lecture, named by the user ID.

- **`/var/log/auth.log`**\
  One record for each command and each refusal. A missing file is created with mode 0640. [Records](#records) says what happens when it cannot be written.

- **`/var/log/sudo-io`**\
  The logs of sessions, for [sudoreplay(8)](sudoreplay.md).

- **`/etc/hosts`**\
  Where sudo looks up the full name of this machine for the rules. If the machine is not there, and the name servers do not know it either, sudo says that it is unable to resolve the host, and goes on. It says so with `-k`, `-K`, and `-V` too. syslogd and the mail get that message as well, whatever the settings for refusals are.

## Exit status

The status of the command. If a signal ended the command, as at the end of its time, sudo ends by the same one. The status is 1 when sudo itself refuses or fails. If a signal ends sudo at the question for the password, that is its end, as [Terminals](#terminals) says.

## Where it works

On macOS sudo refuses at the start with status 1. Passwords and sessions belong to Apple's own login system there. Use Apple's sudo(8).

On FreeBSD sudo reads its rules from `/etc/sudoers`, as elsewhere, and not from the folder of the sudo that comes from the ports. It asks for the caller's password in `/etc/master.passwd`, as [su(1)](su.md) says under [Where it works](#where-it-works). A caller whom pw(8) has locked, or whose account is over, is refused, also where a rule has NOPASSWD. sudo does not ask PAM there, so nothing in `/etc/pam.d` counts. The command gets the limits, the priority, and the class of its user in login.conf(5).

## Related

[sudoers(5)](sudoers.5.md), [pam.d(5)](pam.d.5.md), [pam\_modules(8)](pam_modules.md), [limits.conf(5)](limits.conf.5.md), [sudoedit(8)](sudoedit.md), [sudoreplay(8)](sudoreplay.md), [visudo(8)](visudo.md), [su(1)](su.md), [passwd(5)](passwd.5.md)

[Manual page](../../userland/man/pages/man8/sudo.8) · [All commands](README.md)
