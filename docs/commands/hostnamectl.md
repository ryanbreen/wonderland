<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/hostnamectl.1. Do not edit it by hand. -->

# hostnamectl

Show and set the name of the machine.

Compared with **systemd 257.13**, the version in Debian 13, in all of its [8 test cases](../../userland/hostnamectl/suite).

**[Where it works](#where-it-works):** Linux: with systemd · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> **Limits:** On Breenix the hardware and the kind of the machine are what the firmware says of them in `/sys/class/dmi/id`. Without such a table, as in a virtual machine that starts the kernel itself, those lines are left out.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Who may set them](#who-may-set-them) · [Exit status](#exit-status) · [Where it works](#where-it-works) · [Files](#files) · [Related](#related)

## Examples

```sh
hostnamectl
sudo hostnamectl hostname web.example.org
```

## Usage

```
hostnamectl [OPTION]... [COMMAND]
```

Show the name of the machine, the system, and its kernel, or set the name. On Linux systemd-hostnamed answers, over D-Bus, and on Breenix the command does it itself. What only systemd has is marked with "systemd" below.

There are up to three names. The static one is in `/etc/hostname` and lasts. The comments of that file stay when the name changes. The transient one is what the kernel has until the next start. The pretty one is for people, as "Ada's Laptop", and can have any letters.

- **`status`**\
  The names, the ID of the machine from machine-id(5), the ID of this start of the system, which journalctl `--list-boots` shows too, the system, the kernel, and the architecture. Also the kind of the machine, from the firmware if nobody set it, and what else is set. At the end is what the firmware says of the hardware: its vendor and its model, and the version, the date, and the age of the firmware. The serial number of the hardware is there for root only. This is the command if there is none.

- **`hostname [NAME]`**\
  Print the name, or set all of them. A static or transient name has letters, digits, hyphens, and periods, and at most 64 bytes. From another NAME, the pretty name gets all of it, and the others what they can have. Without `--pretty`, `--static` and `--transient` take NAME as it is.

- **`set-hostname NAME`**\
  The older word for that.

- **`icon-name [NAME]`**\
  Print or set the icon that stands for the machine.

- **`chassis [TYPE]`**\
  Print or set the kind of machine: desktop, laptop, convertible, server, tablet, handset, watch, embedded, vm, or container.

- **`deployment [NAME]`**\
  Print or set what the machine is for, as production or development.

- **`location [TEXT]`**\
  Print or set where it is. An empty text takes back what was set, here and with the three above.

## Options

- **`--static`**\
  Only the name in `/etc/hostname`.

- **`--transient`**\
  Only the name that the kernel has until the next start. With systemd it does not count while there is a static one.

- **`--pretty`**\
  Only the name for people.

- **`--json=short|pretty|off`**, **`-j`**\
  JSON for status. `-j` is pretty on a terminal and short elsewhere.

- **`-H`**, **`--host=[USER@]HOST[:PORT]`**\
  systemd: do it on another machine, over [ssh(1)](ssh.md).

- **`-M`**, **`--machine=[USER@]NAME`**\
  systemd: do it in a container that systemd-machined(8) lists, for root.

- **`--no-ask-password`**\
  Do not ask for a password. On Breenix nothing asks for one.

- **`-h`**, **`--help`**, **`--version`**\
  Show the options, or the version.

## Who may set them

Only root on Breenix. With systemd the rules of polkit(8) say who may, and a user on a terminal is asked for the password there.

## Exit status

0, or 1 for an error.

## Where it works

On a system with neither systemd nor the init of Breenix the command says so and ends with status 1.

## Files

`/etc/hostname`, `/etc/machine-id`, `/etc/machine-info`, `/etc/os-release`, `/sys/class/dmi/id`

## Related

[hostname(1)](hostname.md), [uname(1)](uname.md), [lsb\_release(1)](lsb_release.md)

[Manual page](../../userland/man/pages/man1/hostnamectl.1) · [All commands](README.md)
