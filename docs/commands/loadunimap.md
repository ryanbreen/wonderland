<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man8/loadunimap.8. Do not edit it by hand. -->

# loadunimap

Load the console's Unicode map.

Compared with **kbd 2.7.1**, the version in Debian 13, in all of its [6 test cases](../../userland/loadunimap/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> **Limits:**
>
> - macOS has no text console, and FreeBSD's takes other requests, so loadunimap does nothing there.
> - The lines of a map may name 1,048,576 characters together, repeated ones included.

**On this page:** [Usage](#usage) · [Options](#options) · [Map file format](#map-file-format) · [Exit status](#exit-status) · [Files](#files) · [Notes](#notes) · [Related](#related)

## Usage

```
loadunimap [-C device] [-o file] [map]
```

The console's Unicode map says which glyph of its font shows each character. loadunimap replaces it with the one in *map*, saves the one in use, or both. A font that carries its own map does not need this, and [setfont(8)](setfont.md) loads a font and a map together.

*map* is a file, or the name of one in `/usr/share/unimaps`. The endings `.uni` and `.sfm`, and those of gzip, bzip2, xz, and zstd files, may be left out of such a name, and of a path. A file by the name itself comes first, also one in the current folder. A map may be compressed.

## Options

- **`-o`**, **`--output=file`**\
  Save the map in use to *file* before loading the new one, as text that loadunimap reads. A console without a map of its own, as with Breenix's own font, gives an empty file, and loadunimap says so.

- **`-C`**, **`--console=device`**\
  Use this console device. Otherwise loadunimap uses standard input, the controlling terminal, or the foreground console, whichever is a console first.

- **`-h`**, **`--help`**\
  Show usage.

- **`-V`**, **`--version`**\
  Show the release.

## Map file format

The lines are those of a font table, which [psfaddtable(1)](psfaddtable.md) describes, with these differences. A character sequence is not allowed. A range of glyphs may be followed by a single character. The last line need not end with a newline. A glyph's number is at most 511.

The rest of a line that loadunimap does not understand is reported and ignored. When two lines name a character, the last one counts. A map that names no character is not loaded.

## Exit status

0 on success, and also when the map was empty and so not loaded; 1 when there is no console or it refuses a request; 64 for a usage error, including a command line with neither `-o` nor a map; 65 when a line of the map cannot be used or *file* cannot be written; and 66 when the map cannot be read.

## Files

- **`/usr/share/unimaps`**\
  Where maps are looked up by name. Debian has its maps in `/usr/share/consoletrans`, from where they load by their path.

## Notes

loadunimap uses the `GIO_UNIMAP` and `PIO_UNIMAP` requests of ioctl\_console(2); loading a map needs root.

kbd's manual gives def as the map to load when none is named, but its loadunimap prints its usage then, and so does this one.

## Related

[psfaddtable(1)](psfaddtable.md), [mapscrn(8)](mapscrn.md), [setfont(8)](setfont.md)

[Manual page](../../userland/man/pages/man8/loadunimap.8) · [All commands](README.md)
