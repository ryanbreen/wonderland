<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/readprofile.8. Do not edit it by hand. -->

# readprofile

Read the kernel's profiling information.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [46 test cases](../../userland/readprofile/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: no

## Examples

Show where the kernel spends its time.

```sh
readprofile -m /boot/System.map | sort -nr | head
```

## Usage

```
readprofile [options]
```

Read the kernel's profiling buffer, `/proc/profile`, and print the number of samples that fell in each function of the kernel text, with the samples per byte of the function, then the samples outside the text and the total.

The buffer is an array of 32-bit counters. The first holds the sampling step in bytes, each later one counts the samples in one step of the text from the symbol `_stext` on, and the last counts the samples outside it. Functions come from the symbol map: each text symbol of type T, t, W, or w after `_stext`, up to `_etext`. A kernel provides the buffer only when it is booted with the profile= parameter. Breenix provides none, so there readprofile reports that `/proc/profile` does not exist, as on such a kernel.

The byte order of the buffer is detected from its counters, unless `-n` is given.

## Options

- **`-m`**, **`--mapfile file`**\
  The symbol map, as [nm(1)](nm.md) prints it. The default is `/boot/System.map`, or else `/boot/System.map-release` for the running kernel's release.

- **`-p`**, **`--profile file`**\
  Read this buffer in place of `/proc/profile`.

- **`-M`**, **`--multiplier n`**\
  Set the kernel's profiling multiplier by writing *n* to `/proc/profile`, then exit.

- **`-r`**, **`--reset`**\
  Reset the kernel's counters by writing to `/proc/profile`, then exit.

- **`-i`**, **`--info`**\
  Print the sampling step only.

- **`-v`**, **`--verbose`**\
  Print each function's address, and totals with no samples.

- **`-a`**, **`--all`**\
  Print functions and counters with no samples too.

- **`-b`**, **`--histbin`**\
  Print each counter of each function, with the function's total.

- **`-s`**, **`--counters`**\
  Print the counters of each function after it, each with its offset into the function.

- **`-n`**, **`--no-auto`**\
  Read the buffer in native byte order.

- **`-h`**, **`--help`**\
  Show the help and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0 on success, and 1 when a file cannot be read, the map does not match the buffer, or a write to `/proc/profile` fails.

## Related

[nm(1)](nm.md), proc(5)

[Manual page](../../userland/man/pages/man8/readprofile.8) · [All commands](README.md)
