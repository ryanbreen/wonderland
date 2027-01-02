<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/ssh-keygen.1. Do not edit it by hand. -->

# ssh-keygen

Make, show, change, convert, and certify keys for SSH, and sign files.

Compared with **OpenSSH 10.0p1**, the version in Debian 13, in 54 of its [55 test cases](../../userland/ssh-keygen/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

> [!WARNING]
> This program has had no outside audit. Do not rely on it to protect secrets.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Keys with a passphrase](#keys-with-a-passphrase) · [Lines of revoked keys](#lines-of-revoked-keys) · [Groups](#groups) · [Allowed signers](#allowed-signers) · [Exit status](#exit-status) · [Environment](#environment) · [Files](#files) · [Limits](#limits) · [Related](#related)

## Examples

Make a key, with a passphrase, and show the line for the server.

```sh
ssh-keygen -C una@laptop
cat ~/.ssh/id_ed25519.pub
```

Make a key for a program that logs in by itself, without a question.

```sh
ssh-keygen -q -N '' -C backup -f ~/.ssh/backup
```

Show the fingerprint of a server's key, on the server, to compare it with what ssh asks about.

```sh
ssh-keygen -l -v -f /etc/ssh/ssh_host_ed25519_key.pub
```

Forget a server that was set up again.

```sh
ssh-keygen -R web.example.com
ssh-keygen -R '[web.example.com]:2222'
```

Give a key a new passphrase.

```sh
ssh-keygen -p -f ~/.ssh/id_ed25519
```

Give una a certificate for her key, for a week, with which she can log in as una on each server that trusts ca. Look at it, and give a server one for its key.

```sh
ssh-keygen -f ca -C 'the authority of example.com'
ssh-keygen -s ca -I una@laptop -n una -V +1w id_ed25519.pub
ssh-keygen -L -f id_ed25519-cert.pub
ssh-keygen -s ca -I web -h -n web.example.com ssh_host_ed25519_key.pub
```

Sign a file, and check it on another computer, whose file of signers has the public key.

```sh
ssh-keygen -Y sign -f ~/.ssh/id_ed25519 -n file notes.txt
echo "una@example.com $(cat id_ed25519.pub)" >>signers
ssh-keygen -Y verify -f signers -I una@example.com -n file \
    -s notes.txt.sig <notes.txt
```

Let git sign each commit, and check the signatures.

```
git config gpg.format ssh
git config user.signingkey ~/.ssh/id_ed25519.pub
git config gpg.ssh.allowedSignersFile ~/.ssh/signers
git commit -S -m 'Say more'
git log --show-signature
```

Take back the certificates 7 to 9 and a lost key, for a server with `"RevokedKeys /etc/ssh/revoked"` in [sshd\_config(5)](sshd_config.5.md).

```sh
echo 'serial: 7-9' | ssh-keygen -k -f revoked -s ca.pub - lost.pub
ssh-keygen -Q -f revoked id_ed25519-cert.pub
```

Make groups of 3072 bits for the key exchange of a server of your own, which takes some minutes.

```sh
ssh-keygen -M generate -b 3072 candidates
ssh-keygen -M screen -f candidates groups
```

## Usage

```
ssh-keygen [-q] [-t KIND] [-b BITS] [-C COMMENT] [-f FILE] [-N PASSPHRASE] [-m FORM]
           [-a ROUNDS] [-Z CIPHER] [-O OPTION] [-w PATH]
ssh-keygen -K [-w PATH]
ssh-keygen -A [-f FOLDER]
ssh-keygen -p [-f FILE] [-P OLD] [-N NEW] [-m FORM] [-a ROUNDS] [-Z CIPHER]
ssh-keygen -c [-f FILE] [-P PASSPHRASE] [-C COMMENT] [-a ROUNDS] [-Z CIPHER]
ssh-keygen -y | -B | -l [-v] [-E HASH] [-f FILE]
ssh-keygen -e | -i [-m FORM] [-f FILE]
ssh-keygen -D READER [-lBv] [-E HASH]
ssh-keygen -s KEY -I ID [-D READER] [-hqU] [-n NAMES] [-V TIMES] [-z NUMBER]
           [-O LIMIT] [-t ALGORITHM] [-P PASSPHRASE] FILE...
ssh-keygen -L [-E HASH] [-f FILE]
ssh-keygen -M generate | screen [-b BITS] [-f NUMBERS] [-O OPTION] FILE
ssh-keygen -k -f LIST [-u] [-s KEY] [-z NUMBER] [-C COMMENT] FILE...
ssh-keygen -Q -f LIST [-l] [FILE...]
ssh-keygen -F HOST [-l] [-f FILE]
ssh-keygen -R HOST [-f FILE]
ssh-keygen -H [-f FILE]
ssh-keygen -r HOST [-g] [-O hashalg=HASH] [-f FILE]
ssh-keygen -Y TASK [-O OPTION] [-f FILE] [-n USE] [-I NAME] [-s SIGNATURE] [-r FILE]
           [FILE...]
```

A key for [ssh(1)](ssh.md) is a pair of files. The private key, such as `~/.ssh/id_ed25519`, stays with you. The public one has the same name with `.pub` at its end, and you add its line to `~/.ssh/authorized_keys` on each server that you want to log in to.

Without another task, ssh-keygen makes a pair. It asks where to, and for a passphrase, which locks the private key: whoever gets the file then still needs the passphrase. [ssh-agent(1)](ssh-agent.md) keeps you from typing it each time. An empty passphrase leaves the file unlocked. When a question gets no answer, because you cancel it, because the program of `SSH_ASKPASS` fails, or because the standard input cannot be read, nothing is saved. Only a new key can do without one: it gets no passphrase when the standard input ends before the first answer.

The private key gets the mode 0600, and the folder `~/.ssh` the mode 0700. When the file is there already, ssh-keygen asks before it writes over it, also with `-q`. A file that another program puts there after that look stays, and ssh-keygen ends with an error.

The other options look at a key that is there, change it, sign with it, or look after files of known hosts.

## Options

### New keys

- **`-t KIND`**\
  ed25519, which is usual, ecdsa, or rsa, or ed25519-sk or ecdsa-sk for a key in a security key. rsa-sha2-256 and rsa-sha2-512 are the same as rsa.

- **`-b BITS`**\
  The size. For ecdsa it chooses the curve: 256, which is usual, 384, or 521. For rsa it is from 1024 to 8192, and 3072 is usual. A key of ed25519 has only one size.

- **`-C COMMENT`**\
  What stands beside the key in both files. It is USER@HOST otherwise.

- **`-f FILE`**\
  The file of the private key. The public one goes to FILE.pub.

- **`-N PASSPHRASE`**\
  The new passphrase, in place of the question. ssh-keygen hides it from those who list the processes at once, but your shell may keep it in its history.

- **`-A`**\
  Make each key of a host that is missing in `/etc/ssh`: `ssh_host_rsa_key`, `ssh_host_ecdsa_key`, and `ssh_host_ed25519_key`. They have no passphrase. With `-f`, they go into etc/ssh of that folder. A key that another program makes in the meantime stays, so that several runs at once are safe.

- **`-m FORM`**\
  The form of the file: RFC4716, which stands for OpenSSH's own form here, PKCS8, or PEM. A key of ed25519 always gets OpenSSH's form.

- **`-a ROUNDS`**\
  How much work it is to try one passphrase. 24 is usual, and 10000 the most. It counts only for OpenSSH's form.

- **`-Z CIPHER`**\
  What locks the file: aes256-ctr, which is usual, aes192-ctr, aes128-ctr, aes256-cbc, aes192-cbc, aes128-cbc, 3des-cbc, `aes256-gcm@openssh.com`, `aes128-gcm@openssh.com`, or `chacha20-poly1305@openssh.com`. It counts only for OpenSSH's form.

- **`-q`**\
  Say nothing.

### Keys in security keys

A security key is a small device that you plug in, which makes signatures when somebody touches it. A key of the kind ed25519-sk or ecdsa-sk has its private half in the device, which never gives it away. The private file only tells the device which key it is, so a thief needs the device too. Such a key logs in, signs files, and can be an authority, as each other key. This works with devices for FIDO2 on USB.

On Linux and Breenix, your user has to be able to write to the `/dev/hidraw` file of the device, as systemd, and Breenix itself, arrange it for whoever sits at the computer. On Breenix, a device behind a USB hub is not seen. On FreeBSD, the device is one of u2f(4), such as `/dev/u2f/0`, and root puts users into the group u2f with pw groupmod u2f `-m` una. Where the system has no u2f(4), it is one of uhid(4), and root sets who may use it. On macOS, a program needs no file for it. When macOS does not let ssh-keygen use the device, the error says so: turn on your terminal in System Settings, under Privacy & Security, Input Monitoring.

A new key can take the place of one that the security key keeps. So ssh-keygen asks about its files and their passphrase first, and sees whether it can write there, before the device hears of the new key. Then comes the question about the key in the device. If the file cannot be written after all, the new key goes into FILE.new beside it, and ssh-keygen names that file and ends with status 1.

- **`-K`**\
  Save the keys that the security key keeps for SSH into files in this folder, such as `id_ed25519_sk_rk`. It asks for the PIN.

- **`-w PATH`**\
  The security key, if it is not the one that is plugged in: the path of a device, or the socket of a program that acts as one. On macOS a device has a number in place of a path, such as 0x100000b01, which hidutil list shows as its RegistryID. `SSH_SK_PROVIDER` can name it too.

- **`-O OPTION`**\
  For a new key of these kinds:

  - **`resident`**\
    Let the security key keep the key, so that `-K` of this program and of [ssh-add(1)](ssh-add.md) find it on another computer. Whoever has the device and its PIN can do that too.

  - **`verify-required`**\
    Ask for the PIN for each signature.

  - **`no-touch-required`**\
    Sign without a touch. Servers refuse such a signature, except where a line of `authorized_keys` has no-touch-required.

  - **`application=NAME`**\
    What the key is for. It begins with ssh:, which is also the usual one. A security key keeps one key of each kind for an application and a user.

  - **`user=NAME`**\
    The user that a resident key belongs to, for several of them.

  - **`device=PATH`**\
    The same as `-w`.

  - **`challenge=FILE`**\
    What the maker's certificate of the device is to sign: the bytes of FILE, and not a number by chance.

  - **`write-attestation=FILE`**\
    Save what the device says about itself, for those who want to check which device made the key. FILE cannot be one of the two files of the key.

### Keys that are there

These take the file of `-f`, or ask for one.

- **`-p`**\
  Change the passphrase. It writes the file again, and so can change its form with `-m`, its rounds with `-a`, and its cipher with `-Z` too.

- **`-c`**\
  Change the comment, in both files. The private one is written again in OpenSSH's form, with the rounds of `-a` and the cipher of `-Z` if it has a passphrase.

- **`-P PASSPHRASE`**\
  The passphrase that the key has, in place of the question.

- **`-y`**\
  Print the public key of a private one, in one line.

- **`-l`**\
  Print the fingerprint of a key, with its size, its comment, and its kind. FILE can be a private key, a public key, a certificate, or a file with several lines, such as `authorized_keys`. With `-v`, a picture of the fingerprint follows, which is easier to compare by eye.

- **`-E HASH`**\
  The hash of the fingerprint: sha256, which is usual, or md5.

- **`-B`**\
  Print a fingerprint made of words that can be spoken.

- **`-e`**\
  Print the public key of FILE in the form of `-m`: RFC4716, which is usual, PKCS8, or PEM.

- **`-i`**\
  Read a public key in that form, and print the line for `authorized_keys`.

- **`-D READER`**\
  Print the public keys of a smart card for identities (PIV), as lines for `authorized_keys`. With `-l` or `-B`, print their fingerprints. READER is internal for the card that is in a reader, the beginning of the name of a reader, or the socket of a program that acts as one. With `-s`, the key of the authority is in the card, KEY is its public one, and ssh-keygen asks for the PIN.

- **`-r HOST`**\
  Print the records of the key for DNS, by which ssh can know HOST (SSHFP). Without `-f`, these are those of the keys in `/etc/ssh`.

- **`-g`**\
  Print them in the general form, for a server that does not know SSHFP.

- **`-O hashalg=HASH`**\
  Print only the record with this hash: sha1 or sha256.

### Certificates

A certificate is a public key that an authority has signed, which is a key itself. A server that trusts the authority, by TrustedUserCAKeys in [sshd\_config(5)](sshd_config.5.md) or a line with cert-authority in `authorized_keys`, lets in everyone who has a certificate of it. A client trusts each server that has one after a line with `@cert-authority` in `known_hosts`. So no server needs a list of keys, and no user is asked about a new server.

- **`-s KEY`**\
  Sign the public key of each FILE with the private KEY of an authority. The certificate of web.pub goes to web-cert.pub, where [ssh(1)](ssh.md) and [ssh-add(1)](ssh-add.md) look for it. A FILE that is a private key stands for its public one.

- **`-I ID`**\
  The name of the certificate, which servers write into their logs. `-s` needs it.

- **`-n NAMES`**\
  The users or the hosts that it is good for, with commas between them. [ssh(1)](ssh.md) and [sshd(8)](sshd.md) refuse a certificate without any, except where a line of `authorized_keys` names the authority.

- **`-h`**\
  Make a certificate for a host, and not for a user.

- **`-V TIMES`**\
  When it is good: START:END, or +TIME, which is from now on and for that long. It is good for ever otherwise. START and END can each be

  - YYYYMMDD, YYYYMMDDHHMM, or YYYYMMDDHHMMSS, in the time of this computer, or in UTC with a Z at its end;
  - `-TIME` or +TIME, before or after now, such as `-1h` or +4w2d, with s, m, h, d, and w;
  - 0x and a hexadecimal number, the seconds since 1970;
  - always as START, and forever as END.

  A time in the summer is read as one of the winter: 20260701 in New York begins at 1:00 of that day. The original does so too. Z has no such doubt.

- **`-z NUMBER`**\
  The number of the certificate, which is 0 otherwise. With a + in front, each further FILE gets the next number.

- **`-O LIMIT`**\
  What the certificate allows. A user may do everything otherwise: open a terminal, and forward ports, the agent, and X11. Each `-O` changes that, from the first one to the last one:

  - **`clear`**\
    Allow nothing. What follows can allow some of it again.

  - **`no-pty`**, **`no-port-forwarding`**, **`no-agent-forwarding`**, **`no-X11-forwarding`**, **`no-user-rc`**\
    Allow no terminal, no forwarding of that kind, or no `~/.ssh/rc`. With permit in the place of no, allow it.

  - **`force-command=COMMAND`**\
    Run only this command.

  - **`source-address=LIST`**\
    Take the certificate only from these addresses and networks, such as 192.0.2.7,2001:db8::/32.

  - **`verify-required`**, **`no-touch-required`**\
    For a key in a security key: servers want its PIN for each login, or let it log in without a touch.

  - **`critical:NAME=VALUE`**, **`extension:NAME=VALUE`**\
    Something else, with or without a value. A server that does not know NAME refuses the certificate for critical, and ignores extension.

- **`-U`**\
  The private KEY is in your agent (see [ssh-agent(1)](ssh-agent.md)), and KEY names the file of its public one.

- **`-t ALGORITHM`**\
  How a key of RSA signs: rsa-sha2-512, which is usual, rsa-sha2-256, or ssh-rsa, whose SHA-1 only old programs still take.

- **`-L`**\
  Print what is in each certificate of a file, or of the standard input for `-f` `-`. A certificate whose signature is wrong is not shown.

### Lists of revoked keys

Such a list takes keys and certificates away before their time, for example after somebody lost a laptop. [sshd(8)](sshd.md) reads one with RevokedKeys, [ssh(1)](ssh.md) with RevokedHostKeys, and `-Y` verify with `-r`.

- **`-k -f LIST FILE...`**\
  Make LIST. Each FILE has public keys and certificates, one on each line, as a `.pub` file does, or lines that say more, which [Lines of revoked keys](#lines-of-revoked-keys) describes. `-` is the standard input. A list is replaced as a whole, and has to be wherever you copy it, because the format has no end mark: one that is cut off between two of its parts reads as a whole list. A key takes all certificates for it along. A certificate goes by its serial number, or by its ID if it has no number. A list that names the number 0 counts as damaged.

- **`-u`**\
  With `-k`, add to the LIST that is there.

- **`-s KEY`**\
  The public key of the authority whose certificates the serial numbers and the IDs in FILE are about. none stands for every authority.

- **`-z NUMBER`**\
  The version of LIST, which is for you alone. `-C` puts a comment into it.

- **`-Q -f LIST [FILE...]`**\
  Tell whether the first public key or certificate in each FILE is on LIST. The status is 0 only when none is. With `-l`, print what is on LIST first.

### Signatures of files

A signature shows who made a file, and that nobody changed it since. The key can be any one of these, also with a certificate, and git uses them when gpg.format is ssh. Each signature is for one use, which `-n` names: one that was made for file is no good for git.

- **`-Y sign -f KEY -n USE [FILE...]`**\
  Sign each FILE, and put the signature into FILE.sig. Without a FILE, or with `-`, sign the standard input, and print the signature. KEY is a private key, or a public key or a certificate. Then its private half is in your agent (see [ssh-agent(1)](ssh-agent.md)), or in the file with the same name without `.pub` or `-cert.pub`. With `-U`, it has to be in the agent. ssh-keygen asks before it writes over a signature.

- **`-Y verify -f SIGNERS -I NAME -n USE -s SIGNATURE`**\
  Check the signature of the standard input, and that the key belongs to NAME by the file SIGNERS, which [Allowed signers](#allowed-signers) describes. The status is 0 only when all of this is right. With `-q`, only the status tells.

- **`-Y check-novalidate -n USE -s SIGNATURE`**\
  Check the signature alone. This does not tell who made it: compare the fingerprint that it prints.

- **`-Y find-principals -f SIGNERS -s SIGNATURE`**\
  Print the names in SIGNERS that the key of the signature may sign for. This does not check the signature.

- **`-Y match-principals -f SIGNERS -I NAME`**\
  Print the names of each line in SIGNERS that is about NAME.

- **`-O hashalg=HASH`**\
  With sign: hash the file with sha512, which is usual, or sha256.

- **`-O verify-time=TIME`**\
  Check the times in SIGNERS and in certificates for this time, and not for now: YYYYMMDD, YYYYMMDDHHMM, or YYYYMMDDHHMMSS, with a Z at the end for UTC.

- **`-O print-pubkey`**\
  Print the public key of the signer too, for verify and check-novalidate.

- **`-r FILE`**\
  With verify: refuse the keys in FILE, which has a public key on each line, or is a list of revoked keys in OpenSSH's form (KRL).

### Known hosts

These take `~/.ssh/known_hosts`, or the file of `-f`.

- **`-F HOST`**\
  Print the lines of HOST, also those with a hashed name. With `-l`, print the fingerprints. With `-H`, print the names as hashes. The status is 1 when there is none. A host on another port than 22 is written as \[HOST]:PORT.

- **`-R HOST`**\
  Remove the lines of HOST, such as after the server got a new key. The old file stays as `known_hosts.old`.

- **`-H`**\
  Put a hash in place of each name, so that someone who gets the file does not learn where you log in. The old file stays as `known_hosts.old`, and still has the names: remove it. Names with wildcards stay as they are.

`-R` and `-H` leave the file as it is when it has a line that they do not understand.

### All

- **`-v`**\
  Say more about what is done. Up to three of them say more.

- **`--help`**\
  Show a summary of the options.

- **`--version`**\
  Show the version.

## Keys with a passphrase

OpenSSH's own form needs one more program for a passphrase: bcrypt-pbkdf, from `https://github.com/ryanbreen/bcrypt-pbkdf`. It makes the secret that locks the key out of the passphrase. ssh-keygen looks for it in the folders of PATH, as [ssh(1)](ssh.md) does. Without it, ssh-keygen says so and ends with an error, and never writes the key without its lock. A key of ecdsa or rsa can have the form of PKCS8 instead, which needs no other program.

## Lines of revoked keys

A FILE of `-k` can have these lines beside plain keys. What follows a # does not count, and a word can have capital letters.

- **`serial: NUMBER[-NUMBER]`**\
  The certificates with this serial number, or with the numbers from the first to the last. It is decimal, octal after 0, or hexadecimal after 0x.

- **`id: ID`**\
  The certificates with this ID.

- **`key: KEY`**\
  A public key. If KEY is a certificate, the key in it.

- **`sha1: KEY`**, **`sha256: KEY`**\
  The same, but the list gets only the hash of the key, which is shorter.

- **`hash: FINGERPRINT`**\
  The key with this fingerprint, as `-l` and the logs of [sshd(8)](sshd.md) print it: SHA256: and the letters after it.

## Groups

With a key exchange whose name begins with diffie-hellman-group-exchange, the server chooses the prime. [sshd(8)](sshd.md) takes one from its ModuliFile, which is `/etc/ssh/moduli`, and `-M` makes such files. It takes two steps: one finds numbers that no small number divides, and the other tests them. Each adds lines to the end of FILE.

- **`-M generate [-b BITS] FILE`**\
  Look through a range of numbers that starts at a random place, and write those that can be good. The prime has 2048 bits, or BITS, from 512 to 10240. These options change the range:

  - **`-O bits=BITS`**\
    The same as `-b`.

  - **`-O start=NUMBER`**\
    Start at this number, in hexadecimal digits.

  - **`-O memory=MIB`**\
    Use so much memory for the range, from 8 to 127. More of it holds more numbers.

- **`-M screen [-f NUMBERS] FILE`**\
  Test the numbers in the file NUMBERS, or from the standard input, and write those that are safe primes: primes p for which (p `-` 1) / 2 is a prime too. `-v` tells about each. These options change the work:

  - **`-O generator=N`**\
    Write only groups with this generator, which is 2, 3, or 5. Otherwise it is the smallest of these that fits.

  - **`-O prime-tests=N`**\
    Test each prime so many times with random numbers. It is 100 otherwise.

  - **`-O start-line=N`**, **`-O lines=N`**\
    Begin at this line, and look at so many lines, as when several computers share the work.

  - **`-O checkpoint=FILE`**\
    Write down in FILE how far the work has come, and go on from there the next time.

A line of such a file has seven parts with blanks between them: the time; the type, 2 for a safe prime, and 4 for a number whose double and one may be one; the tests that it has had, as a sum of 2 for the search and 4 for the random numbers; how many of those; the bits, less one; the generator, or 0; and the number in hexadecimal digits. # starts a comment.

## Allowed signers

The file for `-Y` has a line for each key. Empty lines, and lines that begin with #, do not count. A line has these parts, with blanks between them:

- the names that the key may sign for, such as `una@example.com`, with commas between them. In a name, \* stands for any text, and ? for one character. A name with ! in front is left out;
- options, if any, with commas between them;
- the public key, as it is in a `.pub` file.

The options are these:

- **`cert-authority`**\
  The key is that of an authority. It does not sign itself, but whoever has a certificate of it can, for the names that are both in the certificate and in this line.

- **`namespaces="USES"`**\
  Take the key only for these uses. The list can have \* and !, as the names can.

- **`valid-after="TIME"`**, **`valid-before="TIME"`**\
  Take the key only from this time on, or until this time.

## Exit status

0 when all went well. 1 when it could not be done, `-F` found nothing, or an option does not exist. 1 also when `-L` found no certificate. 255 for an option that is not supported or has a wrong value, for a key that cannot be read, and for a signature that is not good. For `-Y` match-principals, the original has numbers of its own, which are the same here: 210 when no line is about NAME, 232 when the file cannot be read, and 246 or 252 for a line that is wrong.

## Environment

- **`SSH_ASKPASS`**, **`SSH_ASKPASS_REQUIRE`**\
  A program that asks for passphrases, which is `/usr/bin/ssh-askpass` otherwise, and when it does: never, prefer, or force. Without the second one, it asks when there is no terminal and DISPLAY or `WAYLAND_DISPLAY` has a value.

- **`PATH`**\
  The folders where ssh-keygen looks for bcrypt-pbkdf.

- **`SSH_SK_PROVIDER`**\
  The security key, as with `-w`.

## Files

- **`~/.ssh/id_ed25519`**, **`~/.ssh/id_ecdsa`**, **`~/.ssh/id_rsa`**\
  The usual private keys, which are yours alone to read. The public one of each has `.pub` at the end of its name.

- **`~/.ssh/known_hosts`**\
  The keys of servers.

- **`/etc/ssh/ssh_host_ed25519_key`**, **`/etc/ssh/ssh_host_ecdsa_key`**, **`/etc/ssh/ssh_host_rsa_key`**\
  The keys of this computer, for [sshd(8)](sshd.md).

## Limits

`-O` without a task that it is about, and `-U` without `-s` or `-Y` sign, end ssh-keygen with an error.

New keys in security keys, and signatures with them, do not work when the device knows only U2F, which came before FIDO2, or is reached over NFC or Bluetooth. `-w` and `-D` take no library, which would run in ssh-keygen and see the keys. A smart card has to be one for PIV (NIST SP 800-73). The signatures and certificates of such keys are checked and shown on all systems.

These differ from the original on purpose, because a key or a file could get lost, or a bad key could pass:

- A FILE.pub without its private key is replaced only after a question. The private key can be in an agent, or on another computer. The original replaces it without one. `-A` has nobody to ask, and replaces it as the original does.
- A new key that takes the place of an old one belongs to whoever runs ssh-keygen. When root writes over the key of another user, the original leaves the new private key to that user. A new passphrase or comment (`-p` and `-c`) leaves the owner as it is in both.
- `-Y` check-novalidate looks at the list of `-r`. The original takes the option, and says that the signature of a revoked key is good.
- When `known_hosts` is a link, `-R` and `-H` change the file that it leads to, keep the old lines beside that file, and name both. The original puts a plain file in the place of the link, and the other file keeps the host.

It differs from the original here too:

- `-Y` takes no certificate that its authority signed with SHA-1 (ssh-rsa). The original takes one.
- `-i` reads only public keys. The original also reads a private key in the format of SSH2 that has no passphrase.
- More than 10000 rounds of `-a` are refused, because no program of Wonderland opens such a key. A key of RSA has at most 8192 bits, and not 16384.
- `-Z` none is refused, because it would write a key without its lock.
- A comment with a line end is refused. The line after it in the `.pub` file could be another key. When a private key has such a comment already, `-y`, `-l`, and what else shows it print \\012 for the line end. The original prints the line end.
- `-p` saves nothing when a question for the new passphrase gets no answer, and also when the standard input ends. Neither does a new key when you cancel the question, or when the standard input cannot be read. The original takes no answer for an empty passphrase then, and saves the key without a lock.
- In a certificate, `-L` and `-s` print control characters as octal numbers, so that a name cannot look like another line. `-s` refuses the same critical: or extension: twice.
- A new key, and `-A`, leave a file that came after ssh-keygen looked for it. The original writes over it. On a file system without locks, `-A` can still write over a key that another program puts in the place of an empty file at the same moment.
- A locked file of PKCS8 takes 100,000 rounds of PBKDF2 and AES-256, and not 2,048 and AES-128.
- `-A` ends with status 255 when it could not write a key, and `-r` with a hash or an option that it does not know. The original ends with 0.
- `-R` and `-H` wait for an ssh of Wonderland that is changing the file, and end with an error when another program has changed it in the meantime. The original writes over that change. Other programs do not wait for ssh-keygen: see [ssh(1)](ssh.md).
- `-Y` takes no key of RSA whose numbers have more zeros in front than they need, which RFC 4251 forbids. Such a key is another one for a list of revoked keys. The original takes it.
- `-Y` verify refuses a signer whose certificate has a critical option that ssh-keygen does not know, as draft-ietf-sshm-cert asks, or whose certificate the authority did not sign. The original takes the first kind.
- `-Y` sign makes no use of `-t`: a key of RSA signs with the hash of `-O` hashalg. The original ignores `-t` there too.
- `-Y` sign asks before it writes over a FILE.sig that is a link to nothing.
- `-Y` sign takes a locked key of PEM or PKCS8 without its `.pub` file. The original ends with an error.
- `-Y` find-principals leaves out a name of a certificate that the line takes out with !, as `-Y` verify does. The original prints it.
- `-Y` prints control characters in names as octal numbers, and tells why the list of `-r` cannot be read. The original refuses the signer then without a word.
- `-k` takes no serial number with a minus sign in front, and names the file and the line of each mistake. A large list has several maps of numbers, so that OpenSSH reads it too.
- A file of PEM or PKCS8 that cannot be read has an "invalid format" where the original names its library of ciphers.

## Related

[ssh(1)](ssh.md), [ssh-add(1)](ssh-add.md), [ssh-agent(1)](ssh-agent.md), [ssh-copy-id(1)](ssh-copy-id.md), [ssh-keyscan(1)](ssh-keyscan.md), git(1), [sshd(8)](sshd.md)

The form of the signatures is that of draft-josefsson-sshsig-format.

[Manual page](../../userland/man/pages/man1/ssh-keygen.1) · [All commands](README.md)
