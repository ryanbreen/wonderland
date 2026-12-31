<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/localectl.1. Do not edit it by hand. -->

# localectl

Show and set the locale that sessions begin with.

Compared with **systemd 257.13**, the version in Debian 13, in all of its [6 test cases](../../userland/localectl/suite).

**[Where it works](#where-it-works):** Linux: no · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> **What's missing:** The services of systemd. They speak for Breenix.
>
> **Limits:** Breenix has no setting for a keyboard map and no X11, so status has no lines for them, and the commands for them are refused. [loadkeys(1)](loadkeys.md) loads a map into the consoles.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Exit status](#exit-status) · [Where it works](#where-it-works) · [Files](#files) · [Related](#related)

## Examples

```sh
localectl
sudo localectl set-locale LANG=en_US.UTF-8 LC_TIME=C.UTF-8
```

## Usage

```
localectl [OPTION]... [COMMAND]
```

Show or set the locale in `/etc/default/locale`, which login programs give to each new session, with the words of systemd's command.

- **`status`**\
  The variables of the file. This is the command if there is none.

- **`list-locales`**\
  The locales that are installed.

- **`set-locale LOCALE`**\
  Set LANG, and no other variable.

- **`set-locale NAME=LOCALE...`**\
  Set these variables, and no others: LANG, LANGUAGE, and those that begin with `LC_`. An empty value leaves one out. Only root can set them, and only a locale that is installed is taken. Sessions that run already keep theirs.

## Options

- **`-l`**, **`--full`**\
  Nothing here is cut.

- **`--no-pager`**\
  Do not use a pager.

- **`--no-ask-password`**\
  Nothing here asks for a password.

- **`-h`**, **`--help`**, **`--version`**\
  Show the options, or the version.

## Exit status

0, or 1 for an error.

## Where it works

On a system without the init of Breenix the command says so and ends with status 1.

## Files

`/etc/default/locale`, `/usr/lib/locale`

## Related

[locale(1)](locale.md), [loadkeys(1)](loadkeys.md)

[Manual page](../../userland/man/pages/man1/localectl.1) · [All commands](README.md)
