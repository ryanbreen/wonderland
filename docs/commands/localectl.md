<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/localectl.1. Do not edit it by hand. -->

# localectl

Show and set the locale and the keyboard that sessions begin with.

Compared with **systemd 257.13**, the version in Debian 13, in all of its [6 test cases](../../userland/localectl/suite).

**[Where it works](#where-it-works):** Linux: with systemd · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> **Limits:** Breenix has no X11, so status has no lines for its keyboard, and the commands for it are refused. [loadkeys(1)](loadkeys.md) loads a map into the consoles until the next start.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Who may set them](#who-may-set-them) · [Exit status](#exit-status) · [Environment](#environment) · [Where it works](#where-it-works) · [Files](#files) · [Related](#related)

## Examples

```sh
localectl
sudo localectl set-locale LANG=en_US.UTF-8 LC_TIME=C.UTF-8
```

## Usage

```
localectl [OPTION]... [COMMAND]
```

Show or set the locale that login programs give to each new session. On Linux systemd-localed keeps it, with the keyboard, and the command speaks to it over D-Bus. On Breenix the command writes `/etc/default/locale` and `/etc/vconsole.conf` itself. What only systemd has is marked with "systemd" below.

- **`status`**\
  The variables of the locale, and the keyboard map of the console. systemd: also the keyboard of the graphical desktop. This is the command if there is none.

- **`list-locales`**\
  The locales that are installed.

- **`set-locale LOCALE`**\
  Set LANG.

- **`set-locale NAME=LOCALE...`**\
  Set these variables: LANG, LANGUAGE, and those that begin with `LC_`. On Breenix the others are gone then, and an empty value leaves one out. Only a locale that is installed is taken. Sessions that run already keep theirs.

- **`set-keymap MAP [TOGGLE]`**\
  Set the keyboard map of the console. Without a MAP there is none, and the consoles have the usual one. On Breenix it is loaded at once and at each start of the system. systemd: TOGGLE is a second one to change to, and the desktop gets the keyboard that fits best.

- **`list-keymaps`**\
  The keyboard maps for the console.

- **`set-x11-keymap LAYOUT [MODEL [VARIANT [OPTIONS]]]`**\
  systemd: set the keyboard of the graphical desktop. The console gets the map that fits best.

- **`list-x11-keymap-models`**, **`list-x11-keymap-layouts`**, **`list-x11-keymap-variants [LAYOUT]`**, **`list-x11-keymap-options`**\
  systemd: what set-x11-keymap takes, and the variants of one layout.

## Options

- **`--no-convert`**\
  systemd: set the keyboard of the console or of the desktop alone.

- **`-l`**, **`--full`**\
  Nothing here is cut.

- **`--no-pager`**\
  Do not use a pager.

- **`-H`**, **`--host=[USER@]HOST[:PORT]`**\
  systemd: do it on another machine, over [ssh(1)](ssh.md). The lists come from files of this one, so they are refused.

- **`-M`**, **`--machine=[USER@]NAME`**\
  systemd: do it in a container that systemd-machined(8) lists, for root. The lists come from files of this system, so they are refused.

- **`--no-ask-password`**\
  Do not ask for a password. On Breenix nothing asks for one.

- **`-h`**, **`--help`**, **`--version`**\
  Show the options, or the version.

## Who may set them

Only root on Breenix. With systemd the rules of polkit(8) say who may, and a user on a terminal is asked for the password there. On Debian, dpkg-reconfigure locales and dpkg-reconfigure keyboard-configuration set them.

## Exit status

0, or 1 for an error.

## Environment

systemd: `SYSTEMD_KEYMAP_DIRECTORIES` has the folders of the keyboard maps, with colons between them.

## Where it works

On a system with neither systemd nor the init of Breenix, status and the commands that set something say so and end with status 1.

## Files

`/etc/default/locale`, `/etc/locale.conf`, `/etc/vconsole.conf`, `/usr/lib/locale`, `/usr/share/X11/xkb/rules/base.lst`

## Related

[locale(1)](locale.md), [loadkeys(1)](loadkeys.md)

[Manual page](../../userland/man/pages/man1/localectl.1) · [All commands](README.md)
