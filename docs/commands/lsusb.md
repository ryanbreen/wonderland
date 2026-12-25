<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/lsusb.8. Do not edit it by hand. -->

# lsusb

List USB devices, ports and descriptors.

Compared with **usbutils 018**, the version in Debian 13, in 5 of its [8 test cases](../../userland/lsusb/suite).

**[Where it works](#where-it-works):** Linux: no · macOS: no · FreeBSD: no · Breenix: yes

## Examples

Draw how the USB devices are connected.

```sh
lsusb -tv
```

## Usage

```
lsusb [-vt]
```

List devices by bus and address. Descriptive strings come from the devices. lsusb has no usb.ids name database. An empty list returns status one. An empty tree returns zero.

## Options

- **`-t`**, **`--tree`**\
  Group active interfaces under the bus and port where they are connected.

- **`-v`**, **`--verbose`**\
  Show device descriptors. In the tree view include identifiers alongside each entry.

## Where it works

lsusb reads `/proc/bus/usb` and `/dev/bus/usb`, which macOS does not have. It is not supported there: it says so and exits with status 1.

## Related

[lspci(8)](lspci.md)

[Manual page](../../userland/man/pages/man8/lsusb.8) · [All commands](README.md)
