<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/google-authenticator.1. Do not edit it by hand. -->

# google-authenticator

Make a secret for one-time codes, and show it to the app on a phone.

Compared with **Google Authenticator 20191231**, the version in Debian 13, in all of its [30 test cases](../../userland/google-authenticator/suite).

> [!NOTE]
> **Limits:** The secret has 160 bits, as RFC 4226 advises, and the file has the form that the module of Debian 13 reads, too.
>
> The secret itself is only shown. No picture goes to a file, and no link to a website.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [To use it for logins](#to-use-it-for-logins) · [Exit status](#exit-status) · [Files](#files) · [Related](#related)

## Examples

Make a secret, with questions, and with the usual answers.

```sh
google-authenticator
google-authenticator -t -d -w 3 -r 3 -R 30
```

## Usage

```
google-authenticator [OPTION]...
```

A second factor is a code of six digits that an app on a phone shows, and that a login asks for besides the password. This program makes the secret from which both sides calculate the codes, shows it as a picture, a link, and letters for the app, and writes it to the file `.google_authenticator` in your home. There the module `pam_google_authenticator` looks for it.

What no option says is asked, and nothing is written before you say yes. With a terminal the picture is a QR code, which the camera of the phone reads. Then the program asks for a code from the phone, so that you see that both have the same secret and the same time.

The codes either change with the time (TOTP of RFC 6238), or are counted (HOTP of RFC 4226). Most apps want the first. Besides them there are five codes of eight digits, each of which is good once. Print them for the day on which the phone is lost.

The file has mode 0400, and nobody but you and root can read it. Whoever has the secret has the codes, so show neither the picture nor the link to anybody.

## Options

- **`-t`**, **`--time-based`**\
  Codes that change with the time.

- **`-c`**, **`--counter-based`**\
  Codes that are counted.

- **`-w`**, **`--window-size=COUNT`**\
  Accept COUNT codes around the expected one, from 1 to 21. The usual number is 3.

- **`-W`**, **`--minimal-window`**\
  Accept as few codes as possible.

- **`-S`**, **`--step-size=SECONDS`**\
  A new code after SECONDS, from 1 to 60, in the place of 30. Not every app can do that.

- **`-d`**, **`--disallow-reuse`**\
  Write to the file that a code is good only once.

- **`-D`**, **`--allow-reuse`**\
  Do not write that. The module of Wonderland takes a code only once in any case.

- **`-r`**, **`--rate-limit=COUNT`**\
  Allow COUNT logins, from 1 to 10, in the time of `--rate-time`.

- **`-R`**, **`--rate-time=SECONDS`**\
  The time for `--rate-limit`, from 15 to 600.

- **`-u`**, **`--no-rate-limit`**\
  Allow any number of logins.

- **`-e`**, **`--emergency-codes=COUNT`**\
  Make COUNT codes for a lost phone, up to 10.

- **`-C`**, **`--no-confirm`**\
  Do not ask for a first code from the phone.

- **`-f`**, **`--force`**\
  Write the file without a question.

- **`-s`**, **`--secret=FILE`**\
  Write FILE.

- **`-l`**, **`--label=TEXT`**\
  The name that the phone shows, which is USER@HOST without this.

- **`-i`**, **`--issuer=TEXT`**\
  Who the codes are for, which is the name of the host without this.

- **`-q`**, **`--quiet`**\
  Show nothing, not even the secret.

- **`-Q`**, **`--qr-mode=MODE`**\
  The picture: none, ansi (two columns for a point), or utf8 (half blocks). Without this it goes by the locale, and there is none if the output is no terminal.

- **`-h`**, **`--help`**\
  Show the help.

- **`--version`**\
  Show the version.

## To use it for logins

Each user runs this program. Then root puts a line behind the one that asks for the password, in the rules of the service, such as `/etc/pam.d/sshd`:

```
auth  required  pam_google_authenticator.so
```

With nullok behind it, a user without a file gets in without a code. [sshd(8)](sshd.md) needs UsePAM yes and KbdInteractiveAuthentication yes. AuthenticationMethods publickey,keyboard-interactive asks for a key and for the rules. Keep a root shell open while you try it. [pam\_modules(8)](pam_modules.md) has the arguments of the module.

## Exit status

0, or 1 for a wrong option, for a question without an answer, or if the file cannot be written.

## Files

- **`~/.google_authenticator`**\
  The secret in the first line, then the settings, which start with a quote, and then the codes for an emergency. The module writes to it as well.

## Related

[pam\_modules(8)](pam_modules.md), [pam.d(5)](pam.d.5.md), [sshd(8)](sshd.md), [sudo(8)](sudo.md), [login(1)](login.md)

[Manual page](../../userland/man/pages/man1/google-authenticator.1) · [All commands](README.md)
