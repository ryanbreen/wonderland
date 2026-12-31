<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/hostnamectl.1. Do not edit it by hand. -->

# hostnamectl

Show and set the name of the machine.

Compared with **systemd 257.13**, the version in Debian 13, in all of its [9 test cases](../../userland/hostnamectl/suite).

**[Where it works](#where-it-works):** Linux: no · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> **What's missing:** The services of systemd. They speak for Breenix.
>
> **Limits:** Breenix keeps no other name of the machine, no icon, chassis, deployment, or location, no ID of the machine, and no names of its hardware. The commands for them are refused, and status leaves them out.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Exit status](#exit-status) · [Where it works](#where-it-works) · [Files](#files) · [Related](#related)

## Examples

```sh
hostnamectl
sudo hostnamectl hostname web.example.org
```

## Usage

```
hostnamectl [OPTION]... [COMMAND]
```

Show the name of the machine, the system, and its kernel, or set the name, with the words of systemd's command.

- **`status`**\
  The names, the ID of this start of the system, which journalctl `--list-boots` shows too, the system, the kernel, and the architecture. This is the command if there is none.

- **`hostname [NAME]`**\
  Print the name, or set it in the kernel and in `/etc/hostname`, from which each start of the system takes it. Only root can set it. A name has letters, digits, hyphens, and periods, and at most 64 bytes.

- **`set-hostname NAME`**\
  The older word for that.

## Options

- **`--static`**\
  Only the name in `/etc/hostname`.

- **`--transient`**\
  Only the name that the kernel has until the next start.

- **`--json=short|pretty|off`**, **`-j`**\
  JSON for status. `-j` is pretty on a terminal and short elsewhere.

- **`--no-ask-password`**\
  Nothing here asks for a password.

- **`-h`**, **`--help`**, **`--version`**\
  Show the options, or the version.

## Exit status

0, or 1 for an error.

## Where it works

On a system without the init of Breenix the command says so and ends with status 1.

## Files

`/etc/hostname`, `/etc/os-release`

## Related

[hostname(1)](hostname.md), [uname(1)](uname.md), [lsb\_release(1)](lsb_release.md)

[Manual page](../../userland/man/pages/man1/hostnamectl.1) · [All commands](README.md)
