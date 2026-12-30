<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/sendmail.8. Do not edit it by hand. -->

# sendmail

Send a prepared message, or run and list the mail queue.

Compared with **Sendmail 8.18.1**, the version in Debian 13, in all of its [17 test cases](../../userland/sendmail/suite).

> [!NOTE]
> **What's missing:** Receiving mail over the network, and delivery to other domains without a relay. A relay that takes only TLS from the start, as on port 465. Without a login, the certificate of the relay is not checked. [Limits](#limits) has more.

**On this page:** [Usage](#usage) · [Options](#options) · [Relay](#relay) · [Aliases](#aliases) · [Forwarding](#forwarding) · [Mailboxes](#mailboxes) · [Environment](#environment) · [Files](#files) · [Limits](#limits) · [Exit status](#exit-status) · [Related](#related)

## Usage

```
sendmail [OPTION ...] [RECIPIENT ...]
sendmail -q [TIME] [-qI ID] [-qR PART] [-qS PART]
mailq [-qI ID] [-qR PART] [-qS PART]
newaliases
```

Read a message from standard input and send it. The options and what they print follow the sendmail command of Sendmail 8.18.1.

The message goes to the mail server of SMTPHOST and SMTPPORT, to the relay of `/etc/mail/sendmail.cf`, or else to the server of this host on port 25. A mail server on this host gets every message. When it does not answer, or when the relay is another host, mail for this host goes to its mailboxes, and mail for other hosts goes to the relay. What the relay does not take now waits in the queue, and `sendmail -q` tries it again. A relay that has TLS gets the message over TLS.

Mail is for this host if its address has no domain, or has the name of this host, its name without the domain, localhost, a loopback address in brackets, or a name in `/etc/mail/local-host-names`. The part of a name after a plus sign is left out when no alias and no account has the whole name. While `/etc/mail/local-host-names` or `/etc/hosts` exists and cannot be read, mail with another domain waits in the queue, unless a mail server on this host takes it.

An address without a domain gets the name of this host, in full where `/etc/hosts` gives it. A message gets a Received field, and Date, From, and Message-Id fields if it has none. The name in From is that of `-F`, or that of the account. A user other than root who names another sender leaves an X-Authentication-Warning field. When some recipients do not get the message, the others still do, and the sender gets a report.

The names mailq and newaliases do what `-bp` and `-bi` do. They are links to sendmail, and take its options.

## Options

- **`-t`**\
  Add the addresses of the To, Cc, and Bcc fields to the recipients. For resent messages, use the newest block of Resent-To, Resent-Cc, and Resent-Bcc instead. Blind copy fields and their continuations are removed. A message without a recipient is an error. The original says so too, but ends with 0.

- **`-f ADDRESS`**, **`-r ADDRESS`**\
  Set the envelope sender. Otherwise use the caller's account name and the name of this host.

- **`-F NAME`**\
  Give the sender's full name for the From field. A message that has the field keeps it.

- **`-i`**, **`-oi`**\
  Read until the end of the input. Otherwise a single period on a line ends the message.

- **`-B TYPE`**\
  Name the type of the body. With 7BIT the high bit of each byte is cleared. With 8BITMIME, as by default, bytes are sent as they are. A byte that 7BIT would turn into a line end or a null is sent as a question mark. The original makes the line end, so there text such as a subject can add fields and recipients.

- **`-bm`**\
  Send one message, as without `-b`.

- **`-bv`**\
  Send nothing, and say where mail for the recipients would go.

- **`-bp`**\
  List the messages in the queue: the ID, the size without the header, the time, the sender, why the message waits, and its recipients. An asterisk marks a message that is being sent. With `-qI`, `-qR`, or `-qS`, list only those. With `-v` the list is the same, and has no priorities. There is one queue here, so the mailq of Debian's package, which lists that of the mail server too, has a line above each of the two.

- **`-bi`**\
  Read the aliases, name the lines that are wrong, and count the rest. The aliases need no other form, so nothing is written.

- **`-q[TIME]`**\
  Try each message in the queue once. With a time, such as 15m or 1h30m, do so again and again in the background. A number alone counts minutes.

- **`-qI ID`**, **`-qR PART`**, **`-qS PART`**\
  Try only the messages with this in their ID, in a recipient, or in the sender. The text follows the letter without a space. With ! before the letter, try only the others.

- **`-qf`**\
  Stay in the foreground.

- **`-odb`**, **`-odi`**\
  Send the message now, and wait for the result. The original does the first in the background.

- **`-odq`**, **`-odd`**\
  Only put the message in the queue.

- **`-oem`**, **`-oep`**, **`-oew`**, **`-oee`**, **`-oeq`**\
  Choose what happens when a recipient is refused. With m, p, and w, as by default, a report goes to the sender. With e, the exit status is then zero. With q, there is no report and only the exit status tells.

- **`-N WHEN`**\
  Choose when the sender gets a report: never, or success, failure, or both with a comma between them. A relay that offers DSN (RFC 3461) reports a success itself, and otherwise sendmail does.

- **`-R full`**, **`-R hdrs`**\
  Return the whole message with a report on a failure, or only its header.

- **`-V KEY`**\
  Put this key into the reports. It is printable text, with + and two hexadecimal digits for other bytes.

- **`-n`**\
  Leave the aliases out, also when the message waits in the queue first, and for those whom a `.forward` file names.

- **`-h N`**\
  Say that N mail servers had the message already. A message that more than 25 had is returned.

- **`-G`**\
  Leave the addresses in the header as they are.

- **`-L TAG`**\
  Use this name in the system log.

- **`-v`**\
  Show the conversation with the relay. When it cannot be shown, the message still goes out.

- **`-O NAME=VALUE`**, **`-oXVALUE`**\
  Set an option by its name or its letter: AliasFile (A), DeliveryMode (d), ErrorMode (e), IgnoreDots (i), MeToo (m), QueueDirectory (Q), and Verbose (v). The queue needs an absolute path. MeToo can only be on, as with `-m`.

- **`-C FILE`**\
  Read this file in place of `/etc/mail/sendmail.cf`.

- **`-Ac`**, **`-Am`**\
  Choose the configuration for submission or for a mail server. There is one here, and both choose it.

- **`-m`**\
  Send to the caller too when an alias names the caller, which is always done.

## Relay

These lines of `/etc/mail/sendmail.cf` name a relay that is used for all users, and its port, which is 25 without the second line:

```
    DS[mail.example.org]
    Mrelay, P=[IPC], A=TCP $h 587
```

A name before the host and a colon, such as esmtp:, chooses another line with M. These lines count too:

- **`O CACertFile=FILE`**, **`O CACertPath=FOLDER`**\
  The authorities that can vouch for the relay, in place of those of the system. The files in the folder have names that are hashes, as `c_rehash` makes them.

- **`O ClientCertFile=FILE`**, **`O ClientKeyFile=FILE`**\
  The certificate to show a relay that asks for one, and its key.

- **`Kauthinfo hash FILE`**\
  The file with the logins, in place of `/etc/mail/authinfo`.

No other line of that file has any effect here. The original reads all of them.

A line of `/etc/mail/authinfo` has a relay, by its name or its address, and how to sign in there:

```
    AuthInfo:mail.example.org "U:ann" "P:secret"
```

A line without a name counts for all relays that have none of their own. I: is the name that signs in, and U: the user to act as, if that is another one. P: is the password, and M: the mechanisms to use, of PLAIN, LOGIN, and CRAM-MD5. An equals sign in place of the colon means that the text is in Base64. R: is for a mechanism that is not here. This command reads the text itself, and not the table that makemap makes of it.

The password goes only over TLS, to a relay whose certificate is for that name and comes from an authority that counts, or to this host. Otherwise, and when the login fails, the message waits in the queue. A file that everybody can read is refused. Give it to root and the group mail, with the mode 640, if this command is installed with the rights of that group. Otherwise mail of other users to a relay waits until root runs the queue.

Without a login, TLS keeps others from listening, but the certificate is not looked at, as in the original.

## Aliases

Each line of `/etc/mail/aliases`, or of `/etc/aliases` if that does not exist, has a name, a colon, and addresses with commas between them. A line that starts with a blank continues the one before, and # starts a comment. An address can be a name that has aliases of its own, a name after a backslash, which means the mailbox of that name, an address on another host, `/dev/null`, or `:include`: and the absolute path of a file with more addresses, at most 1 MiB of them.

An absolute path names a file that the message is added to, as to a mailbox. A new one has the mode 640. The file must be plain, with one link and no permission to execute. A vertical bar and a command, in quotation marks if there are blanks, name a program:

```
    tickets: "|/usr/local/bin/ticket --queue mail", /var/log/tickets.mbox
```

`/bin/sh` starts the command, and the message is its standard input. Its environment has only AGENT, PATH, and PWD. Exit status 0 means that it took the message. After 71, 74, 75, and a signal the message waits in the queue. Any other status returns the message to the sender, with the end of what the program wrote. The program has no terminal. After five minutes it is ended, and the message waits. The rest of that user's mail then waits for the next run of the queue, as it does when a file or a mailbox of the user is locked for more than 30 seconds, so that nobody holds up the mail of the others.

The files and programs of `/etc/mail/aliases` get the rights of the user mail, or else of nobody, and start in the folder /. Those of a list that belongs to another user than root get the rights of that user, who needs a shell that `/etc/shells` names. If its group can write the list, its files and programs get nothing. Only root can take these rights: when another user sends the message, it waits until root runs the queue.

A list is read with the rights of whoever can put another file in its place: the owner of the first folder or link on its path that is not root's. A link in a home folder therefore leads only to what that user may read, and the files and programs get the rights of that user, whoever owns the file. A list in a folder that a group can write is read as nobody, and its files and programs get nothing. One in a folder that everybody can write is not read, unless that folder has the sticky bit.

A list that does not exist, is no plain file, or can be written by everybody is reported to the sender, and the other members get the message. So is an alias that leads to nobody, such as one with only a comment. If the aliases or a list cannot be read for another reason, nobody of the alias gets the message, and all of it waits in the queue. Whoever got the message at another address of it by then gets no second copy.

A mail server on this host uses its own aliases. When it puts a recipient off and does not answer later, the aliases here also tell who has the message from the recipients that it took, as they were at that time, and those get no second copy. If one of these aliases could not be read then, it counts as it is later, and the others wait until it can be read. When the server answers again, it gets the recipient, and may send a member of two aliases a copy for each.

## Forwarding

The file `.forward` in the home folder of a user has addresses as an alias does, with commas or line ends between them. They get the messages for the user in place of the mailbox. The user's own name stands for the mailbox there, so this keeps a copy, and sends one on:

```
    \ann, ann@example.org
```

Files, programs, and lists have the rights of the user there, and programs start in the home folder. A file called `.forward.HOST`, with the name of this host up to its first period, is read in place of `.forward`. The file counts only if it is a plain file of the user or of root that nobody else can write, in a folder that not everybody can write. Otherwise, and when it has no address, the message goes to the mailbox. `-n` does not leave the file out, and a backslash before the recipient does. When somebody else who is not root sends the message, it waits until root runs the queue.

## Mailboxes

A message is added to `/var/mail/NAME` in the mbox format, with >From for a line that starts with From and a blank. A lock file, NAME.lock, and flock(2) keep other writers out. A lock file that is older than five minutes counts as left behind and is removed. If it stays, the message waits in the queue. There is no lock file when an account is called NAME.lock. The mailbox must be a plain file with one link that belongs to the recipient. A new one is readable by its owner only.

sendmail writes with the rights of its caller. A job of cron sends its output as the user of the job. So that this works for all users without a mail server on this host, install the command, the mailboxes, and the queue with the rights of the group mail, and let root run the queue, here every ten minutes from `/etc/crontab`:

```
    chown root:mail /usr/sbin/sendmail /var/mail /var/spool/mqueue-client
    chmod 2755 /usr/sbin/sendmail
    chmod 2775 /var/mail
    chmod 2770 /var/spool/mqueue-client

    */10 * * * * root /usr/sbin/sendmail -q
```

A user's own mailbox then gets the mail at once. Mail to another user waits for the run of root.

## Environment

SMTPHOST and SMTPPORT name the relay, TMPDIR is the folder for the copy of the message, and TZ is the time zone. In a process that got the rights of another user or group with the command, they are ignored, and `-C`, `-oQ`, and `-oA` are refused.

## Files

- **`/etc/mail/aliases`**, **`/etc/aliases`**\
  Aliases.

- **`/etc/mail/local-host-names`**\
  More names of this host, one on each line.

- **`/etc/mail/sendmail.cf`**, **`/etc/mail/authinfo`**\
  The relay, and how to sign in there.

- **`/var/spool/mqueue-client`**\
  The queue. It must exist, and its user must have the right to write it. Each message has two files, with the text and with the envelope. When there is no room for a new envelope, the queue is not run, since nobody could note who has a message by then. That error is in the system log. Their format is that of this command, and files of the original are refused.

## Limits

Refused with an error: the modes `-ba`, `-bd`, `-bD`, `-bh`, `-bH`, `-bP`, `-bs`, and `-bt`, `-N` delay, `-qp`, `-qG`, `-qQ`, the options `-c`, `-d`, `-D`, `-e`, `-M`, `-p`, `-P`, `-Q`, `-s`, `-T`, `-U`, and `-X`, and all other names and letters of `-O` and `-o`.

Mail does not go straight to the mail servers of other domains: a relay has to do that. The host in DS is called itself, and never a mail exchanger of its domain. A relay that starts with TLS, as on port 465, is not reached. Addresses in the message's own fields get a domain and are otherwise sent as written.

A message waits for at most five days, and then the sender gets it back. A report that cannot be delivered goes to postmaster, or to root when nobody has that name. If root refuses it too, the message is tried until it is five days old and then dropped, which the system log says. An alias that leads to more recipients than fit in an envelope of 8 MiB is refused, with a report to the sender.

Headers may occupy 64 KiB. Header lines hold up to 998 bytes. Body lines split at 998 bytes. A bare carriage return ends a line. The envelope accepts 1024 recipients of up to 254 bytes each.

An alias called owner-NAME does not get the reports about the list NAME: they go to the sender.

While it is sent, the message is in a file without a name in TMPDIR, or `/tmp`.

## Exit status

Zero means that every recipient got the message, that the relay took it, or that it waits in the queue. A refusal gives 67 for an unknown recipient, 69 for another lasting reason, and 75 for one that may pass when the message could not be put in the queue either. If one of several refusals may pass, the status is 75. Others can have the message by then, so send it again only to the refused, whom the report names. A wrong option or address gives 64, wrong aliases give 70 with `-bi`, and a queue without an absolute path gives 78. Standard error names each refused recipient only when the report could not be sent.

## Related

[mail(1)](mail.md), [cron(8)](cron.md), [logger(1)](logger.md), [syslogd(8)](syslogd.md)

[Manual page](../../userland/man/pages/man8/sendmail.8) · [All commands](README.md)
