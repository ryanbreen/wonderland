<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/sendmail.8. Do not edit it by hand. -->

# sendmail

Send a prepared message, run the mail server, or run and list the mail queue.

Compared with **Sendmail 8.18.1**, the version in Debian 13, in all of its [19 test cases](../../userland/sendmail/suite).

> [!NOTE]
> **What's missing:** Logins of clients at its mail server (`AUTH`), filters (milter), and what the rules and tables of `sendmail.cf` can change, other than `/etc/mail/access`. [Limits](#limits) has more.

**On this page:** [Usage](#usage) · [Options](#options) · [Relay](#relay) · [The mail server](#the-mail-server) · [Logins](#logins) · [Aliases](#aliases) · [Forwarding](#forwarding) · [Mailboxes](#mailboxes) · [Environment](#environment) · [Files](#files) · [Limits](#limits) · [Exit status](#exit-status) · [Related](#related)

## Usage

```
sendmail [OPTION ...] [RECIPIENT ...]
sendmail -bd [-qTIME] [OPTION ...]
sendmail -q [TIME] [-qI ID] [-qR PART] [-qS PART]
mailq [-qI ID] [-qR PART] [-qS PART]
newaliases
```

Read a message from standard input and send it. The options and what they print follow the sendmail command of Sendmail 8.18.1.

The message goes to the mail server of SMTPHOST and SMTPPORT, to the relay of `/etc/mail/sendmail.cf`, or else to the server of this host on port 25. A mail server on this host gets every message. When it does not answer, or when the relay is another host, mail for this host goes to its mailboxes, and mail for other hosts goes to the relay. What the relay does not take now waits in the queue, and `sendmail -q` tries it again. A relay that has TLS gets the message over TLS.

With `-bd` it is the mail server itself, which takes mail over the network and gives it to the mail servers of other domains. See [The mail server](#the-mail-server) below.

Mail is for this host if its address has no domain, or has the name of this host, its name without the domain, localhost, a loopback address in brackets, or a name in `/etc/mail/local-host-names` or in a line Cw or Fw of `/etc/mail/sendmail.cf`. The part of a name after a plus sign is left out when no alias and no account has the whole name. While `/etc/mail/local-host-names` or `/etc/hosts` exists and cannot be read, or a file that Fw names, mail with another domain waits in the queue, unless a mail server on this host takes it.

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
  List the messages in the queue: the ID, the size without the header, the time, the sender, why the message waits, and its recipients. An asterisk marks a message that is being sent. With `-qI`, `-qR`, or `-qS`, list only those. With `-v` the list is the same, and has no priorities. When there is a queue of the mail server too, both are listed, with a line above each. `-Ac` and `-Am` choose one of them.

- **`-bd`**, **`-bD`**\
  Run the mail server, in the background or in the foreground. The name smtpd does the first.

- **`-bs`**\
  Talk SMTP over standard input and output. When that is a connection, as [inetd(8)](inetd.md) makes one, the other end is a client of the mail server. Otherwise it is a program of this host, whose messages go the same way as others of its user.

- **`-bh`**, **`-bH`**\
  Print nothing. The original keeps notes about the hosts that it could not reach, and this command does not.

- **`-bi`**\
  Read the aliases, name the lines that are wrong, and count the rest. The aliases need no other form, so nothing is written.

- **`-q[TIME]`**\
  Try each message in the queue once. With a time, such as 15m or 1h30m, do so again and again in the background. A number alone counts minutes. When root does it, that is the queue of the mail server as well. `-qp` is the same as `-q`, with five seconds when no time follows. There is one process for it in any case.

- **`-qI ID`**, **`-qR PART`**, **`-qS PART`**\
  Try only the messages with this in their ID, in a recipient, or in the sender. The text follows the letter without a space. With ! before the letter, try only the others. When everybody has the message and only a report about it is left, `-qR` looks at the sender, who gets the report.

- **`-qf`**\
  Stay in the foreground.

- **`-odb`**, **`-odi`**\
  Send the message now, and wait for the result. The original does the first in the background.

- **`-odq`**, **`-odd`**\
  Only put the message in the queue.

- **`-oem`**, **`-oep`**, **`-oew`**, **`-oee`**, **`-oeq`**\
  Choose what happens when a recipient is refused. With m, p, and w, as by default, a report goes to the sender. With e, the exit status is then zero. With q, there is no report and only the exit status tells.

- **`-N WHEN`**\
  Choose when the sender gets a report: never, or success, failure, delay, or several of them with commas between them. Without it the sender hears of failures and delays. A relay that offers DSN (RFC 3461) reports a success itself, and otherwise sendmail does.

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
  Set an option by its name or its letter: AliasFile (A), DeliveryMode (d), ErrorMode (e), IgnoreDots (i), MeToo (m), QueueDirectory (Q), and Verbose (v). The queue needs an absolute path. MeToo can only be on, as with `-m`. The options of the mail server below can follow `-O` by their names.

- **`-C FILE`**\
  Read this file in place of `/etc/mail/sendmail.cf`.

- **`-Ac`**, **`-Am`**\
  Give the message to the mail server, as without them, or do what that server does. With `-Am` the queue is `/var/spool/mqueue`, and unless a relay is named, mail for other domains goes to their mail servers.

- **`--login NAME`**\
  Add a name to `/etc/mail/logins`, or change its password, which comes from the terminal or from standard input. See [Logins](#logins) below. The original has no such option.

- **`-m`**\
  Send to the caller too when an alias names the caller, which is always done.

## Relay

These lines of `/etc/mail/sendmail.cf` name a relay that is used for all users, and its port, which is 25 without the second line. At port 465 the relay speaks TLS from the first byte:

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

- **`CwNAME ...`**, **`FwFILE`**\
  More names of this host, and a file with one on each line. With Fw-o the file need not exist.

Besides these, only the options of the mail server count. The original reads all lines.

A line of `/etc/mail/authinfo` has a relay, by its name or its address, and how to sign in there:

```
    AuthInfo:mail.example.org "U:ann" "P:secret"
```

A line without a name counts for all relays that have none of their own. I: is the name that signs in, and U: the user to act as, if that is another one. P: is the password, and M: the mechanisms to use, of PLAIN, LOGIN, CRAM-MD5, and SCRAM-SHA-256. An equals sign in place of the colon means that the text is in Base64. R: is for a mechanism that is not here. This command reads the text itself, and not the table that makemap makes of it.

The password goes only over TLS, to a relay whose certificate is for that name and comes from an authority that counts, or to this host. Otherwise, and when the login fails, the message waits in the queue. A file that everybody can read is refused. Give it to root and the group mail, with the mode 640, if this command is installed with the rights of that group. Otherwise mail of other users to a relay waits until root runs the queue.

Without a login, TLS keeps others from listening, but the certificate is not looked at, as in the original.

## The mail server

`sendmail -bd -q15m` waits at port 25 for mail and tries the queue every fifteen minutes. Without `-q` it tries it once when it starts. Without a line that names a port, only this host reaches it, at 127.0.0.1. This line of `/etc/mail/sendmail.cf` opens it to others, and the next one adds port 465:

```
    O DaemonPortOptions=Port=25
    O DaemonPortOptions=Port=465, Modifier=s
    O ServerCertFile=/etc/mail/tls/server.pem
    O ServerKeyFile=/etc/mail/tls/server.key
```

Every client gets a process of its own. That process reads the settings, the aliases, and the certificate again, so a change of them counts for the next client. Then it takes the rights of the owner of the queue, or of the user mail, or else nobody, if root owns it. What it takes goes into `/var/spool/mqueue` before it says so, and other processes, which root starts, deliver it.

The server takes mail from everybody for the aliases and accounts of this host, and for postmaster, which means root if there is no such name. It passes mail on to other domains only for this host, for clients that log in, and for clients that these files name, or to domains that they name:

- **`/etc/mail/relay-domains`**\
  Domains, addresses, and the first parts of addresses, one on each line. A domain stands for all that are in it. A client has the name that the name servers give for its address, if that name leads back to the address.

- **`/etc/mail/access`**\
  A client, a sender, or a recipient, and what holds for it: OK, [Relay](#relay), REJECT, DISCARD, SKIP, or a reply such as ERROR:5.7.1:550 text. Connect:, From:, and To: before it say which of the three is meant, and a line without one counts for each. It is read as text, and not from the table that makemap makes of it. A value that is not known counts as REJECT.

```
    Connect:192.0.2           RELAY
    Connect:bad.example       REJECT
    From:offers@far.example   550 No offers here
    To:old@example.org        ERROR:5.1.1:550 Ann has left
```

When one of these files cannot be read, clients are told to come back later. A sender needs a domain that exists, unless the client may send to everybody. Each line of a client ends with a carriage return and a line feed, and one that ends in another way ends the connection.

These options count, in lines such as O `MaxMessageSize=10000000`, or with `-O`:

- **`DaemonPortOptions=NAME=VALUE`**, **`...`**\
  A port to wait at: Port, Addr, Family (inet or inet6), Name, and Modifier, with s for TLS from the first byte, S for no STARTTLS, and O for a port that the server can do without. Each such line adds one. With the modifier a a client there has to log in before it sends, and with A it cannot log in.

- **`AuthMechanisms=NAME ...`**\
  The ways to log in, of PLAIN, LOGIN, and SCRAM-SHA-256. Without it nobody can.

- **`ServerCertFile=FILE`**, **`ServerKeyFile=FILE`**\
  The certificate and its key. With them the server offers STARTTLS.

- **`MaxMessageSize=BYTES`**\
  The largest message, 100 MiB by default, or 0 for any.

- **`MaxRecipientsPerMessage=N`**, **`BadRcptThrottle=N`**, **`MaxHopCount=N`**\
  How many recipients a message can have (1000), after how many refused ones each other answer waits for a second (3), and how many mail servers can have had the message (25).

- **`MaxDaemonChildren=N`**, **`ConnectionRateThrottle=N`**\
  How many clients there can be at once (40), and how many new ones in a second (any). One address can have ten connections. Others are told to come back later.

- **`MinFreeBlocks=N`**\
  How many blocks have to be free on the disk of the queue (100).

- **`Timeout.command=TIME`**, **`Timeout.datablock=TIME`**\
  How long the server waits for a command (5m) and for more of a message (3m). A client that sends no message for an hour has to go in any case.

- **`Timeout.queuewarn=TIME`**, **`Timeout.queuereturn=TIME`**\
  When the sender hears that a message still waits (4h, or 0 for never), and when it goes back (5d). These two count for the queue of all users too.

- **`PrivacyOptions=WORD`**, **`...`**\
  needmailhelo, novrfy, noexpn, noreceipts, nobodyreturn, goaway, and public. By default a client has to greet, and EXPN is refused. VRFY answers only those who may send to everybody.

- **`PidFile=FILE`**\
  Where the number of the server's process is, `/run/sendmail.pid` by default.

Mail for another domain goes to the hosts that its MX records name, the best first, or else to the host with its name. When one cannot be reached, or puts the message or some of its recipients off, these go to the next one at once, and what no host takes is tried again later. What a host refuses for good goes back to the sender. One that refuses at the greeting or at EHLO takes no mail at all, so the next one gets it, and it goes back when all of them do. When a connection breaks after the end of the message, the host may have it, so it waits, and no other host gets it at once. A host that offers TLS gets the message over TLS, whatever its certificate says, and without TLS if that fails. A domain without a name server's answer gets it later. A domain that is not there, one that takes no mail (RFC 7505), and one whose mail leads back to this host return it to the sender at once.

## Logins

A client that logs in may send to everybody, from wherever it comes. This opens port 587, where each client has to, to the accounts of this host:

```
    O DaemonPortOptions=Port=587, Modifier=a
    O AuthMechanisms=PLAIN LOGIN SCRAM-SHA-256
```

The server offers it only inside TLS, so it needs a certificate. Names and passwords come from two places:

- **`/etc/mail/logins`**\
  Names for mail alone, each with a password of its own, as `--login` writes them. A line has a name, a colon, and what SCRAM-SHA-256 keeps of a password (RFC 5803), from which nobody can read it. The line Klogins hash FILE names another file. One that others can read is refused. A name that is there has only this password, also when an account is called so. If that account is locked or has expired, the name cannot log in.

- **`The accounts`**\
  Any other name is an account of this host, with its own password, on Linux and Breenix. The rules in `/etc/pam.d/smtp`, or else `/etc/pam.d/other`, decide on Linux, and may use pam\_faillock(8). Root, accounts whose shell is not in `/etc/shells`, and those that are locked or have expired cannot log in. SCRAM-SHA-256 works only for the names in the file, since an account does not keep what it needs.

A wrong login gets the same answer in each case, after three seconds, and the third one ends the connection. An address with ten of them has to wait for a minute, and for twice as long after each further one, up to an hour. This host does not wait. The system log has who logged in and who was refused, but a name that is not known only as UNKNOWN, since it can be a password.

The From field of a message can name anybody, as for a client in relay-domains.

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

SMTPHOST and SMTPPORT name the relay, TMPDIR is the folder for the copy of the message, and TZ is the time zone. In a process that got the rights of another user or group with the command, they are ignored, and `-C`, `-oQ`, and `-oA` are refused. Root keeps them where the command only gives the rights of a group.

## Files

- **`/etc/mail/aliases`**, **`/etc/aliases`**\
  Aliases.

- **`/etc/mail/local-host-names`**\
  More names of this host, one on each line.

- **`/etc/mail/sendmail.cf`**, **`/etc/mail/authinfo`**\
  The relay, and how to sign in there. The first has the options of the mail server too.

- **`/etc/mail/relay-domains`**, **`/etc/mail/access`**, **`/etc/mail/logins`**\
  Who may send through the mail server.

- **`/var/spool/mqueue`**\
  The queue of the mail server. When root starts the server and there is none, it is made for root and the group of the user mail. So is a queue that `-oQ` names. The server does not start with a queue that this user cannot write.

- **`/var/spool/mqueue-client`**\
  The queue of the users. It must exist, and its user must have the right to write it. Each message has two files, with the text and with the envelope. When there is no room for a new envelope, the queue is not run, since nobody could note who has a message by then. That error is in the system log. A message that all have stays while its sender is still to hear of that, and the next run makes the report. A report can come twice when a run is ended in between. Their format is that of this command. Files of the original are refused, and so are those of a newer version with lines that this one does not know: they stay as they are, and the log names them.

## Limits

Refused with an error: the modes `-ba`, `-bP`, and `-bt`, `-qG`, `-qQ`, the options `-c`, `-d`, `-D`, `-e`, `-M`, `-p`, `-P`, `-Q`, `-s`, `-T`, `-U`, and `-X`, and all other names and letters of `-O` and `-o`.

A login is not bound to its TLS connection (SCRAM-SHA-256-PLUS), and a client cannot act for another user. AuthOptions and the class TrustAuthMech do not count. The mail server has no ETRN, no DELIVERBY, no EXPN, no filters (milter), and no rules of its own: the lines of sendmail.cf with S and R do not count, nor do the tables mailertable, virtusertable, and genericstable. In Cw and Fw, macros, other classes, programs, and tables are left out. An address with a character outside ASCII is refused. In `/etc/mail/access`, a recipient with DISCARD loses the message, and the others get it.

The host in DS is called itself, and never a mail exchanger of its domain. Addresses in the message's own fields get a domain and are otherwise sent as written.

A message waits for five days unless an option says otherwise, and then the sender gets it back. A report that cannot be delivered goes to postmaster, or to root when nobody has that name. If root refuses it too, the message is tried until that time is over and then dropped, which the system log says. An alias that leads to more recipients than fit in an envelope of 8 MiB is refused, with a report to the sender.

Headers may occupy 64 KiB. Header lines hold up to 998 bytes. Body lines split at 998 bytes. A bare carriage return ends a line. The envelope accepts 1024 recipients of up to 254 bytes each.

An alias called owner-NAME does not get the reports about the list NAME: they go to the sender.

While it is sent, the message is in a file without a name in TMPDIR, or `/tmp`.

## Exit status

Zero means that every recipient got the message, that the relay took it, or that it waits in the queue. A refusal gives 67 for an unknown recipient, 69 for another lasting reason, and 75 for one that may pass when the message could not be put in the queue either. If one of several refusals may pass, the status is 75. Others can have the message by then, so send it again only to the refused, whom the report names. A wrong option or address gives 64, wrong aliases give 70 with `-bi`, and a queue without an absolute path gives 78. Standard error names each refused recipient only when the report could not be sent.

## Related

[mail(1)](mail.md), [cron(8)](cron.md), [inetd(8)](inetd.md), [logger(1)](logger.md), [syslogd(8)](syslogd.md)

[Manual page](../../userland/man/pages/man8/sendmail.8) · [All commands](README.md)
