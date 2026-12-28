#!/usr/bin/env python3
"""Turn raw.jsonl of run.py into the table: python3 report.py raw.jsonl[,second.jsonl] ... > table.tsv

One argument for each processor. With two runs of the same rows, joined by a comma, each row is taken
from the run with the verdict that is worse for ours, or the higher ratio when both agree, and other_run_wall_ratio has the other one.

Ratios are ours / Debian's, so less than 1 is faster. The ratio is the median of the ratios of the
pairs. The spread is the interval between the third smallest and the third largest of 12 ratios,
which holds the true median with 96% confidence (for n pairs, the ranks that give at least 95%).
Faster: the ratio is below 0.95 and the whole spread below 1. Slower: above 1.05, and above 1.
A row whose output is larger than Debian's, by however little, never counts as faster: it is
equal, with the cause "larger output". Both sizes are in the table.
Cause "start-up": the row is faster only because our program starts sooner. With the difference
between the starts of the two programs (--version) added to our time, it would not count.
"""
import json
import math
import shlex
import sys
from statistics import median


def rank(n):
    """The largest k for which the k-th smallest to the k-th largest hold the median in 95% of cases."""
    k, tail = 0, 0.0
    while True:
        tail += math.comb(n, k) / 2**n
        if 2 * tail > 0.05:
            return max(k, 1)
        k += 1


def spread(values):
    values = sorted(values)
    k = rank(len(values))
    return values[k - 1], values[-k]


def verdict(middle, low, high):
    if middle < 0.95 and high < 1:
        return "faster"
    if middle > 1.05 and low > 1:
        return "slower"
    return "equal"


def command(row):
    text = [row["tool"], *row["args"]]
    line = " ".join(shlex.quote(a) if a else "''" for a in text)
    if row["names"]:
        line += f" [the names in {row['names']}]"
    if row["stdin"]:
        line += " < " + row["stdin"]
    return line


def read(path):
    setting, start, rows, cipher = None, None, [], None
    with open(path, encoding="utf-8") as f:
        for line in f:
            item = json.loads(line)
            if "setting" in item:
                # A run in two halves has a setting for each.
                packages = {**(setting or item["setting"])["packages"], **item["setting"]["packages"]}
                setting = {**item["setting"], "packages": packages}
            elif "start_up" in item:
                start = {**(start or {}), **item["start_up"]}
            elif "tls" in item:
                cipher = item["tls"]
            else:
                rows.append(item)
    return setting, start, rows, cipher


HEAD = ["row", "command", "debian_program", "debian_package", "processor", "wall_ratio", "wall_spread",
        "cpu_ratio", "cpu_spread", "verdict", "cause", "locale", "processors", "threads_ours", "threads_debian",
        "wall_ours_ms", "wall_debian_ms", "cpu_ours_ms", "cpu_debian_ms", "runs_in_a_sample", "pairs",
        "output_ours_bytes", "output_debian_bytes", "other_run_wall_ratio", "other_run_verdict"]


def summarize(path):
    setting, start, rows, cipher = read(path)
    processor = {"aarch64": "ARM64", "x86_64": "x86-64"}[setting["machine"]]
    out = []
    for row in rows:
        reference = row["reference"]
        base = {"row": row["row"], "command": command(row), "debian_program": reference,
                "debian_package": setting["packages"][reference], "processor": processor, "locale": row["locale"],
                "processors": row["processors"], "tool": row["tool"]}
        if row["status"] != "measured":
            out.append({**base, "verdict": "failed", "cause": row["reason"].replace("\n", " ").replace("\t", " ")})
            continue
        pairs = row["samples"]
        wall = [p["ours"][0] / p["debian"][0] for p in pairs]
        cpu = [p["ours"][1] / p["debian"][1] for p in pairs if p["debian"][1]]
        low, high = spread(wall)
        ratio = median(wall)
        ms = {f"{kind}_{side}_ms": 1000 * median(p[side][i] for p in pairs) / row["runs"]
              for side in ("ours", "debian") for i, kind in enumerate(("wall", "cpu"))}
        result = verdict(ratio, low, high)
        s = start[f"{row['tool']} {reference}"]
        saved = 1000 * (s["debian"] - s["ours"])
        cause = ""
        if result == "faster" and row["debian_bytes"] and row["ours_bytes"] > row["debian_bytes"]:
            result, cause = "equal", "larger output"
        if result == "faster" and (ms["wall_ours_ms"] + saved) / ms["wall_debian_ms"] > 0.95:
            cause = "start-up"
        out.append({**base, "wall": ratio, "wall_ratio": f"{ratio:.3f}", "wall_spread": f"{low:.3f}-{high:.3f}",
                    "cpu_ratio": f"{median(cpu):.3f}" if cpu else "", "cpu": median(cpu) if cpu else None,
                    "cpu_spread": "{:.3f}-{:.3f}".format(*spread(cpu)) if cpu else "", "verdict": result, "cause": cause,
                    "threads_ours": row["ours_threads"], "threads_debian": row["debian_threads"],
                    **{k: f"{v:.3f}" for k, v in ms.items()}, "runs_in_a_sample": row["runs"], "pairs": len(pairs),
                    "output_ours_bytes": row["ours_bytes"], "output_debian_bytes": row["debian_bytes"],
                    "threads": row["threads"], "low": low, "high": high})
    return processor, setting, start, out, cipher


def worse(row):
    """The order of two results of a row: the verdict that is worse for us, then the larger ratio."""
    return ["faster", "equal", "slower"].index(row["verdict"]), row["wall"]


def joined(argument):
    paths = argument.split(",")
    processor, setting, start, rows, cipher = summarize(paths[0])
    for path in paths[1:]:
        others = {r["row"]: r for r in summarize(path)[3]}
        for i, row in enumerate(rows):
            other = others.pop(row["row"], None)
            if other is None:
                continue
            if "wall" in row and "wall" in other and worse(other) > worse(row):
                row, other = other, row
            row["other_run_wall_ratio"], row["other_run_verdict"] = other.get("wall_ratio", ""), other["verdict"]
            rows[i] = row
        rows += others.values()
    return processor, setting, start, rows, cipher


def main():
    print("\t".join(HEAD))
    for path in sys.argv[1:]:
        processor, setting, start, rows, cipher = joined(path)
        for row in rows:
            print("\t".join(str(row.get(name, "")) for name in HEAD))
        done = [r for r in rows if "wall" in r]
        count = {v: sum(r["verdict"] == v for r in rows) for v in ("faster", "equal", "slower", "failed")}
        mean = math.exp(sum(math.log(r["wall"]) for r in done) / len(done))
        cpu = [r["cpu"] for r in done if r["cpu"]]
        by = {}
        for r in done:
            by.setdefault(f"{r['tool']} {r['debian_program']}", []).append(math.log(r["wall"]))
        each = math.exp(sum(sum(v) / len(v) for v in by.values()) / len(by))
        say = lambda *a: print(*a, file=sys.stderr)
        say(processor, count, f"rows {len(rows)}, geometric mean wall {mean:.3f}, "
            f"cpu {math.exp(sum(math.log(c) for c in cpu) / len(cpu)):.3f}, each command counted once {each:.3f}")
        say("faster because of start-up:", sum(r["cause"] == "start-up" for r in rows))
        long = [r for r in done if float(r["wall_debian_ms"]) >= 20]
        say("rows of 20 ms or more for Debian:", len(long), {v: sum(r["verdict"] == v for r in long) for v in
            ("faster", "equal", "slower")}, f"mean {math.exp(sum(math.log(r['wall']) for r in long) / len(long)):.3f}")
        first = [r for r in done if r["processors"] == 4 and r["threads"] == "default" and not
                 (r["row"].endswith(".utf8") and any(q["row"] == r["row"][:-5] for q in done))]
        say("without twins (one thread, second locale):", len(first), {v: sum(r["verdict"] == v for r in first)
            for v in ("faster", "equal", "slower")}, f"mean {math.exp(sum(math.log(r['wall']) for r in first) / len(first)):.3f}")
        larger = [(r["row"], r["output_ours_bytes"], r["output_debian_bytes"]) for r in done
                  if r["output_ours_bytes"] > r["output_debian_bytes"]]
        say("larger output than Debian's:", larger)
        say("threads differ:", [(r["row"], r["threads_ours"], r["threads_debian"]) for r in done
                                if r["threads_ours"] != r["threads_debian"]])
        say("tls:", cipher)
        say("verdicts that differ between the runs:", [(r["row"], r["wall_ratio"], r["verdict"], r["other_run_wall_ratio"],
            r["other_run_verdict"]) for r in done if r.get("other_run_verdict", r["verdict"]) != r["verdict"]])
        order = sorted(done, key=lambda r: r["wall"])
        for r in order[:25]:
            say("best ", r["row"], r["wall_ratio"], r["wall_spread"], "cpu", r["cpu_ratio"], r["cause"], r["wall_debian_ms"])
        for r in reversed(order):
            if r["wall"] > 1.0:
                say("worst", r["row"], r["wall_ratio"], r["wall_spread"], "cpu", r["cpu_ratio"], r["verdict"], r["wall_debian_ms"])


if __name__ == "__main__":
    main()
