<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/file.1. Do not edit it by hand. -->

# file

Say what a file holds.

Compared with **file 5.46**, the version in Debian 13, in 171 of its [208 test cases](../../userland/file/suite).

> [!NOTE]
> **What's missing:** Some formats, such as Zoo archives, which are only `data`.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Formats](#formats) · [Environment](#environment) · [Exit status](#exit-status) · [Notes](#notes) · [Related](#related)

## Examples

Say what each file here is.

```sh
file *
```

Print only the MIME type.

```sh
file -b --mime-type photo
```

Look into a compressed file.

```sh
file -z backup.gz
```

Read the names from another command.

```sh
find . -type f | file -f -
```

Use patterns of your own.

```sh
file -m patterns photo.pix
```

## Usage

```
file [-bdEhikLnNprsSzZ0] [-e TEST] [-F TEXT] [-f LIST] [-m LIST] [-P NAME=VALUE]
     FILE ...
file -C|-c|-l [-m LIST]
```

Print the name of each FILE and what it holds. The answer comes from the contents, never from the name. A single dash reads standard input.

The file system answers first, for directories, links, pipes, sockets, devices, and empty files. Next come the formats under [Formats](#formats) below, and then text. A file of any other kind is called data.

Text is described by its character set. Notes follow for line terminators other than LF, for lines of more than 300 characters, and for escape sequences and overstriking.

## Options

### Output

- **`-b`**, **`--brief`**\
  Leave out the file names.

- **`-i`**, **`--mime`**\
  Print a MIME type and a character set, such as text/plain; `charset=us-ascii`.

- **`--mime-type`**\
  Print the MIME type alone.

- **`--mime-encoding`**\
  Print the character set alone. It is binary for a file that is not text.

- **`--extension`**\
  Print the usual file name extensions, with a slash between them. Print ??? for a format that has none here.

- **`--apple`**\
  Print the creator and type codes of classic Mac OS, for the pictures, fonts, documents, and archives that have them here. Print UNKNUNKN for the rest.

- **`-k`**, **`--keep-going`**\
  Print every answer that holds, not only the first.

- **`-r`**, **`--raw`**\
  Print unprintable characters as they are. Otherwise each byte of them becomes a backslash and three octal digits. In the C locale, each byte outside ASCII is one.

- **`-F`**, **`--separator=TEXT`**\
  Print TEXT after each file name. The default is a colon.

- **`-N`**, **`--no-pad`**\
  Do not align the answers.

- **`-0`**, **`--print0`**\
  Put a NUL byte after each file name. Given twice, it also ends each answer with a NUL byte, and leaves out the separator and the newline.

- **`-n`**, **`--no-buffer`**\
  Write each answer at once. With `-f`, each name is answered before the next one is read, so the answers are not aligned.

### Input

- **`-f`**, **`--files-from=LIST`**\
  Read file names from LIST, one per line, before the operands. A dash reads them from standard input. Only options that come before `-f` apply to its names. After the first list, only `-0`, `-b`, `-F`, `-n`, `-N`, and `-P` still change what follows, and a later `-m` is ignored. Names past 8192 bytes are cut, and a list that needs more than 1 MiB of memory is aligned in parts.

- **`-L`**, **`--dereference`**\
  Follow symbolic links. This is the default if `POSIXLY_CORRECT` is set.

- **`-h`**, **`--no-dereference`**\
  Describe symbolic links themselves. This is the default otherwise.

- **`-z`**, **`--uncompress`**\
  Look inside gzip, compress, bzip2, lzip, LZMA, xz, zlib, LZ4, and Zstandard files, and ZIP files that hold one file. Text that starts like zlib data is text, unless all of it decodes. Put the compression in parentheses. Only the first member of a stream counts. If a file other than a Zstandard or LZ4 one is damaged, what comes before the damage is described. The answer for a ZIP file with more files, for a Zstandard or LZ4 file that is damaged, and for a Zstandard one that needs a dictionary or a window of more than 128 MiB, is an ERROR.

- **`-Z`**, **`--uncompress-noreport`**\
  Look inside, and leave the compression out.

- **`-s`**, **`--special-files`**\
  Read block and character devices.

- **`-p`**, **`--preserve-date`**\
  Put back the access time of each file.

- **`-E`**\
  Report a file that cannot be found as an error, and exit 1 at the end.

### Patterns

- **`-m`**, **`--magic-file=LIST`**\
  Use the patterns in these files in place of the formats and the kinds of scripts below. LIST has a colon between the names, and the first file with an answer counts. A directory stands for all files in it. If there is no file NAME, NAME.mgc is read. The details of ELF files, the test for tar archives, and the kinds of text are still built in. [magic(5)](magic.5.md) describes the patterns.

- **`-l`**, **`--list`**\
  Print the strength of each pattern, its line, its message, and its MIME type, the strongest first. Without `-m`, print the built-in formats.

- **`-c`**, **`--checking-printout`**\
  Print the patterns on standard error, as they were understood. Without `-m` there are none, and only the heading is printed.

- **`-C`**, **`--compile`**\
  Check the patterns of each file or directory of `-m`, and write them without comments to NAME.mgc in the current directory. That file is text of the same form. It is an error, and nothing is written, if NAME.mgc is one of the files of `-m` or if two names give the same NAME.mgc. Databases that another program compiled cannot be read.

- **`-d`**, **`--debug`**\
  Say on standard error what each line of the patterns finds.

### Tests

- **`-e`**, **`--exclude=TEST`**\
  Skip a test. soft covers the formats and scripts, tar covers the checksum of tar archives, and ascii or text covers text and scripts. json and csv cover these two formats. compress turns off `-z`, elf leaves out the details of ELF files, cdf leaves out the properties of the older office documents, simh leaves out the tapes of SIMH, and encoding leaves out the text of scripts and the character set. apptype and tokens are accepted and change nothing, because there are no such tests.

- **`--exclude-quiet=TEST`**\
  The same, but ignore a name that is not known.

- **`-P`**, **`--parameter=NAME=VALUE`**\
  Set a limit. bytes is how much of a file is read (7340032), apart from the tables of an ELF file, the size at the end of a gzip file, the directory and properties of an older office document (at most 64 KiB of properties), and as many bytes at the end of the file for patterns that count back from it. The members of a ZIP file are only looked for within bytes. encoding is how much of that decides the character set (65536). `elf_notes` (256), `elf_phnum` (2048), `elf_shnum` (32768), and `elf_shsize` (134217728) bound the parts of an ELF file. indir (50) and name (100) bound how deep patterns can use others, and regex (8192) is how many bytes a regular expression looks at. magwarn is accepted and changes nothing.

- **`-S`**, **`--no-sandbox`**\
  Accepted for compatibility. There is no sandbox.

### Information

- **`--help`**\
  Print a summary of the options.

- **`-v`**, **`--version`**\
  Print the release.

## Formats

Each format is recognized from its published specification:

- **`ELF`**\
  System V Application Binary Interface, with the processor supplements for Arm, Power, and RISC-V

- **`PE`**, **`COFF`**, **`and NE`**\
  Microsoft, PE Format, and Executable-File Header Format, with the marks of Wine

- **`Mach-O`**\
  Apple, OS X ABI Mach-O File Format Reference

- **`PNG`**\
  RFC 2083

- **`JPEG`**\
  ITU-T T.81 and JFIF 1.02

- **`GIF`**\
  CompuServe, GIF87a and GIF89a

- **`PDF`**\
  ISO 32000-1

- **`ZIP`**\
  PKWARE, APPNOTE 6.3.10

- **`gzip`**\
  RFC 1952

- **`bzip2`**\
  Joe Tsai, BZIP2: Format Specification

- **`xz`**\
  The `.xz` File Format 1.2.1

- **`Zstandard`**\
  RFC 8878

- **`tar`**\
  POSIX pax, ustar and pax interchange formats, and the GNU tar manual

- **`cpio`**\
  POSIX pax, cpio interchange format, and cpio(5)

- **`Office files`**\
  Microsoft Office before 2007 (OLE 2 compound documents, with the author, title, and dates) and since, OpenDocument, OpenOffice.org, EPUB, RTF, WordPerfect, OneNote, Outlook, Access, CHM, shortcuts, AutoCAD drawings, and Mobipocket and PalmDOC books

- **`Packages in ZIP files`**\
  JAR, APK, IPA, XPI, wheel, NuGet, and others that name themselves

- **`Pictures`**\
  TIFF and camera raw, BMP, icons, WebP, JPEG 2000, JPEG XL, HEIF, AVIF, Photoshop, GIMP, DjVu, OpenEXR, Radiance, DDS, KTX, QOI, FITS, DICOM, DPX, Netpbm, PCX, TGA, SGI, Sun raster, XWD, XBM, XPM, SVG, metafiles, ICC color profiles, and others

- **`Video`**\
  MP4 and QuickTime, Matroska and WebM, AVI, MPEG, Ogg, Flash, ASF, IVF, NUT, MXF, DV, and others

- **`Sound`**\
  WAVE, AIFF, AU, MP3, AAC, AC-3, DTS, FLAC, Vorbis, Opus, Speex, WavPack, TTA, AMR, CAF, MIDI, trackers, and others

- **`Archives and packages`**\
  7z, RAR, ar, deb, RPM, CAB, WIM, xar, ARJ, LHA, ARC, ACE, CRX, git packs, indexes, and bundles, StuffIt, lz4, lzip, LZMA, LZFSE, lzop, compress, zlib, Snappy, WARC, phar, and others

- **`Databases and tables`**\
  SQLite, MySQL, Berkeley DB, GDBM, HDF, NetCDF, Matlab, NumPy, Avro, Parquet, ORC, property lists, pcap and pcapng, gettext catalogs, files of a locale, terminfo entries, time zones, and encrypted and swap files of Vim

- **`Compiled programs`**\
  Java classes, Python byte code, Lua, WebAssembly, LLVM bitcode, Android DEX, Erlang, debugging symbols of Microsoft's compilers, type libraries, AppleScript, and others

- **`Fonts`**\
  OpenType, TrueType, collections of them, WOFF, EOT, Type 1, PCF, and PSF

- **`Disk images and file systems`**\
  ISO 9660, UDF, FAT, NTFS, partition tables of a master boot record, ext2 to ext4, XFS, Btrfs, F2FS, EROFS, SquashFS, cramfs, romfs, Minix, JFFS2, UBI, JFS, ReiserFS, UFS, HFS, HFS+, APFS, swap, LUKS, LVM, RAID, QCOW, VMDK, VDI, VHD, and VHDX

- **`Files of systems and libraries`**\
  Bills of materials, keychains, and typed streams of macOS, translations of Qt, type libraries of GObject introspection, OpenFst data, and scenes of USD

- **`Keys`**\
  OpenPGP keys, signatures, and messages, X.509 certificates and requests, PKCS #7 signed data, PEM, OpenSSH, and GnuPG key boxes

- **`#! scripts`**\
  execve(2), with names for common shells, awk, Lua, Node.js, Perl, PHP, Python, Ruby, and Tcl/Tk

- **`Windows`**\
  Program groups, the registry of Windows 95 and NT, event logs, crash dumps, help files and their contents, shim databases, backups of NTBackup, InstallShield cabinets, deployment images, and commands of the Explorer

- **`Older computers and consoles`**\
  Amiga programs, disks, and packed files; MacBinary, AppleSingle, AppleDouble, aliases, resource forks, and DiskCopy images of the Mac; SIMH tapes, fax pages, Zoo, HA, LBR, NuFX, DMS, and Squeeze It archives; tapes and cartridges of the Commodore 64, tapes of the ZX Spectrum, pictures of DEGAS, ROM images of the NES, the Game Boy, and the Mega Drive; the files of Doom, Quake, and Valve's games; Lotus 1-2-3, Word Pro, ClarisWorks, and dBASE

- **`Other data`**\
  ZFS and its send streams, journals of systemd, recordings of perf, the coverage and precompiled headers of GCC, locales, the cache of gconv, compiled patterns of file, bsdiff, bzip3, DuckDB, Hadoop sequence files, Smile, Java objects, Password Safe, PuTTY keys, InDesign, Blender, glTF, E57, FLIF, and NIfTI

- **`Languages`**\
  JSON, CSV, XML, HTML, SGML, SVG, PHP, mail, news, diffs, commits and trees of git, shell archives, C, C++, Objective-C, Java, JavaScript, Python, Perl, Ruby, Pascal, Fortran, Lisp, Tcl, shell, awk, M4, Makefiles, assembler, TeX, LaTeX, Texinfo, BibTeX, troff, PostScript, DOS batch files, INF files, gettext sources, calendars, contacts, subtitles, uuencoded files, printer descriptions, affix files of Hunspell, manifests of JAR files, tests of PHP, and others. A language is told by lines that its grammar has and prose does not, so a short piece can stay plain text.

- **`Text`**\
  ASCII (ECMA-6), UTF-7, SCSU, UTF-8 (RFC 3629), UTF-16 (RFC 2781) and UTF-32 with a byte order mark, ISO 8859, and other 8-bit sets. EBCDIC text is known by its new line or tab.

The document behind each format is in docs/file-formats.md of the source.

## Environment

`POSIXLY_CORRECT` makes `-L` the default and ends the options at the first FILE. MAGIC is the LIST of patterns if there is no `-m`.

## Exit status

Exit 0 on success. A file that is missing or has no read permission is an answer and not an error, unless `-E` is given. Exit 1 if a file cannot be read for another reason, if a pattern is wrong, or if the arguments are wrong.

## Notes

A format that is not in the list above is called data, or text if it is made of characters. A pattern of your own can name it: see [magic(5)](magic.5.md).

Text that starts with commit, tree, or blob is an object of git only if a name of at least four hexadecimal digits comes next, so that a note such as "commit all changes" stays plain text.

A gzip file does not store its size reliably. The answer gives the size modulo 2^32, as the format does, and only for the last member.

## Related

[find(1)](find.md), [hexdump(1)](hexdump.md), [strings(1)](strings.md), [magic(5)](magic.5.md)

[Manual page](../../userland/man/pages/man1/file.1) · [All commands](README.md)
