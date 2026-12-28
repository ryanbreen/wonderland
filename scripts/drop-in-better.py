#!/usr/bin/env python3
"""Write the lists of docs/drop-in-better.md, between its markers, from the two tables beside
docs/portable/safer-than-gnu.tsv:

    python3 scripts/drop-in-better.py

The rest of the page is written by hand.
"""
import csv
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PAGE = ROOT / "docs/drop-in-better.md"
KINDS = {"lost data": "Lost data", "security": "Security", "wrong answer": "Wrong answers",
         "misleading message": "Misleading results", "endless wait or memory": "Work without end"}


def table(name):
    with open(ROOT / "docs/portable" / name, encoding="utf-8", newline="") as f:
        return list(csv.DictReader(f, delimiter="\t", quoting=csv.QUOTE_NONE))


def result(row):
    if row["verdict"] == "failed":
        return "no time: " + row["cause"]
    low, high = row["wall_spread"].split("-")
    cause = f" ({row['cause']})" if row["cause"] else ""
    return f"{row['wall_ratio']} ({low} to {high}), **{row['verdict']}**{cause}, {float(row['wall_debian_ms']):.1f} ms"


def speed():
    rows = {}
    for row in table("drop-in-better-speed.tsv"):
        rows.setdefault(row["row"], {})[row["processor"]] = row
    out = ["| Row | Command | Debian's program | ARM64 | x86-64 |", "|---|---|---|---|---|"]
    for name, both in sorted(rows.items()):
        row = both["ARM64"]
        text = row["command"].replace("|", "\\|")
        if row["locale"] != "C":
            text = f"LC_ALL={row['locale']} {text}"
        one = ", one processor" if row["processors"] == "1" else ""
        out.append(f"| {name} | `{text}`{one} | {row['debian_program'].rsplit('/', 1)[1]} "
                   f"| {result(row)} | {result(both['x86-64'])} |")
    return "\n".join(out)


def plain(text):
    return re.sub(r"([\\*_<>\[\]`|])", r"\\\1", text)


def differences():
    rows = table("drop-in-better-differences.tsv")
    out = []
    for kind, title in KINDS.items():
        mine = sorted((r for r in rows if r["kind"] == kind), key=lambda r: r["program"])
        out.append(f"### {title}: {len(mine)}")
        for row in mine:
            cve = f" ({row['cve']})" if row["cve"] else ""
            out.append(f"**{plain(row['program'])}**{cve}\\\n*The original:* {plain(row['original'])}\\\n"
                       f"*Ours:* {plain(row['ours'])}\n\n```sh\n{row['example']}\n```")
    return "\n\n".join(out)


def main():
    text = PAGE.read_text(encoding="utf-8")
    for name, body in (("speed", speed()), ("differences", differences())):
        begin, end = f"<!-- {name}: written by scripts/drop-in-better.py -->", f"<!-- {name}: end -->"
        before, rest = text.split(begin)
        text = f"{before}{begin}\n\n{body}\n\n{end}{rest.split(end)[1]}"
    PAGE.write_text(text, encoding="utf-8")


if __name__ == "__main__":
    main()
