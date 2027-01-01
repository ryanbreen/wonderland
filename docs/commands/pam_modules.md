<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/pam_modules.8. Do not edit it by hand. -->

# pam\_modules

The modules that the rules in `/etc/pam.d` can name.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Description](#description) · [Passwords and accounts](#passwords-and-accounts) · [A second factor](#a-second-factor) · [Who may](#who-may) · [What a session gets](#what-a-session-gets) · [Others](#others) · [Limits](#limits) · [Files](#files) · [Related](#related)

## Description

Each module below has the name, the arguments, and the answers of the module of Linux-PAM with that name, as Debian 13 has it. They are a part of the programs that read [pam.d(5)](pam.d.5.md), and not files of their own. A rule can name one as `pam_unix.so`, or with a folder whose last part is security, such as `/lib/security/pam_unix.so`. A module of that name in another folder is somebody else's, and is not known here.

The types of rules for which there is an answer stand behind the name. For another type the answer is `module_unknown`. "all" means auth, account, session, and password. The argument debug is taken by each module, and changes nothing.

What a module cannot find out counts against whoever wants in: a file that cannot be read, or a list that everybody can write to, lets nobody in.

A program that a user starts, such as su or sudo, belongs to root as long as it asks modules: the user cannot stop or end it with a signal, and only the keys of the terminal still reach it. The modules hear from the program who the caller is.

Wherever a rule names a group, its members are the users that the group lists and those whose primary group it is. The names of users, groups, terminals, and services are compared letter by letter, so Ann is not ann. In access.conf and for `item=rhost` of `pam_listfile` the case of a host's name does not matter. The modules see the name of a service in small letters, whatever the program gave, so a line of access.conf, time.conf, or group.conf names it in small letters too.

If a source of groups that nsswitch.conf(5) names cannot be asked, it is not known whether a user is in a group in which no other source has them. A rule that lets in, or gives something, then takes them for no member. A rule that refuses, and a limit, takes them for one. For root only the sources that answer count, so root is not locked out.

## Passwords and accounts

- **`pam_unix.so (all)`**\
  The passwords and the accounts of [passwd(5)](passwd.5.md) and shadow(5). auth asks for the password, account says whether the account or its password has run out, password asks for a new one and stores it, and session writes a line to the log when a session starts and ends. An account without a password gets in only with nullok, or with nullresetok while the password has to be changed. A wrong password takes about two seconds, but not with nodelay, and as long for a name that does not exist. `try_first_pass` and `use_first_pass` take the password of the module before, and the second never asks. `broken_shadow` and `no_pass_expiry` forgive an account file that cannot be read, and an old password when the user came in another way. For a new password there are `use_authtok`, `authtok_type=WORD`, `minlen=NUMBER` (6), `remember=NUMBER`, `rounds=NUMBER`, and the methods sha256, sha512, blowfish, and yescrypt. With another method, or none, the hash is one of yescrypt if `/usr/libexec/yescrypt-hash` is there, and otherwise one of SHA512. Without rounds the cost is that of `/etc/login.defs`, as for [passwd(1)](passwd.md). [passwd(5)](passwd.5.md) says which hashes can be checked. quiet leaves out the lines about sessions.

- **`pam_pwhistory.so (password)`**\
  Keeps a user from taking one of the last 10 passwords again. The hashes are in `/etc/security/opasswd`. It takes `remember=NUMBER`, `retry=NUMBER` (1), `use_authtok`, `authtok_type=WORD`, `enforce_for_root`, `file=FILE`, and `conf=FILE`. The same words are in `/etc/security/pwhistory.conf`, a line for each.

- **`pam_pwquality.so (password)`**\
  Holds a new password against the old one, the name of the user, and a dictionary. [pwquality.conf(5)](pwquality.conf.5.md) describes its settings and its rules.

- **`pam_faillock.so (auth, account)`**\
  Locks an account for a while after failed attempts. [faillock.conf(5)](faillock.conf.5.md) describes its settings and its rules, and [faillock(8)](faillock.md) shows what it counted.

- **`pam_faildelay.so (auth)`**\
  A refusal takes about this long: `delay=MICROSECONDS`, or else the seconds of `FAIL_DELAY` in `/etc/login.defs`. An hour is the most.

- **`pam_localuser.so (all)`**\
  Yes for an account that `/etc/passwd`, or `file=FILE`, has itself.

- **`pam_shells.so (auth, account)`**\
  Yes for an account whose shell `/etc/shells` lists.

- **`pam_usertype.so (all)`**\
  isregular says yes for the account of a person, and issystem for one of the system, by the numbers in `/etc/login.defs`. `use_uid` asks about the caller.

## A second factor

These rules stand behind the one for the password, with required. A code is good only once. The note of it is on the disk, and so is the folder with the new file, before the module says yes. A wrong code takes as many steps. No login waits for another one's question. The file of `pam_oath`, which all users can share, is locked only after a right code, while the note is written. With `pam_google_authenticator` the logins of one user take turns at the user's file. With both, a login that waits 10 seconds for a file is refused.

A code that goes by the time is refused if the newest one that was used is as new or newer, also when the clock of the machine went back since then. If the clock was far ahead for a while, and somebody logged in then, no code is good until the clock is there again. Root can end that. For `pam_google_authenticator`, take away the numbers behind `DISALLOW_REUSE`, or the line with `USED_CODES`, in the user's file. For `pam_oath`, take away what stands behind the secret in the user's line. The codes for an emergency do not go by the clock.

Somebody without a secret is asked for a code all the same, so the question does not tell who has one. With nullok nobody is asked in vain.

- **`pam_google_authenticator.so (auth)`**\
  A code from the app on the user's phone, with the secret in `.google_authenticator` in the home, which [google-authenticator(1)](google-authenticator.md) makes. That page has a rule to copy. nullok leaves out a user without the file. A code that is not good yet or no longer is refused. So is one that is older than the newest that was used, except if the file shows that it was not used itself.

  If the file has a limit, a user who tried too often is refused too, also with a code for an emergency, and hears no further question. An attempt is on the disk before the module looks at the code, so whoever ends the login then has used it up, and a counted code is passed over in the same way. One login is one attempt. A phone whose clock is wrong is known after three codes in a row, but not with noskewadj.

  `secret=FILE` names another file, in which `${HOME}`, `${USER}`, and a \~ at its start stand for the user's. With `user=NAME`, that user reads and writes it, and not the one who logs in. The file has to belong to the reader, except with `no_strict_owner`, and nobody else may have rights to it, except with `allowed_perm=MODE`, and then never everybody. The reader has to be able to read its folder, and to write there.

  `forward_pass` takes a password and the code behind it as one answer, and gives the password to the rule after it, which needs `use_first_pass`. `try_first_pass` and `use_first_pass` take the answer that a rule before has. If there is no right code in it, `try_first_pass` asks. `authtok_prompt=TEXT` is the question, and `echo_verification_code` shows what is typed. `grace_period=SECONDS` asks for no code when the last one from the same host is not older. `no_increment_hotp` counts only codes that are right, and `allow_readonly` lets in also when the file cannot be written. Then nothing is noted: a code that was used works again, and no limit holds.

- **`pam_oath.so (auth)`**\
  The same for codes of a device that root hands out, with the secrets of all users in one file of root's, `usersfile=FILE`, such as `/etc/users.oath`. Each user has a line there, of four words:

  ```
  HOTP/T30  ann  -  3132333435363738393031323334353637383930
  ```

  HOTP counts the codes, and HOTP/T30 and HOTP/T60 go by the time. Behind the name there is a password for the time before the code, which needs digits=, or `-` for none, or + if another rule looks at it. The secret is in hexadecimal digits: `"openssl rand -hex 20"` makes one. The module writes the last code and its time behind it. The file needs mode 600: if others can read it, nobody gets in. FILE can have `${USER}` and `${HOME}`. With `usersfile=/etc/oath/${USER}` each user has a file, and no login writes one that others need.

  The file says how long a code is, and one of another length is wrong: HOTP/E/7, HOTP/T30/8, and the like have 6, 7, or 8 digits. Without them digits= counts, then the length of the last code, and then 6.

  `window=NUMBER` looks at so many codes ahead (5). With `digits=6`, 7, or 8 a password can stand in front of a code of that length, which the next rule gets. `try_first_pass` and `use_first_pass` take the answer that a rule before has. If that is not a right code, `try_first_pass` asks. alwaysok lets everybody in, to try the rest.

## Who may

- **`pam_rootok.so (auth, account, password)`**\
  Yes if the caller is root.

- **`pam_wheel.so (auth, account)`**\
  No if the caller is not in the group wheel, or in the group with the number 0 where there is no wheel. Arguments: `group=NAME`, `root_only` (only root is protected), trust (a member needs no password if the rule is sufficient), deny (the other way around), and `use_uid`, which is so in any case. The caller is the one who started the program.

- **`pam_succeed_if.so (all)`**\
  Yes if all conditions hold. Each is three words: user, uid, gid, shell, home, ruser, rhost, tty, or service, then an operator, and then a value. The operators are =, !=, =\~ and !\~ for a pattern, eq, ne, lt, le, gt, and ge for numbers, in and notin for a list with colons, and with user also ingroup and notingroup. innetgr and notinnetgr ask whether the user, with the host of rhost, is in a netgroup. `use_uid` asks about the caller, and quiet, `quiet_fail`, `quiet_success`, and audit say what goes to the log.

- **`pam_listfile.so (all)`**\
  Yes or no for what a file lists, a line for each: `item=user`, tty, rhost, ruser, group, or shell, `sense=allow` or deny, `file=FILE`, `onerr=succeed` or fail, for a file that is not there, `apply=USER` or `apply=@GROUP`, and quiet.

- **`pam_access.so (all)`**\
  Who may come from where, by the lines of `/etc/security/access.conf` and of the `.conf` files in `/etc/security/access.d`. A line is *+ or -*:*USERS*:*ORIGINS*, and the first line that fits counts. Without one, the answer is yes. USERS are names, groups, groups in brackets, and ALL. `@NETGROUP` stands for the users of a netgroup, or as an origin for its hosts, and @@NETGROUP for its users on this host. Nobody is in a netgroup that `/etc/netgroup` does not define, but while that file cannot be read or is damaged, a line that refuses one holds for everybody. ORIGINS are terminals, services, hosts, domains with a dot in front, addresses, networks as 192.0.2.0/24, LOCAL, and ALL. EXCEPT takes the ones behind it out. Arguments: `accessfile=FILE`, nodefgroup (only a name in brackets is a group), nodns, fieldsep=, listsep=, and `quiet_log`.

- **`pam_time.so (account)`**\
  When a service may be used, by the lines of `/etc/security/time.conf`: *SERVICES*;*TERMINALS*;*USERS*;*TIMES*. A time is days and hours, such as MoWe0800-1700, with Mo to Su, Wk for the five days of work, Wd for the weekend, and Al for all. SERVICES are in small letters. & and | join words, and ! in front of one means all but it. If no line is about the user, the answer is yes. `conffile=FILE` names another file. The USERS here and in group.conf can also be one netgroup, as `@NETGROUP`.

- **`pam_nologin.so (auth, account)`**\
  While `/run/nologin` or `/etc/nologin` exists, everybody gets its text, and only root gets in. Arguments: `file=FILE`, and successok, which makes a yes of an answer that would not count.

- **`pam_securetty.so (auth, account)`**\
  Root gets in only on the terminals that `/etc/securetty` lists, a line for each, and on the console. noconsole takes the console out. Without the file, root gets in on each one.

- **`pam_permit.so`**, **`pam_deny.so (all)`**\
  Always yes, and always no.

## What a session gets

- **`pam_env.so (auth, session)`**\
  The variables of `/etc/security/pam_env.conf` and `/etc/environment`. A line of the first is *NAME* `DEFAULT=VALUE` `OVERRIDE=VALUE`, where `${NAME}` is another variable and @{HOME}, @{SHELL}, `@{PAM_USER}`, and the like are about the user. A line of the second is `NAME=VALUE`. Arguments: `conffile=FILE`, `envfile=FILE`, `readenv=0` (leave the second one out), and `user_readenv=1`, for the file `.pam_environment` in the home, which `user_envfile=FILE` renames. That file is read with the rights of the user, and what it says goes only into a session of that same user: no program that a rule starts gets it, and no command that [sudo(8)](sudo.md) starts as another user or with other groups.

- **`pam_limits.so (session)`**\
  The limits of [limits.conf(5)](limits.conf.5.md), and how many sessions there can be. `conf=FILE` names another file. A line that is wrong is left out, but a file that cannot be read ends the session.

- **`pam_umask.so (session)`**\
  The umask, from `umask=NUMBER` in the comment of the account, or else from the argument `umask=NUMBER`, from UMASK in `/etc/login.defs`, or from `/etc/default/login`. Where the primary group of a user other than root has the user's own name, the group gets the bits of the owner, but not with nousergroups. The items `pri=NUMBER` and `ulimit=BLOCKS` in the comment set the priority and the largest file.

- **`pam_group.so (auth)`**\
  More groups for the session, by the lines of `/etc/security/group.conf`: *SERVICES*;*TERMINALS*;*USERS*;*TIMES*;*GROUPS*. The first four are as for `pam_time`, and %GROUP stands for the members of a group.

- **`pam_mail.so (auth, session)`**\
  Says whether there is mail, and sets MAIL. Arguments: `dir=FOLDER` (`/var/mail`), standard (the old words), quiet (only new mail), empty, noenv, nopen, close, and `hash=NUMBER`.

- **`pam_motd.so (session)`**\
  Shows the news of the day: the first of `/etc/motd`, `/run/motd`, and `/usr/lib/motd`, and then the files in the folders of the same names with `.d`. The user must be allowed to read them, and one larger than 64 KiB is not shown. `motd=FILES` and `motd_dir=FOLDERS` name others, with colons between them. The programs in `/etc/update-motd.d` do not run.

- **`pam_lastlog2.so (session)`**\
  Shows the last login. It reads `/var/lib/lastlog/lastlog2.db`, or `database=FILE`, and lastlog(5), and shows the later one. The new login goes to lastlog(5) alone. silent shows nothing.

- **`pam_mkhomedir.so (session)`**\
  Makes the home of a user who has none, from `/etc/skel` or `skel=FOLDER`. `umask=NUMBER` sets the modes. Without it the home has `HOME_MODE` of `/etc/login.defs`. silent says nothing.

- **`pam_namespace.so (session)`**\
  A `/tmp` of its own for each user, or another folder, by mounts that only the session has. [namespace.conf(5)](namespace.conf.5.md) has the lines and the arguments.

- **`pam_setquota.so (session)`**\
  Sets how much a user may have on a file system with quotas: `bsoftlimit=KIB`, `bhardlimit=KIB`, `isoftlimit=FILES`, and `ihardlimit=FILES`, always both of a pair, where 0 is without a limit. A user who has limits already keeps them, except with `overwrite=1`. `fs=PLACE` is the folder or the device of a mounted file system, or a link to one, by any name that the device has, also for LVM and LUKS, and without it the one of the home counts. `startuid=NUMBER` and `enduid=NUMBER` are the first and the last user for whom it is done, usually `UID_MIN` of `/etc/login.defs` and no last one. `debug=1` writes the limits to the log. If the limits cannot be read or set, or a number is none, the answer is `perm_denied`. It takes Linux 5.14 or later.

- **`pam_loginuid.so (account, session)`**\
  Sets the ID of the login for the records of the kernel, if the kernel has it. With `require_auditd` the session does not start, because nobody here can ask auditd.

- **`pam_keyinit.so (auth, session)`**\
  A session keyring of its own. force makes one even if there is one already, and revoke takes it away at the end.

- **`pam_xauth.so (session)`**\
  Gives the session of another user the key of the display in DISPLAY, in a file of its own in that user's home, which is gone at the end. XAUTHORITY names it. xauth(1) reads the key with the rights of the caller, and writes it with those of the other user. The file `.xauth/export` in the caller's home lists those who may get a key, a name or a pattern on each line, and `.xauth/import` in the home of the other user those from whom one is taken. Without the files anybody may, but root gives none. Users up to the number 499 get none either, except root. Arguments: `xauthpath=FILE`, `systemuser=NUMBER`, and `targetuser=NUMBER`, for one user who gets it all the same.

## Others

- **`pam_exec.so (all)`**\
  Runs a program, and says yes if its status is 0. The program gets `PAM_USER`, `PAM_RUSER`, `PAM_RHOST`, `PAM_TTY`, `PAM_SERVICE`, `PAM_TYPE`, and the variables that the rules have set. It gets nothing of the caller's environment, nothing from a user's own file, and no variable that changes how a program is loaded, such as `LD_PRELOAD`. When a user started the program that asks, such as su, passwd, or chsh, it runs with the user's ID, or as root with seteuid, and in both cases with the user's primary group and no other group. Arguments in front of its name: `expose_authtok` (the password goes to its input, and a yes means that it is right), seteuid, stdout (show what it writes), `log=FILE`, `type=TYPE`, quiet, and `quiet_log`.

- **`pam_echo.so (all)`**\
  Shows a text, in which %u is the user, %U the caller, %s the service, %t the terminal, %h this host, and %H the other one. `file=FILE` takes it from a file. sudo shows it only with the setting `!pam_silent`.

- **`pam_warn.so (all)`**\
  Writes who asked for what to the log.

- **`pam_debug.so (all)`**\
  Gives the answer that an argument names, to try rules: auth=, cred=, acct=, `open_session=`, `close_session=`, prechauthtok=, and chauthtok=, with a name of [pam.d(5)](pam.d.5.md).

## Limits

These modules of Linux-PAM are not here, and so a rule that names one answers `module_unknown`: `pam_canonicalize_user`, `pam_filter`, `pam_ftp`, `pam_issue`, `pam_rhosts`, `pam_selinux`, `pam_sepermit`, `pam_stress`, `pam_timestamp`, `pam_tty_audit`, and `pam_userdb`. The same goes for modules of others, such as `pam_systemd`, `pam_cap`, `pam_sss`, `pam_ldap`, `pam_krb5`, and `pam_u2f`. `pam_exec` can run a program of your own in the place of one.

In Debian's own files, `pam_systemd` is optional and `pam_selinux` may be missing, so all programs work with these files. Without `pam_systemd`, logind(8) does not hear of a session.

No module sends a code by mail or as a message. The codes come from an app or a device that has the secret.

Somebody who measures the time of many refusals may still find out who has a secret for codes: for whoever has none, there is no file to write.

On Breenix `pam_setquota` fails, because its file systems have no quotas.

Netgroups are those of `/etc/netgroup`, if the line netgroup of nsswitch.conf(5) names files. If it names another source, such as sss, or the file cannot be read or is damaged, it is not known who is in one. A rule for one in access.conf, time.conf, or group.conf then counts as the one that lets in fewer, and in `pam_succeed_if` the condition does not hold. Nobody is in a netgroup that the file does not define, or if there is no file, and the log names the rule.

## Files

- **`/etc/security`**\
  access.conf, faillock.conf, group.conf, limits.conf, namespace.conf, `pam_env.conf`, pwhistory.conf, pwquality.conf, time.conf, and opasswd.

## Related

[pam.d(5)](pam.d.5.md), [faillock.conf(5)](faillock.conf.5.md), [faillock(8)](faillock.md), [pwquality.conf(5)](pwquality.conf.5.md), [limits.conf(5)](limits.conf.5.md), [namespace.conf(5)](namespace.conf.5.md), [google-authenticator(1)](google-authenticator.md), [passwd(5)](passwd.5.md), [passwd(1)](passwd.md), [su(1)](su.md), [login(1)](login.md), [sudo(8)](sudo.md), [sshd(8)](sshd.md), [cron(8)](cron.md), [atd(8)](atd.md)

[Manual page](../../userland/man/pages/man8/pam_modules.8) · [All commands](README.md)
