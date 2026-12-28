#!/usr/bin/env python3
"""Check what the programs in a folder that scripts/install.sh made say of themselves.

    python3 tools/breplay/versions.py BINARIES

`NAME --version` starts with the line `NAME (Wonderland) VERSION`, with the version of the
command's own Cargo.toml, and so does the short option where the original's manual gives it the
same meaning. A program for another system does not name Breenix in its help.
"""

from pathlib import Path
import subprocess
import sys
import tomllib

USERLAND = Path(__file__).resolve().parents[2] / "userland"
# These write it to standard error, as the originals do.
ON_STDERR = {"bunzip2", "bzcat", "bzip2", "debugfs", "dumpe2fs"}
SHORT = {
    "-V": "addr2line anacron bits cfdisk chfn chsh clear clockdiff cron crond cronnext debugfs domainname dosfslabel "
          "dumpe2fs fadvise fatlabel hardlink iconv ip ipcmk isosize locale localedef logrotate lsclocks netstat "
          "nisdomainname nm objcopy objdump prlimit ps ranlib red reset route setfont setpgid size socat ss strip "
          "switch_root tracepath ypdomainname",
    "-v": "c++filt cxxfilt elfedit ranlib readelf resize size",
    "-Version": "ip",
}


def table(name):
    lines = (USERLAND / name).read_text(encoding="utf-8").splitlines()
    return [line.split("\t") for line in lines if line and line[0] != "#"]


def said(program, option):
    done = subprocess.run([program, option], stdin=subprocess.DEVNULL, capture_output=True, timeout=60)
    return done.stdout.decode(errors="replace"), done.stderr.decode(errors="replace")


def main(folder):
    packages = {name: name for name, in table("core.tsv") if "/" not in name}
    packages |= {name: package for kind, name, *of in table("names.tsv") if kind == "link" for package in of}
    # POSIX makes the arguments of test operands, so `test --version` is true and silent. bracket goes by [.
    checked = [name for name in packages if name not in ("test", "bracket") and (folder / name).exists()]
    wrong = []
    for name in checked:
        manifest = tomllib.loads((USERLAND / packages[name] / "Cargo.toml").read_text(encoding="utf-8"))
        want = f"{name} (Wonderland) {manifest['package']['version']}"
        for option in ["--version", *(option for option, names in SHORT.items() if name in names.split())]:
            line = said(folder / name, option)[name in ON_STDERR].partition("\n")[0]
            if line != want:
                wrong.append(f"{name} {option}: {line!r}, and not {want!r}")
        if "Breenix" in "".join(said(folder / name, "--help")):
            wrong.append(f"{name} --help names Breenix")
    print(f"{len(checked)} programs, {len(wrong)} wrong")
    print("\n".join(wrong), end="\n" if wrong else "")
    return bool(wrong) or not checked


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    sys.exit(main(Path(sys.argv[1]).absolute()))
