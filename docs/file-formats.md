# The formats that `file` knows

`file` gets its answers from the library `userland/crates/bu-magic`. Each rule
there was written from the published specification below, or checked against it
or against files that the format's own programs wrote, and names it in a comment.
We did not read the database of patterns that comes with the reference
`file` command, in source or compiled form, or the output of the options that
print it.

The wording of the answers follows the reference `file`, version 5.46, run as a
black box on sample files that were built from these specifications. Anything
that is not in this table is `data`, or it is text.

| Format | Specification | Source file |
| --- | --- | --- |
| ELF | System V Application Binary Interface, "Object Files" and "Program Loading and Dynamic Linking". The note types are in the Linux Standard Base. The flags of Arm, Power, and RISC-V files are in each processor's ABI supplement. | `elf.rs` |
| PE images, COFF objects, the older NE programs, and COM programs | Microsoft, "PE Format" and "Executable-File Header Format" (KB 65122); Wine's winebuild(1) | `pe.rs` |
| Mach-O, and universal binaries | Apple, "OS X ABI Mach-O File Format Reference", and Apple's loader documentation | `macho.rs` |
| PNG | RFC 2083 | `image.rs` |
| JPEG | ITU-T T.81 Annex B, JFIF 1.02, and CIPA DC-008 (Exif) | `image.rs` |
| GIF | CompuServe, GIF87a and GIF89a | `image.rs` |
| PDF | ISO 32000-1 | `pdf.rs` |
| ZIP | PKWARE, APPNOTE 6.3.10 | `pack.rs` |
| gzip | RFC 1952 | `pack.rs` |
| bzip2 | Joe Tsai, "BZIP2: Format Specification" (2016-03-17) | `pack.rs` |
| xz | "The .xz File Format", version 1.2.1 | `pack.rs` |
| Zstandard | RFC 8878 | `pack.rs` |
| tar | POSIX `pax`, "ustar Interchange Format", and the GNU tar manual, "Basic Tar Format" | `pack.rs` |
| cpio | POSIX `pax`, "cpio Interchange Format", and cpio(5) | `pack.rs` |
| JPEG 2000, JPEG XL, and BPG | ITU-T T.800 Annexes A and I; ISO/IEC 18181-2; Fabrice Bellard, "BPG Specification" 0.9.5 | `picture.rs` |
| TIFF, and camera raw files | Adobe, TIFF 6.0 and TIFF Technical Note 2, and the makers' marks | `picture.rs` |
| BMP, icons, cursors, DDS, EMF, and WMF | Microsoft, "Bitmap Storage", "Icons", "DDS_HEADER structure", "DXGI_FORMAT enumeration", [MS-EMF], and [MS-WMF]; IBM, "OS/2 Bitmap File Format" | `picture.rs` |
| Color profiles | ICC.1:2022 and ICC.1:2001-04 | `color.rs` |
| WebP | Google, "WebP Container Specification", and RFC 6386 | `picture.rs` |
| Photoshop, GIMP, DjVu, OpenEXR, Radiance, KTX, QOI, farbfeld, MIFF, and VICAR | Each project's or maker's published format page, named in the code | `picture.rs` |
| FITS, DICOM, DPX, and Cineon | FITS Standard 4.0; DICOM PS3.10; SMPTE 268M; Kodak Cineon 4.5 | `picture.rs` |
| Netpbm, PCX, TGA, SGI, Sun raster, XWD, PICT, and ICNS | The Netpbm manual pages; ZSoft, Truevision, SGI, SunOS, X Consortium, and Apple documents, named in the code | `picture.rs` |
| MP4, QuickTime, HEIF, and AVIF | ISO/IEC 14496-12 and 23008-12, the registered brands, and Apple's "QuickTime File Format" | `video.rs` |
| Matroska, WebM, AVI, ASF, Flash, IVF, NUT, MXF, and others | RFC 8794 and RFC 9559; Microsoft's AVI and ASF documents; Adobe, "Video File Format Specification"; SMPTE 377M; the NUT and SWF specifications | `video.rs` |
| MPEG streams | ISO/IEC 11172-1, 13818-1, and 14496-2; ITU-T H.264 | `video.rs` |
| WAVE, AIFF, AU, CAF, VOC, and MIDI | "Multimedia Programming Interface and Data Specifications 1.0"; "EA IFF 85"; Apple's Core Audio specification; Creative Labs; "Standard MIDI Files 1.0" | `sound.rs`, `video.rs` |
| MP3, AAC, AC-3, DTS, AMR, FLAC, and Ogg | ISO/IEC 11172-3, 13818-7, and 14496-3; ATSC A/52; ETSI TS 102 114; RFC 4867, RFC 9639, RFC 3533, and RFC 7845; the Vorbis I specification | `sound.rs` |
| WavPack, TTA, Musepack, Monkey's Audio, DSD, trackers, SID, NSF, and SPC | Each format's published description, named in the code | `sound.rs` |
| OLE 2 compound documents | [MS-CFB], [MS-OLEPS], and the classes of [MS-DOC], [MS-XLS], [MS-PPT], and [MS-OXMSG] | `compound.rs` |
| Office Open XML, OpenDocument, EPUB, and packages in ZIP files | ECMA-376 part 2; OpenDocument 1.3 parts 2 and 3; OpenOffice.org XML File Format 1.0; EPUB OCF 3.3; APPNOTE section 4.5.3 for the sizes of ZIP64; the JAR File Specification; Android's "Application fundamentals"; Apple's "Bundle Programming Guide" | `office.rs` |
| RTF, OneNote, CHM, Outlook, shortcuts, WordPerfect, Access, and DWG | RTF 1.9.1; [MS-ONESTORE]; [MS-CHM]; [MS-PST]; [MS-SHLLINK]; Corel's and the Open Design Alliance's documents | `office.rs` |
| Mobipocket and PalmDOC books | The MobileRead wiki, "PDB" and "MOBI" | `office.rs` |
| 7z, RAR, CAB, WIM, xar, ACE, ARJ, LHA, and ARC | The technical note or manual of each archiver, and [MS-CAB] | `archive.rs` |
| WARC | ISO 28500, "The WARC record" | `archive.rs` |
| ar, deb, and RPM | System V ABI, "Archive File"; ar(5); deb(5) and deb-split(5); Linux Standard Base Core 5.0 | `archive.rs` |
| StuffIt, StuffIt 5, and StuffIt X | Archive Team's file format wiki, "StuffIt" and "StuffIt X" | `archive.rs` |
| Git files | gitformat-bundle(5), gitformat-index(5), and gitformat-pack(5) | `archive.rs` |
| lz4, lzip, LZMA, lzop, compress, zlib, Snappy, ZPAQ, PAR2, VCDIFF, SZDD, and CRX | The LZ4 frame description 1.6.4, the lzip manual, the LZMA specification, RFC 1950, RFC 3284, and the others that the code names | `archive.rs` |
| MySQL tables, indexes, and binary logs | Files that MariaDB 11.8 wrote; its manual, "Binlog Event Header" | `database.rs` |
| Vim's swap and encrypted files | Swap files and encrypted files that Vim wrote | `database.rs` |
| SQLite, Berkeley DB, and GDBM | "Database File Format" and "WAL-mode File Format" of SQLite; the "Reference Guide" of Berkeley DB; the GDBM manual | `database.rs` |
| HDF, NetCDF, Matlab, NumPy, Avro, Parquet, ORC, and CBOR | The specification of each format, and RFC 8949 | `database.rs` |
| pcap, terminfo, gettext catalogs, time zones, and GnuPG's own files | The OPSAWG drafts for pcap and pcapng; term(5); the gettext manual; RFC 9636; the documents of GnuPG | `database.rs` |
| Java, Python, Lua, WebAssembly, LLVM, DEX, Erlang, SPIR-V, Emacs Lisp, device trees, and U-Boot images | The Java Virtual Machine Specification; the numbers that each release of Python writes; the WebAssembly, LLVM, Dalvik, and SPIR-V documents; Devicetree Specification 0.4; mkimage(1) | `program.rs` |
| Precompiled headers of Clang, wrapped LLVM bitcode, and phar archives | Clang, "Precompiled Header and Modules Internals"; "LLVM Bitcode File Format"; the PHP manual, "Phar Signature format" | `program.rs` |
| Bills of materials, keychains, scripts, typed streams, and LZFSE of macOS | bom(5), security(1), osacompile(1), the reference of Apple's Compression library, and files that these programs wrote | `system.rs` |
| PDB symbols, and type libraries | Microsoft, "Portable PDB v1.0", and ECMA-335 section II.24.2.1; LLVM, "The MSF File Format"; the first bytes of type libraries that programs for Windows bring | `system.rs` |
| Qt translations, GObject typelibs, OpenFst, and USD | The Qt Linguist manual; the header of a typelib in the GObject introspection documents; OpenFst, "FstHeader"; Pixar, "OpenUSD" and "USD File Formats" | `system.rs`, `language.rs` |
| Fonts | OpenType 1.9; Apple's TrueType Reference Manual; W3C WOFF 1.0 and 2.0, and "Embedded OpenType (EOT) File Format"; Adobe Type 1 Font Format 1.1; "PSF: Linux console fonts"; the FontForge page on PCF | `font.rs` |
| FAT, NTFS, and partition tables | Microsoft's FAT32 specification 1.03, and UEFI 2.10 section 5.2.1 | `disk.rs` |
| ISO 9660 and UDF | ECMA-119, ECMA-167, and "El Torito" 1.0 | `disk.rs` |
| ext2 to ext4, XFS, Btrfs, F2FS, EROFS, SquashFS, cramfs, romfs, Minix, JFFS2, UBI, swap, LVM, and RAID | The kernel's and each project's published layouts, named in the code | `disk.rs` |
| JFS, ReiserFS, and UFS | Images that mkfs.jfs, mkreiserfs, and makefs wrote; FreeBSD's fs(5) | `disk.rs` |
| HFS, HFS+, and APFS | Apple, "Inside Macintosh: Files", TN1150, and "Apple File System Reference" | `disk.rs` |
| QCOW, QED, VMDK, VDI, VHD, VHDX, and LUKS | QEMU's format documents; VMware, "Virtual Disk Format 5.0"; Microsoft's VHD 1.0 and [MS-VHDX]; the LUKS1 and LUKS2 on-disk formats | `disk.rs` |
| OpenPGP, X.509, and PKCS #7 in binary | RFC 9580, RFC 5280, RFC 2986, RFC 5652, and ITU-T X.690 | `key.rs` |
| Program groups, registries, event logs, crash dumps, help files, shim databases, NTBackup, InstallShield, and SDI | The documents of the libyal project on REGF, EVTX, EVT, and MDMP; M. Winterhoff, "Windows Help File Format"; Archive Team's wiki; Wikipedia, "List of file signatures" | `windows.rs` |
| Linear executables of OS/2 and drivers of Windows 95 | IBM, "LX - Linear eXecutable Module Format Description" | `pe.rs` |
| Amiga, Apple, Commodore 64, ZX Spectrum, Atari, NES, Game Boy, and Mega Drive | The AmigaDOS hunk format; RFC 1740; "MacBinary II Standard"; the DiskCopy 4.2 page of DiscFerret; Schepers's T64, CRT, and PC64 documents; the TZX specification; the NESdev wiki, "iNES"; Pan Docs; Plutiedev, "ROM header"; Archive Team's wiki | `past.rs` |
| Zoo, HA, LBR, NuFX, DMS, RNC, PowerPacker, and Squeeze It | Corion, "The ZOO archive"; ModdingWiki, "Rob Northen Compression"; Archive Team's wiki | `past.rs` |
| SIMH tapes, and fax pages | Bob Supnik, "SIMH Magtape Representation and Handling"; RFC 804 (ITU-T T.4) | `past.rs` |
| Files of Doom, Quake, and Valve's games | The Doom Wiki, "WAD"; Valve, "VPK File Format"; Archive Team's wiki | `past.rs` |
| Lotus 1-2-3, ClarisWorks, dBASE, and FoxPro | Archive Team's wiki; Erik Bachmann, "Xbase Data file (*.dbf)" | `past.rs` |
| ZFS, journals, perf, GCC, locales, and gconv | Sun, "ZFS On-Disk Specification"; systemd, "Journal File Format"; perf.data-file-format; files that GCC and Debian's tools wrote | `data.rs` |
| Java objects, Hadoop, Smile, DuckDB, glTF, Blender, FLIF, NIfTI, Password Safe, E57, bsdiff, bzip3, DAA, ISZ, InDesign, and Word Pro | The specification of each project, named in the code; Archive Team's wiki and Wikipedia's list for the signatures | `data.rs` |
| PuTTY keys, module files, UTF-7, and SYLK | PuTTY's manual, appendix C; "Environment Modules", modulefile; Wikipedia | `language.rs` |
| Keys and certificates in text | RFC 7468, RFC 5958, RFC 4253, OpenSSH's PROTOCOL.key, and RFC 9580 section 6 | `language.rs` |
| JSON and CSV | RFC 8259 and RFC 4180 | `language.rs` |
| XML, HTML, SGML, SVG, and PHP | XML 1.0, the HTML Living Standard, ISO 8879, SVG 2, and the PHP manual | `language.rs` |
| Mail, news, contacts, calendars, and diffs | RFC 5322, 2045, 5536, 4155, 6350, and 5545; POSIX diff, and git-diff(1) | `language.rs` |
| Text pictures and fonts, PostScript, and printer descriptions | The Netpbm, Xlib, and XPM manuals; Adobe Technical Notes 5001, 5003, 5004, and 5005 | `language.rs` |
| Manifests and signatures of JAR files, tests of PHP, and affix files | The JAR File Specification; the PHP project, "Writing Tests"; hunspell(5) | `language.rs` |
| The languages of programs and documents | The standard or manual of each language, named beside its words | `language.rs` |
| `#!` scripts | execve(2), "Interpreter scripts", and env(1) | `script.rs` |
| ASCII | ECMA-6, with the controls of ECMA-48 | `text.rs` |
| UTF-8 | RFC 3629 | `text.rs` |
| UTF-16 with a byte order mark | RFC 2781 | `text.rs` |
| UTF-32 with a byte order mark | The Unicode Standard, section 3.10 | `text.rs` |
| EBCDIC | POSIX, "dd"; the output of dd conv=ascii for each byte | `text.rs` |
| 8-bit text | ISO/IEC 8859-1. Other 8-bit text is "Non-ISO extended-ASCII". | `text.rs` |

An empty file is `empty`, and a file of one byte is too short to tell.

## Private keys of OpenSSH

`ssh`, `ssh-add`, and `ssh-keygen` read them with `userland/crates/bu-ssh/src/sealed.rs`, and
`ssh-keygen` writes them with it. It was written from answers of the one agent that read
OpenSSH's PROTOCOL.key, and from files that Debian's `ssh-keygen` made. The other forms of
`ssh-keygen` are those of RFC 4716 for public keys, and of RFC 5958, RFC 8018, RFC 8017, and RFC 5915
for private ones. The
function that turns a passphrase into the secret of such a file is a port of the original, and it
lives outside this repository, in [bcrypt-pbkdf](https://github.com/ryanbreen/bcrypt-pbkdf).
[CLEAN-ROOM.md](../CLEAN-ROOM.md) says why.

## Algorithms and records of SSH

The names and the messages are those of RFC 4250 to RFC 4254, and each algorithm in
`userland/crates/bu-ssh/src/kex.rs` and `cipher.rs` names its own document. The newer ones are RFC 8268 for
the larger groups of Diffie-Hellman, whose primes are in RFC 3526,
draft-ietf-sshm-ntruprime-ssh with the third version of the NTRU Prime submission to NIST for
sntrup761x25519, and RFC 4418 with draft-miller-secsh-umac for UMAC. The tests hold the vectors of
those documents, and for sntrup761 the first known answer of the submission. The code that came in the same archive was deleted unread. The keys of
hosts in DNS are in the form of RFC 4255, RFC 6594, and RFC 7479, and an answer counts as signed by RFC 6840.

## Signatures of files with SSH keys

`ssh-keygen -Y` makes and checks them with `userland/ssh-keygen/src/sign.rs`. The form is that of
draft-josefsson-sshsig-format, and the form of the certificates in them that of draft-ietf-sshm-cert. The lines of 70
characters, the words of the messages, and what the list of allowed signers can have come from the
manual page and from runs of Debian's `ssh-keygen`.

## Security keys, and limits of keys in SSH

`userland/crates/bu-fido` speaks to a security key by the FIDO Alliance's "Client to Authenticator Protocol" 2.1, with
CBOR (RFC 8949), COSE keys (RFC 9053), and the data of an authenticator from the W3C's "Web Authentication" Level 2, section 6.1.
Its reports are those of the USB "Device Class Definition for HID" 1.11, and it reads and writes them as the
kernel's document "HIDRAW" says. The tests use a device of our own, `bu_fido::fixture`. On Linux it can also be a device of the kernel's
"UHID", and Debian's programs were run with it.

OpenSSH describes some more forms in documents of its own, which the agent that wrote this code did not read. The forms here come from runs of Debian's
programs, version 10.0p2, whose files and messages were looked at from outside:

- the keys, the signatures, and the certificates of security keys (`userland/crates/bu-ssh/src/hard.rs`);
- lists of revoked keys, KRL (`revoked.rs` there);
- the limits of a key in an agent to some hosts, and the login that names the server's key (`bound.rs` there). The agent's own protocol is RFC 9987;
- the messages at the socket of a shared connection (`userland/ssh/src/mux.rs`);
- the channel of a tunnel (`tunnel.rs` in `bu-ssh`). The devices are those of the kernel's document "Universal TUN/TAP device driver".

## Kerberos in SSH, and the rules of PAM on FreeBSD

`userland/crates/bu-krb5` has the messages of Kerberos 5 (RFC 4120) and of GSS-API (RFC 4121), the four kinds of encryption with AES (RFC 3962 and
RFC 8009, on the frame of RFC 3961), the credential cache, and the keytab, for `curl`, `ssh`, and `sshd`. The exchanges of keys and the logins with a
ticket (`ticket.rs` in `bu-ssh`) are those of RFC 4462 and RFC 8732. What these leave open comes from the manual pages, and from runs of Debian's `ssh` and
`sshd` with a KDC of Debian's. `userland/sshd/suite/kerberos.py` does such runs again.

The rules of PAM on FreeBSD (`userland/crates/bu-pam/src/openpam.rs` and `modules/freebsd.rs`) are read as FreeBSD's manual pages describe them: pam.conf(5),
login.access(5), pam_group(8), pam_lastlog(8), pam_login_access(8), pam_nologin(8), pam_self(8), and pam_unix(8).

## Order

The tar checksum is checked first, then JSON, CSV, and the properties of compound
documents, which `-e` can turn off one by one. The formats with a signature follow,
in the order of the code in `lib.rs`. A COFF object has no signature, so it comes
after them, and its section names have to be readable. Pictures without a real
signature are next. Scripts, languages, and text come last.

A language has no signature either. A rule asks for a line that the grammar has and
prose does not, such as a declaration that ends with a semicolon. The words of a rule
come from the manual of the language, and how many lines have to agree was learned by
running the reference on short texts of our own and on the files of Debian's packages.

## Where the answers differ

The reference's answer is kept where it is right. Ours differs where the reference
shows a value that the file does not have, or misses a file that follows the document:

- **Office files.** The parts of an Office file can come in any order in its ZIP file.
  A folder with the name `word`, `xl`, `ppt`, or `visio` is not enough: the file also
  needs the content types or the relationships that every package has. The folder decides
  alone only if the list of members goes on past the bytes that are read. Such a file is
  also known if `zip -r` packed it again, with the folder `_rels` first, or if its sizes
  are those of ZIP64. An IPA file needs an application in `Payload`, in any place there. A ZIP file whose
  first file is the manifest of a JAR is one, however small it is. Property strings are shown whole.
  A shortcut shows the local path of its target, and not the other link details.
- **Pictures, video, and sound.** WAVE files with other chunks before the format are
  still described. The four letters of an IVF codec are shown. The details of E-AC-3
  are left out, and PICT and SGI files have no unnamed numbers. The numbers of a TIFF
  file are read with their types, so a big-endian width of 32 bits is not 0, and the
  bits of a sample and the resolutions are the values and not their offsets.
- **Disks.** An ext file system without a journal is ext4 if it has a feature that only
  ext4 has, as blkid(8) says too. In an NTFS boot sector, a record size below one cluster
  is shown with its sign, such as `2^(-1*-10)` for 1024 bytes. The numbers of a Minix file system are read in its own byte order. QCOW
  images of versions 2 and 3 say once what they are, and are encrypted only if the
  header says so. Before version 4, a SquashFS image gives only its version. UDF and
  the boot record are found anywhere in the sequence of volume descriptors. Boot code
  does not hide the partitions, and labels are shown whole.
- **Data files.** Big-endian gettext catalogs show their messages. Matlab 7.3 files
  are named so. CPython 3.14, Lua 5.5, and every version of WebAssembly are known.
- **Keys.** The versions of X.509 are 1, 2, and 3, and no other number is taken for one. The packets in PGP armor have the
  names of RFC 9580, and its newer algorithms are named.
- **Old files.** The names in a Vim swap file are shown whole. A MySQL table needs a
  version from 6 to 12, and a StuffIt archive all of its marks, so text that begins with
  the same letters is text. An EBCDIC text is also read for its language, line by line.
- **Older computers.** The resources of a MacBinary file start at a multiple of 128 bytes, and its
  second version needs the checksum of its header. A DEGAS picture has the size of one, or unpacks to one, and
  shows its own resolution and colors. A fax page starts with a whole line of the T.4 code.
  An entry of a Zoo archive is described if its mark is there. Tapes of SIMH can have gaps.
  Lotus 1-2-3 files of release 3 to 9.8 are named, and a dBASE table shows the first of its records.
- **Newer data.** The active uberblock gives the version of a ZFS pool. A GUID and the version of GCC are shown as they are written. FLIF images give their sizes, and a
  Blender file since version 5 its version. The size of a file in a VPK, and the serial number of an ISZ file, are
  read at their places. A linear executable names the systems of IBM's document. Event logs of Windows NT to XP are named.
- **Text.** A mailbox needs a day of the week in its first line. JSON is also found in UTF-32 text. A page that
  starts with its `<html>` tag is HTML, whatever languages are in it, and an XHTML page is
  named once. A Python script is one wherever its interpreter is. Assembly with an `.include` line and a
  directive such as `.text` or `.globl` is not a BSD makefile.
- **Fonts.** The names of Unicode and Microsoft in a font are UTF-16, and are shown with all of
  their characters.
- **-z.** Text can start with two bytes that pass for a zlib header, as `HKG` and `x^2`
  do. It is only taken for zlib if all of it decodes, and is described as text otherwise.
- **-k.** A format is one answer with all of its details, where the reference starts a
  new line for some of them. The bytes of one format are not taken for another one,
  such as an lzip file for an MS-DOS program, and one language is named once.

## Add a format

Write the rule from a published specification, and name the document and section
in a comment. Build a sample from the same specification, add it to a fixture in
`userland/file/suite`, and capture the reference's answer with bcapture. Then add
a row above and an entry to FORMATS in `userland/man/pages/man1/file.1`.
