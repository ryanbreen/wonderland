<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/lspci.8. Do not edit it by hand. -->

# lspci

List PCI functions, their drivers, and their registers.

Compared with **pciutils 3.13.0**, the version in Debian 13, in 75 of its [80 test cases](../../userland/lspci/suite).

[Where it works](#where-it-works) says how the systems differ.

> [!NOTE]
> **What's missing:** Asking for names over the network (`-q`), and the registers of PCI-X, HyperTransport, and AGP capabilities. [Limits](#limits) has more.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Exit status](#exit-status) · [Limits](#limits) · [Where it works](#where-it-works) · [Related](#related)

## Examples

List the devices with their codes and drivers.

```sh
lspci -nnk
```

See everything about one card, such as whether its link has full speed.

```sh
lspci -vv -s 01:00.0
```

List only the graphics cards.

```sh
lspci -d ::0300
```

Draw how they are connected.

```sh
lspci -tv
```

Save all that a machine says, and read it later, also somewhere else.

```sh
lspci -xxxx > machine.txt; lspci -F machine.txt -v
```

## Usage

```
lspci [OPTION]...
```

Report PCI functions in address order, one to a line: the address, the class, the vendor, the device, and the revision.

Names come from the system's own list, `/usr/share/misc/pci.ids` or `/usr/share/hwdata/pci.ids`. Wonderland does not include one. What the list does not name, or everything when there is no list, is shown by its numeric code.

## Options

### What is shown

- **`-v`**\
  Add the flags, the interrupt, the memory and port regions, the windows of a bridge, and the capabilities, along with what `-k` adds.

- **`-vv`**\
  Decode the registers in full: the command and status bits, what each capability offers, how it is set, and what state it is in. For PCI Express, that includes the speed and the width of the link, and the errors that were seen. A + after a name says that the bit is set, and a `-` that it is not. The product data that a board holds, such as its part and serial numbers, are read from the board, which can take a while.

- **`-vvv`**\
  Show also the windows of a bridge that are switched off.

- **`-k`**\
  Add the subsystem, the driver that is bound to the function, and the kernel modules that could drive it.

- **`-x`**\
  Add the 64 bytes of the standard header in hexadecimal (128 for a CardBus bridge).

- **`-xxx`**, **`-xxxx`**\
  Add all 256 bytes, or all 4096. Linux gives an ordinary user only the first 64, and those are what is shown then.

- **`-b`**\
  With `-v`, show the regions and the interrupt as the function's own registers give them, rather than as the kernel assigned them.

- **`-D`**\
  Always print the domain. Without this, it is printed only when some function is in a domain other than 0.

- **`-P`**, **`-PP`**\
  Print the address as the path of bridges that leads to the function. Doubled, it gives the bus of each bridge too.

- **`-n`**\
  Print numeric codes alone.

- **`-nn`**\
  Print numeric codes in brackets after the names.

### Other forms

- **`-mm`**\
  Print each function's fields in quotes on one line, for a script: the class, the vendor, the device, the revision (`-r`), the programming interface (`-p`), the vendor of the board, and the board. A quote or a backslash in a name follows a backslash.

- **`-vmm`**\
  Print a tag, a tab, and a value to a line, with an empty line after each function. The tags are Slot, Class, Vendor, Device, SVendor, SDevice, PhySlot, Rev, ProgIf, Driver and Module (with `-k`), NUMANode, and IOMMUGroup. One that has no value is left out, and a function that several modules can drive has several lines with Module.

- **`-m`**\
  The older form of `-mm`. With `-v`, it calls the address Device instead of Slot.

- **`-t`**\
  Draw the buses, bridges, and functions as a tree. With `-v`, functions are named.

### Which functions

- **`-s [[[DOMAIN]:]BUS:][SLOT][.FUNCTION]`**\
  List only what is at the address. The numbers are hexadecimal, and one that is left out or given as \* matches anything.

- **`-d [VENDOR]:[DEVICE][:CLASS[:INTERFACE]]`**\
  List only what has the codes, in the same way. An x in CLASS stands for any one digit, so ::02xx is every kind of network controller.

In a tree, the bridges that lead to what was chosen are drawn too, and so is everything behind a bridge that was chosen.

### Where it reads

- **`-i FILE`**\
  Read names from FILE instead of the system's list. A FILE that cannot be read names nothing.

- **`-F FILE`**\
  List the functions in FILE, which holds what lspci `-x`, `-xxx`, or `-xxxx` printed, perhaps on another machine.

## Exit status

0, or 1 when an option, a file, or the PCI list of the kernel is bad.

## Limits

With `-vv`, only the first line of a PCI-X, HyperTransport, AGP, or Enhanced Allocation capability is shown, and not its registers. Extended capabilities that are only named, such as those for data link features and lane margins, are only named by the original too. Nothing is said when the kernel's list of modules is missing. A compressed list of names is not read.

The options that ask for names over the network (`-q`, `-qq`, and `-Q`), read a module map (`-p`), scan the bus directly (`-M`, `-H1`, and `-H2`), or choose and trace the way that the bus is read (`-A`, `-O`, and `-G`) are not known.

With `-b` or `-F`, the original also lists the upper half of a 64-bit memory region as a region of its own. This one does not.

As the original does, lspci says 32-bit of each memory window behind a bridge that the kernel lists, also of one above 4 GiB. `-b` shows the width that the registers have.

In the product data, bytes that are not UTF-8, and the control characters above 127, are shown by their numbers, such as \\xff, so that no device can send commands to a terminal. The original writes those as they are.

## Where it works

lspci reads `/proc/bus/pci`, and on Linux also `/sys/bus/pci` and `/lib/modules/RELEASE/modules.alias`. Only root sees the capabilities. macOS has neither, so there only `-F` works: anything else says that it is not supported and exits with status 1.

The same holds for FreeBSD, whose pciconf(8) lists the devices.

## Related

[lsusb(8)](lsusb.md), [lscpu(1)](lscpu.md)

[Manual page](../../userland/man/pages/man8/lspci.8) · [All commands](README.md)
