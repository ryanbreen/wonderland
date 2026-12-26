<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/lsusb.8. Do not edit it by hand. -->

# lsusb

List USB devices.

Compared with **usbutils 018**, the version in Debian 13, in 9 of its [12 test cases](../../userland/lsusb/suite).

**[Where it works](#where-it-works):** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Exit status](#exit-status) · [Files](#files) · [Where it works](#where-it-works) · [Related](#related)

## Examples

Draw how the USB devices are connected, with their names.

```sh
lsusb -tv
```

Everything about one device, by its IDs.

```sh
lsusb -v -d 046d:c31c
```

Is a device plugged in?

```sh
lsusb -d 0781: >/dev/null && echo yes
```

## Usage

```
lsusb [-v] [-t] [-s [bus:][device]] [-d vendor:[product]]
lsusb -D file
```

List each device with its bus, its number on the bus, its vendor and product IDs, and their names. With `-v`, decode everything that the device says about itself. With `-t`, draw how the devices are connected.

Where a device's own strings are shown, a question mark stands for each control character, so that a device cannot write to the terminal or add lines.

## Options

- **`-v`**, **`--verbose`**\
  Show the descriptors of each device: device, configurations, interfaces, endpoints, and those of audio, communications, hub, human interface, MIDI, smart card, firmware, and video devices. A device whose file under `/dev/bus/usb` can be opened also answers with its strings, reports, capabilities, ports, and status, which usually needs root. With `-t`, add the IDs and names. A second `-v` adds the paths of each device.

- **`-s [[bus]:][device]`**\
  Only this bus, this device number, or both, in decimal. A number without a colon is a device number.

- **`-d vendor:[product]`**\
  Only devices with these IDs, in hexadecimal.

- **`-D file`**\
  Show the descriptors of the device whose file this is, such as `/dev/bus/usb/001/002`. Other selections do not count.

- **`-t`**, **`--tree`**\
  Draw the devices below their hubs and ports, one line for each interface, with its class, its driver, and its speed. `-s` and `-d` do not change the tree.

- **`-V`**, **`--version`**\
  Print the version.

- **`-h`**, **`--help`**\
  Print a summary of the options.

## Limits

On Breenix the tree starts with a line for each bus, since Breenix reports no root hub, and `-v` shows only what the descriptors hold.

The words for items of a human interface report are those that Debian's lsusb prints, which leaves most of them as (null).

Some descriptors come out right here where usbutils 018 misreads them: mixers with more than eight controls, audio 1.0 units with several inputs, units that convert sample rates, AC-3 formats, the country codes of modems, the controls of video encoders, and the delay of a USB 3 hub. A descriptor that is too short ends with a warning, and shows no bytes from beyond its end.

## Exit status

0, or 1 when no device matches or an option is wrong. An empty tree is not an error.

## Files

- **`/sys/bus/usb/devices`**\
  The devices, on Linux.

- **`/usr/lib/udev/hwdb.d`, `/etc/udev/hwdb.d`**\
  Names of vendors, products, and classes.

- **`/usr/share/misc/usb.ids`**\
  The names on a system without those files. Also read at `/usr/share/hwdata/usb.ids` and `/var/lib/usbutils/usb.ids`. Without either, a device's own strings take the place of the names.

## Where it works

macOS and FreeBSD have neither of the places that lsusb reads. It is not supported there: it says so and exits with status 1.

## Related

[lspci(8)](lspci.md)

[Manual page](../../userland/man/pages/man8/lsusb.8) · [All commands](README.md)
