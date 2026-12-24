//! The names that groff_mdoc(7) lists for the arguments of `.St`, `.Lb`, and
//! `.Dt`.

/// Standards, without the dash of their abbreviations.
pub(crate) const STANDARDS: &[(&str, &str)] = &[
    ("ansiC", "ANSI X3.159-1989 (\\[lq]ANSI\\~C89\\[rq])"),
    ("ansiC-89", "ANSI X3.159-1989 (\\[lq]ANSI\\~C89\\[rq])"),
    ("ieee754", "IEEE Std 754-1985"),
    (
        "ieee1275-94",
        "IEEE Std 1275-1994 (\\[lq]Open Firmware\\[rq])",
    ),
    ("iso8601", "ISO 8601"),
    ("iso8802-3", "ISO/IEC 8802-3:1989"),
    ("iso9945-1-90", "ISO/IEC 9945-1:1990 (\\[lq]POSIX.1\\[rq])"),
    ("iso9945-1-96", "ISO/IEC 9945-1:1996 (\\[lq]POSIX.1\\[rq])"),
    ("iso9945-2-93", "ISO/IEC 9945-2:1993 (\\[lq]POSIX.2\\[rq])"),
    ("isoC", "ISO/IEC 9899:1990 (\\[lq]ISO\\~C90\\[rq])"),
    (
        "isoC-amd1",
        "ISO/IEC 9899/AMD1:1995 (\\[lq]ISO\\~C90, Amendment 1\\[rq])",
    ),
    (
        "isoC-tcor1",
        "ISO/IEC 9899/TCOR1:1994 (\\[lq]ISO\\~C90, Technical Corrigendum 1\\[rq])",
    ),
    (
        "isoC-tcor2",
        "ISO/IEC 9899/TCOR2:1995 (\\[lq]ISO\\~C90, Technical Corrigendum 2\\[rq])",
    ),
    ("isoC-2011", "ISO/IEC 9899:2011 (\\[lq]ISO\\~C11\\[rq])"),
    ("isoC-90", "ISO/IEC 9899:1990 (\\[lq]ISO\\~C90\\[rq])"),
    ("isoC-99", "ISO/IEC 9899:1999 (\\[lq]ISO\\~C99\\[rq])"),
    ("p1003.1", "IEEE Std 1003.1 (\\[lq]POSIX.1\\[rq])"),
    ("p1003.1-2001", "IEEE Std 1003.1-2001 (\\[lq]POSIX.1\\[rq])"),
    ("p1003.1-2004", "IEEE Std 1003.1-2004 (\\[lq]POSIX.1\\[rq])"),
    ("p1003.1-2008", "IEEE Std 1003.1-2008 (\\[lq]POSIX.1\\[rq])"),
    ("p1003.1-88", "IEEE Std 1003.1-1988 (\\[lq]POSIX.1\\[rq])"),
    ("p1003.1-90", "ISO/IEC 9945-1:1990 (\\[lq]POSIX.1\\[rq])"),
    ("p1003.1-96", "ISO/IEC 9945-1:1996 (\\[lq]POSIX.1\\[rq])"),
    ("p1003.1b", "IEEE Std 1003.1b (\\[lq]POSIX.1\\[rq])"),
    ("p1003.1b-93", "IEEE Std 1003.1b-1993 (\\[lq]POSIX.1\\[rq])"),
    ("p1003.1c-95", "IEEE Std 1003.1c-1995 (\\[lq]POSIX.1\\[rq])"),
    (
        "p1003.1g-2000",
        "IEEE Std 1003.1g-2000 (\\[lq]POSIX.1\\[rq])",
    ),
    ("p1003.1i-95", "IEEE Std 1003.1i-1995 (\\[lq]POSIX.1\\[rq])"),
    ("p1003.2", "IEEE Std 1003.2 (\\[lq]POSIX.2\\[rq])"),
    ("p1003.2-92", "IEEE Std 1003.2-1992 (\\[lq]POSIX.2\\[rq])"),
    ("p1003.2a-92", "IEEE Std 1003.2a-1992 (\\[lq]POSIX.2\\[rq])"),
    (
        "susv1",
        "Version\\~1 of the Single UNIX Specification (\\[lq]SUSv1\\[rq])",
    ),
    (
        "susv2",
        "Version\\~2 of the Single UNIX Specification (\\[lq]SUSv2\\[rq])",
    ),
    (
        "susv3",
        "Version\\~3 of the Single UNIX Specification (\\[lq]SUSv3\\[rq])",
    ),
    (
        "susv4",
        "Version\\~4 of the Single UNIX Specification (\\[lq]SUSv4\\[rq])",
    ),
    (
        "svid4",
        "System V Interface Definition, Fourth Edition (\\[lq]SVID4\\[rq])",
    ),
    (
        "xbd5",
        "X/Open Base Definitions Issue\\~5 (\\[lq]XBD5\\[rq])",
    ),
    (
        "xcu5",
        "X/Open Commands and Utilities Issue\\~5 (\\[lq]XCU5\\[rq])",
    ),
    (
        "xcurses4.2",
        "X/Open Curses Issue\\~4, Version\\~2 (\\[lq]XCURSES4.2\\[rq])",
    ),
    (
        "xns5",
        "X/Open Networking Services Issue\\~5 (\\[lq]XNS5\\[rq])",
    ),
    (
        "xns5.2",
        "X/Open Networking Services Issue\\~5.2 (\\[lq]XNS5.2\\[rq])",
    ),
    (
        "xpg3",
        "X/Open Portability Guide Issue\\~3 (\\[lq]XPG3\\[rq])",
    ),
    (
        "xpg4",
        "X/Open Portability Guide Issue\\~4 (\\[lq]XPG4\\[rq])",
    ),
    (
        "xpg4.2",
        "X/Open Portability Guide Issue\\~4, Version\\~2 (\\[lq]XPG4.2\\[rq])",
    ),
    (
        "xsh5",
        "X/Open System Interfaces and Headers Issue\\~5 (\\[lq]XSH5\\[rq])",
    ),
];

/// Libraries, without `lib`.
pub(crate) const LIBRARIES: &[(&str, &str)] = &[
    ("archive", "Reading and Writing Streaming Archives Library"),
    ("System", "System Library"),
    ("arm", "ARM Architecture Library"),
    ("arm32", "ARM32 Architecture Library"),
    ("bluetooth", "Bluetooth Library"),
    ("bsm", "Basic Security Module Library"),
    ("bsd", "Utility functions from BSD systems"),
    ("c", "Standard C Library"),
    ("c_r", "Reentrant C Library"),
    ("calendar", "Calendar Arithmetic Library"),
    ("cam", "Common Access Method User Library"),
    ("cdk", "Curses Development Kit Library"),
    ("cipher", "FreeSec Crypt Library"),
    ("compat", "Compatibility Library"),
    ("crypt", "Crypt Library"),
    ("curses", "Curses Library"),
    ("devinfo", "Device and Resource Information Utility Library"),
    ("devstat", "Device Statistics Library"),
    ("disk", "Interface to Slice and Partition Labels Library"),
    ("dwarf", "DWARF Access Library"),
    ("edit", "Command Line Editor Library"),
    ("elf", "ELF Access Library"),
    ("event", "Event Notification Library"),
    ("fetch", "File Transfer Library for URLs"),
    ("form", "Curses Form Library"),
    ("geom", "Userland API Library for kernel GEOM subsystem"),
    ("gpib", "General-Purpose Instrument Bus (GPIB) library"),
    ("i386", "i386 Architecture Library"),
    ("intl", "Internationalized Message Handling Library"),
    ("ipsec", "IPsec Policy Control Library"),
    ("ipx", "IPX Address Conversion Support Library"),
    ("iscsi", "iSCSI protocol library"),
    ("jail", "Jail Library"),
    ("kiconv", "Kernel side iconv library"),
    ("kse", "N:M Threading Library"),
    ("kvm", "Kernel Data Access Library"),
    ("m", "Math Library"),
    ("m68k", "m68k Architecture Library"),
    ("magic", "Magic Number Recognition Library"),
    ("md", "Message Digest (MD4, MD5, etc.) Support Library"),
    ("memstat", "Kernel Memory Allocator Statistics Library"),
    ("menu", "Curses Menu Library"),
    ("netgraph", "Netgraph User Library"),
    (
        "netpgp",
        "Netpgp signing, verification, encryption and decryption",
    ),
    ("ossaudio", "OSS Audio Emulation Library"),
    ("pam", "Pluggable Authentication Module Library"),
    ("pcap", "Packet Capture Library"),
    ("pci", "PCI Bus Access Library"),
    ("pmc", "Performance Counters Library"),
    ("posix", "POSIX Compatibility Library"),
    ("prop", "Property Container Object Library"),
    ("pthread", "POSIX Threads Library"),
    ("puffs", "puffs Convenience Library"),
    ("refuse", "File System in Userspace Convenience Library"),
    ("resolv", "DNS Resolver Library"),
    ("rpcsec_gss", "RPC GSS-API Authentication Library"),
    ("rpcsvc", "RPC Service Library"),
    ("rt", "POSIX Real-time Library"),
    ("sdp", "Bluetooth Service Discovery Protocol User Library"),
    ("ssp", "Buffer Overflow Protection Library"),
    ("termcap", "Termcap Access Library"),
    ("terminfo", "Terminal Information Library"),
    ("thr", "1:1 Threading Library"),
    ("ufs", "UFS File System Access Library"),
    ("ugidfw", "File System Firewall Interface Library"),
    ("ulog", "User Login Record Library"),
    ("usbhid", "USB Human Interface Devices Library"),
    ("util", "System Utilities Library"),
    ("vgl", "Video Graphics Library"),
    ("x86_64", "x86_64 Architecture Library"),
    ("z", "Compression Library"),
];

/// The versions of systems for `.Os`.
pub(crate) const VERSIONS: &[(&str, &str)] = &[
    (
        "NetBSD",
        " 0.8 0.8a 0.9 0.9a 1.0 1.0a 1.1 1.2 1.2a 1.2b 1.2c 1.2d 1.2e 1.3 1.3a 1.4 \
          1.4.1 1.4.2 1.4.3 1.5 1.5.1 1.5.2 1.5.3 1.6 1.6.1 1.6.2 1.6.3 2.0 2.0.1 \
          2.0.2 2.0.3 2.1 3.0 3.0.1 3.0.2 3.0.3 3.1 3.1.1 4.0 4.0.1 5.0 5.0.1 5.0.2 \
          5.1 5.1.2 5.1.3 5.1.4 5.2 5.2.1 5.2.2 6.0 6.0.1 6.0.2 6.0.3 6.0.4 6.0.5 \
          6.0.6 6.1 6.1.1 6.1.2 6.1.3 6.1.4 6.1.5 7.0 7.0.1 7.0.2 7.1 7.1.1 7.1.2 7.2 \
          8.0 8.1 ",
    ),
    (
        "FreeBSD",
        " 1.0 1.1 1.1.5 1.1.5.1 2.0 2.0.5 2.1 2.1.5 2.1.6 2.1.7 2.2 2.2.1 2.2.2 2.2.5 \
          2.2.6 2.2.7 2.2.8 2.2.9 3.0 3.1 3.2 3.3 3.4 3.5 4.0 4.1 4.1.1 4.2 4.3 4.4 \
          4.5 4.6 4.6.2 4.7 4.8 4.9 4.10 4.11 5.0 5.1 5.2 5.2.1 5.3 5.4 5.5 6.0 6.1 \
          6.2 6.3 6.4 7.0 7.1 7.2 7.3 7.4 8.0 8.1 8.2 8.3 8.4 9.0 9.1 9.2 9.3 10.0 \
          10.1 10.2 10.3 10.4 11.0 11.1 11.2 11.3 12.0 12.1 ",
    ),
    (
        "OpenBSD",
        " 2.0 2.1 2.2 2.3 2.4 2.5 2.6 2.7 2.8 2.9 3.0 3.1 3.2 3.3 3.4 3.5 3.6 3.7 3.8 \
          3.9 4.0 4.1 4.2 4.3 4.4 4.5 4.6 4.7 4.8 4.9 5.0 5.1 5.2 5.3 5.4 5.5 5.6 5.7 \
          5.8 5.9 6.0 6.1 6.2 6.3 6.4 6.5 6.6 ",
    ),
    (
        "DragonFly",
        " 1.0 1.1 1.2 1.3 1.4 1.5 1.6 1.7 1.8 1.8.1 1.9 1.10 1.11 1.12 1.12.2 1.13 2.0 \
          2.1 2.2 2.3 2.4 2.5 2.6 2.7 2.8 2.9 2.9.1 2.10 2.10.1 2.11 2.12 2.13 3.0 \
          3.0.1 3.0.2 3.1 3.2 3.2.1 3.2.2 3.3 3.4 3.4.1 3.4.2 3.4.3 3.5 3.6 3.6.1 \
          3.6.2 3.7 3.8 3.8.1 3.8.2 4.0 4.0.1 4.0.2 4.0.3 4.0.4 4.0.5 4.0.6 4.1 4.2 \
          4.2.1 4.2.2 4.2.3 4.2.4 4.3 4.4 4.4.1 4.4.2 4.4.3 4.5 4.6 4.6.1 4.6.2 4.7 \
          4.8 4.8.1 4.9 5.0 5.0.1 5.0.2 5.1 5.2 5.2.1 5.2.2 5.3 5.4 5.4.1 5.4.2 5.4.3 \
          5.5 5.6 5.6.1 5.6.2 ",
    ),
    (
        "Darwin",
        " 8.0.0 8.1.0 8.2.0 8.3.0 8.4.0 8.5.0 8.6.0 8.7.0 8.8.0 8.9.0 8.10.0 8.11.0 \
          9.0.0 9.1.0 9.2.0 9.3.0 9.4.0 9.5.0 9.6.0 9.7.0 9.8.0 10.0.0 10.1.0 10.2.0 \
          10.3.0 10.4.0 10.5.0 10.6.0 10.7.0 10.8.0 11.0.0 11.1.0 11.2.0 11.3.0 11.4.0 \
          11.5.0 12.0.0 12.1.0 12.2.0 13.0.0 13.1.0 13.2.0 13.3.0 13.4.0 14.0.0 14.1.0 \
          14.2.0 14.3.0 14.4.0 14.5.0 15.0.0 15.1.0 15.2.0 15.3.0 15.4.0 15.5.0 15.6.0 \
          16.0.0 16.1.0 16.2.0 16.3.0 16.4.0 16.5.0 16.6.0 17.0.0 17.1.0 17.2.0 17.3.0 \
          17.4.0 17.5.0 17.6.0 17.7.0 18.0.0 18.1.0 18.2.0 18.3.0 18.4.0 18.5.0 18.6.0 \
          18.7.0 19.0.0 19.1.0 19.2.0 ",
    ),
];

/// Machines that `.Dt` can name after the section.
pub(crate) const MACHINES: &str =
    " acorn26 acorn32 algor alpha amd64 amiga amigappc arc arm arm26 arm32 armish \
     atari aviion beagle bebox cats cesfic cobalt dreamcast emips evbarm evbmips \
     evbppc evbsh3 ews4800mips hp300 hp700 hpcarm hpcmips hpcsh hppa hppa64 i386 \
     ia64 ibmnws iyonix landisk loongson luna68k luna88k m68k mac68k macppc mips \
     mips64 mipsco mmeye mvme68k mvme88k mvmeppc netwinder news68k newsmips \
     next68k ofppc palm pc532 playstation2 pmax pmppc powerpc prep rs6000 \
     sandpoint sbmips sgi sgimips sh3 shark socppc solbourne sparc sparc64 sun2 \
     sun3 tahoe vax x68k x86_64 xen zaurus ";
