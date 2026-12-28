#!/usr/bin/env python3
"""Write src/tables.rs from the kernel's public headers for programs.

    apt-get download linux-libc-dev
    dpkg-deb -x linux-libc-dev_*.deb headers
    python3 userland/crates/bu-calls/tables.py headers

It takes the numbers of system calls and errors, and the values of the names in sets.txt,
for x86-64 and for ARM64. clang works the values out: it compiles for both processors on
any system, and nothing is run. sets.txt says which names belong together, in the order in
which strace shows them.
"""

import re
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
MACHINES = {"x86_64": "x86_64-linux-gnu", "aarch64": "aarch64-linux-gnu"}
# These came to Linux 6.13, after the headers of Debian 13. The numbers are those of the
# rust-lang libc crate, and are the same on both processors.
LATER = {"setxattrat": 463, "getxattrat": 464, "listxattrat": 465, "removexattrat": 466}

OLD_ARM = ["breakpoint", "cacheflush", "get_tls", "pciconfig_iobase", "pciconfig_read", "pciconfig_write", "set_tls",
           "sync_file_range2", "usr26", "usr32"]

# What the kernel's headers take from those of the C library: types whose size a value needs, and names that none does.
LIBRARY = {
    "sys/types.h": "#pragma once\ntypedef long time_t, off_t;\ntypedef unsigned long size_t, uintptr_t;\n",
    "sys/time.h": "#pragma once\n#include <sys/types.h>\nstruct timeval { long tv_sec, tv_usec; };\n"
                  "struct timespec { long tv_sec, tv_nsec; };\n",
    "sys/socket.h": "#pragma once\ntypedef unsigned short sa_family_t;\nstruct sockaddr { char bytes[16]; };\n",
    "stdint.h": "#pragma once\n#include <linux/types.h>\n" + "".join(
        f"typedef __{letter}{size} {name}{size}_t;\n"
        for letter, name in (("u", "uint"), ("s", "int")) for size in (8, 16, 32, 64)),
    "stddef.h": "#pragma once\n#include <sys/types.h>\n#define offsetof __builtin_offsetof\n",
    "string.h": "#pragma once\n#include <sys/types.h>\nvoid *memset(void *, int, size_t);\n"
                "void *memcpy(void *, const void *, size_t);\n",
    "limits.h": "#pragma once\n#define INT_MAX 0x7fffffff\n",
    "time.h": "#include <sys/time.h>\n",
    "sys/ioctl.h": "", "endian.h": "", "unistd.h": "", "stdlib.h": "", "errno.h": "",
}


def clang(headers, machine, source, *options):
    include = headers / "usr/include"
    command = ["clang", f"--target={MACHINES[machine]}", "-ffreestanding", "-nostdinc", "-w",
               f"-I{include / MACHINES[machine]}", f"-I{include}", f"-I{library.name}", *options, "-x", "c", "-", "-o", "-"]
    done = subprocess.run(command, input=source, capture_output=True, text=True)
    if done.returncode:
        sys.exit(done.stderr)
    return done.stdout


library = tempfile.TemporaryDirectory()
for name, text in LIBRARY.items():
    file = Path(library.name, name)
    file.parent.mkdir(exist_ok=True)
    file.write_text(text)


def includes(files):
    return "".join(f"#include <{file}>\n" for file in ["sys/types.h", "linux/types.h", "linux/ioctl.h", *files])


def defined(headers, machine, files, before=""):
    """The macros of the headers that have a value."""
    text = clang(headers, machine, before + includes(files), "-dM", "-E")
    return re.findall(r"^#define (\w+) \S", text, re.M)


def values(headers, machine, files, names, before=""):
    """What each name is worth, a constant of an enum as well as a macro."""
    lines = [f"unsigned long long value_{i} = (unsigned long long)({name});\n" for i, name in enumerate(names)]
    text = clang(headers, machine, before + includes(files) + "".join(lines), "-S")
    found = dict.fromkeys(names, 0)
    for index, value in re.findall(r"^value_(\d+):\n\s*\.(?:quad|xword)\s+(\S+)", text, re.M):
        found[names[int(index)]] = int(value, 0) % 2**64
    return found


def numbers(headers, prefix, file):
    """The numbers of a kind on each machine, by name."""
    result = {}
    for machine in MACHINES:
        names = [n for n in defined(headers, machine, [file]) if re.fullmatch(prefix, n)]
        for name, value in values(headers, machine, [file], names).items():
            result.setdefault(name, {})[machine] = value
    return result


def read_sets():
    """The sets of sets.txt: a name, the headers, what comes before them, and the members."""
    sets, current = [], None
    for number, line in enumerate((HERE / "sets.txt").read_text().splitlines(), 1):
        line = line.split("#")[0].strip()
        if not line:
            continue
        if match := re.fullmatch(r"\[(\w+)\]\s*(.*)", line):
            words = match[2].split()
            before = "".join(f"#define {w[2:].replace('=', ' ')}\n" for w in words if w.startswith("-D"))
            current = (match[1], [w for w in words if not w.startswith("-D")], before, [])
            sets.append(current)
        elif current:
            current[3].extend(line.split())
        else:
            sys.exit(f"sets.txt:{number}: a name outside of a set")
    return sets


def row(name, value):
    """One line of a table. A name that a processor lacks is left out there."""
    known = [machine for machine in MACHINES if value.get(machine) is not None]
    number = {machine: str(v) if v < 4096 else hex(v) for machine, v in value.items() if v is not None}
    if len(known) == 1:
        return f'    #[cfg(target_arch = "{known[0]}")]\n    ("{name}", {number[known[0]]}),\n'
    if number["x86_64"] == number["aarch64"]:
        return f'    ("{name}", {number["x86_64"]}),\n'
    return f'    ("{name}", either({number["x86_64"]}, {number["aarch64"]})),\n'


def quoted(names):
    return ",\n    ".join(f'"{name}"' for name in names)


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    headers = Path(sys.argv[1])
    out = [f"// Written by userland/crates/bu-calls/tables.py from linux-libc-dev. Do not edit it by hand.\n\n"
           "use crate::{either, Call, Set};\n\n"
           "/// The system calls, by name.\npub const CALLS: &[Call] = &[\n"]
    calls = {name.removeprefix("__NR_"): value for name, value in numbers(
        headers, r"__NR_(?!arch_specific|syscalls|compat)[a-z_]\w*", "asm/unistd.h").items()}
    calls |= {name: dict.fromkeys(MACHINES, number) for name, number in LATER.items()}
    for name, value in sorted(calls.items()):
        out.append(f'    ("{name}", {value.get("x86_64", -1)}, {value.get("aarch64", -1)}),\n')
    # Only 32-bit programs have these. ARM's own ones are not in the headers of the two machines.
    old = {n.removeprefix("__NR_") for n in defined(headers, "x86_64", ["asm/unistd_32.h"]) if re.fullmatch(r"__NR_[a-z_]\w*", n)}
    out.append("];\n\n/// The names of calls that only 32-bit programs have: of both processors, and those of ARM alone.\n"
               f"pub const OLD_CALLS: &[&str] = &[\n    {quoted(sorted(old - set(calls)))},\n];\n"
               f"pub const OLD_ARM_CALLS: &[&str] = &[\n    {quoted(OLD_ARM)},\n];\n")
    out.append("\n/// The errors, by number. The second name of a number follows the first.\n"
               "pub const ERRORS: &[(&str, u16)] = &[\n")
    errors = {name: value["x86_64"] for name, value in numbers(headers, r"E[A-Z0-9]+", "asm/errno.h").items()}
    # A name for the number of another one comes second. The C library adds ENOTSUP (errno(3)).
    second = {"EWOULDBLOCK", "EDEADLOCK", "ENOTSUP"}
    errors["ENOTSUP"] = errors["EOPNOTSUPP"]
    for name, value in sorted(errors.items(), key=lambda item: (item[1], item[0] in second)):
        out.append(f'    ("{name}", {value}),\n')
    out.append("];\n")
    tables = {}
    # A set can have several parts, because not all headers go together.
    for name, files, before, members in read_sets():
        # NAME=VALUE is for what only the C library's headers have, and NAME=x86/arm for what differs.
        given = {m.split("=")[0]: m.split("=")[1] for m in members if "=" in m}
        names = [m.split("=")[0] for m in members]
        found = {}
        for machine in MACHINES:
            wanted = [n for n in names if n not in given]
            only = {n.split("@")[0]: n.split("@")[1] for n in wanted if "@" in n}
            here = [n.split("@")[0] for n in wanted if "@" not in n or n.endswith("@" + machine)]
            for member, value in values(headers, machine, files, here, before).items() if here else ():
                found.setdefault(member, {})[machine] = value
            for member, value in given.items():
                parts = value.split("/")
                found.setdefault(member, {})[machine] = int(parts[-1 if machine == "aarch64" else 0], 0)
        rows = tables.setdefault(name, {})
        rows |= {member.split("@")[0]: row(member.split("@")[0], found[member.split("@")[0]]) for member in names}
    for name, rows in tables.items():
        out.append(f"\npub const {name}: Set = &[\n{''.join(rows.values())}];\n")
    (HERE / "src/tables.rs").write_text("".join(out))


main()
