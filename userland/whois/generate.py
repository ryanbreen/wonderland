"""Generate src/tables.rs, which server of a registry holds what, from what IANA
and the regional registries publish (see ../NOTICE). The sources and their dates
are in the head of the generated file. Give a folder to keep the downloads in; those
that are there already are not fetched again.

    python3 generate.py FOLDER
"""
import csv
import email.utils
import ipaddress
import re
import subprocess
import sys
from pathlib import Path

IANA = "https://www.iana.org/"
SOURCES = {
    "root.html": (IANA + "domains/root/db", "IANA, Root Zone Database"),
    "ipv4.csv": (IANA + "assignments/ipv4-address-space/ipv4-address-space.csv", "IANA IPv4 Address Space Registry"),
    "recovered.csv": (
        IANA + "assignments/ipv4-recovered-address-space/ipv4-recovered-address-space-2.csv",
        "IANA IPv4 Recovered Address Space",
    ),
    "ipv6.csv": (
        IANA + "assignments/ipv6-unicast-address-assignments/ipv6-unicast-address-assignments.csv",
        "IANA IPv6 Global Unicast Address Assignments",
    ),
    "as16.csv": (IANA + "assignments/as-numbers/as-numbers-1.csv", "IANA 16-bit Autonomous System Numbers"),
    "as32.csv": (IANA + "assignments/as-numbers/as-numbers-2.csv", "IANA 32-bit Autonomous System Numbers"),
    "nro.txt": (
        "https://ftp.ripe.net/pub/stats/ripencc/nro-stats/latest/nro-delegated-stats",
        "Number Resource Organization, extended allocation and assignment report",
    ),
}
# Generic domains older than ICANN's base registry agreement of 2013, whose
# Specification 10 puts the directory service of every later one at whois.nic.DOMAIN.
OLDER = "asia biz com info mobi name net org post pro tel xxx".split()
REGISTRIES = {
    "whois.afrinic.net": "Afrinic",
    "whois.apnic.net": "Apnic",
    "whois.arin.net": "Arin",
    "whois.lacnic.net": "Lacnic",
    "whois.ripe.net": "Ripe",
    "whois.iana.org": "Iana",
    "": None,
}
REPORTED = {"afrinic": "Afrinic", "apnic": "Apnic", "arin": "Arin", "lacnic": "Lacnic", "ripencc": "Ripe"}

folder = Path(sys.argv[1])
folder.mkdir(parents=True, exist_ok=True)
head = []
for name, (address, title) in SOURCES.items():
    path = folder / name
    if not path.exists():
        subprocess.run(["curl", "-fsSLR", "-o", path, address], check=True)
    day = email.utils.formatdate(path.stat().st_mtime, usegmt=True)[5:16]
    head.append(f"//! - {title}, {day}:\n//!   <{address}>")


def rows(name):
    with open(folder / name, encoding="utf-8", newline="") as data:
        return list(csv.DictReader(data))


def merged(ranges):
    """Neighbors with the same registry become one range."""
    out = []
    for start, end, registry in sorted(ranges):
        if out and out[-1][1] + 1 == start and out[-1][2] == registry:
            out[-1][1] = end
        else:
            out.append([start, end, registry])
    return out


def table(name, kind, ranges, form):
    lines = [f"pub const {name}: &[({kind}, {kind}, Registry)] = &["]
    lines += [f"    ({form(a)}, {form(b)}, {registry})," for a, b, registry in ranges]
    return lines + ["];"]


# Top-level domains.
page = (folder / "root.html").read_text(encoding="utf-8")
generic, others = [], []
for row in re.findall(r"<tr>(.*?)</tr>", page, re.S):
    link = re.search(r'href="/domains/root/db/([a-z0-9-]+)"', row)
    if not link:
        continue
    cells = [re.sub("<[^>]*>", "", cell).strip() for cell in re.findall(r"<td[^>]*>(.*?)</td>", row, re.S)]
    if cells[1] != "Active":
        continue
    later = cells[2] == "Generic" and link[1] not in OLDER
    (generic if later else others).append(link[1])
assert len(generic) > 1000 and "com" in others and "uk" in others, (len(generic), len(others))

# IPv4: the first byte, then what was recovered, then each /16 that the regional
# registries report to be wholly with another one than IANA names. ARIN's answers
# name the server of a network that has gone elsewhere, so its part needs none.
blocks = [None] * (1 << 24)
for row in rows("ipv4.csv"):
    first = int(row["Prefix"].split("/")[0])
    if first < 224:
        blocks[first << 16 : (first + 1) << 16] = [REGISTRIES[row["WHOIS"]] or "Iana"] * 65536
for row in rows("recovered.csv"):
    start, end = (int(ipaddress.ip_address(row[key])) >> 8 for key in ("Start address", "End address"))
    if REGISTRIES[row["Whois"]]:
        blocks[start : end + 1] = [REGISTRIES[row["Whois"]]] * (end + 1 - start)
holders = {}
for line in (folder / "nro.txt").read_text(encoding="utf-8").splitlines():
    fields = line.split("|")
    if len(fields) < 8 or fields[2] != "ipv4" or fields[6] != "assigned":
        continue
    start = int(ipaddress.ip_address(fields[3]))
    for part in range(start >> 16, (start + int(fields[4]) - 1 >> 16) + 1):
        holders.setdefault(part, set()).add(REPORTED[fields[0]])
for part, names in holders.items():
    if len(names) == 1 and blocks[part << 8] not in ("Arin", "Iana"):
        blocks[part << 8 : (part + 1) << 8] = list(names) * 256
v4 = merged((n, n, registry) for n, registry in enumerate(blocks) if registry)

v6 = []
for row in rows("ipv6.csv"):
    network = ipaddress.ip_network(row["Prefix"])
    if REGISTRIES[row["WHOIS"]]:
        v6.append((int(network[0]) >> 64, int(network[-1]) >> 64, REGISTRIES[row["WHOIS"]]))
v6 = merged(v6)

systems = []
for name in ("as16.csv", "as32.csv"):
    for row in rows(name):
        if REGISTRIES.get(row["WHOIS"]):
            ends = row["Number"].split("-")
            systems.append((int(ends[0]), int(ends[-1]), REGISTRIES[row["WHOIS"]]))
systems = merged(systems)


def words(name, items):
    lines, line = [f'pub const {name}: &str = "\\'], ""
    for item in sorted(items):
        if len(line) + len(item) > 90:
            lines.append(line + "\\")
            line = ""
        line += item + " "
    return lines + [line.rstrip() + '";']


out = [
    "//! Generated by generate.py from these sources alone:",
    *head,
    "use super::servers::Registry::{self, *};",
    "",
    "/// The generic top-level domains under ICANN's base registry agreement.",
    *words("GENERIC", generic),
    "/// Every other top-level domain.",
    *words("OTHERS", others),
    "/// The first three bytes of IPv4 addresses.",
    "#[rustfmt::skip]",
    *table("V4", "u32", v4, lambda n: f"0x{n:06x}"),
    "/// The first eight bytes of IPv6 addresses.",
    "#[rustfmt::skip]",
    *table("V6", "u64", v6, lambda n: f"0x{n:016x}"),
    "/// Autonomous system numbers.",
    "#[rustfmt::skip]",
    *table("SYSTEMS", "u32", systems, str),
]
Path(__file__).with_name("src").joinpath("tables.rs").write_text("\n".join(out) + "\n", encoding="utf-8")
print(len(generic), "generic,", len(others), "other domains,", len(v4), len(v6), len(systems), "ranges")
