#!/usr/bin/env python3
"""Check what the programs in a folder that scripts/install.sh made say of themselves.

    python3 tools/breplay/versions.py BINARIES [PROGRAM]...

Each command of the workspace has to be there, under each of its names. So make the folder with
--privileged, --object-tools, and --system-names, and give the programs that install.sh does not install, battery and
fixtured, each as a PROGRAM.

`NAME --version` starts with the line `NAME (Wonderland) VERSION`, with the version of the
command's own Cargo.toml, and so does the short option where the original's manual gives it the
same meaning. jq has the line at the end of --help: scripts take the number out of `jq --version`, which is
jq-1.7 as in the original.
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


def main(folder, *others):
    members = tomllib.loads((USERLAND / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["members"]
    packages = {name: name for name in members if "/" not in name}
    packages |= {name: package for kind, name, *of in table("names.tsv") if kind == "link" for package in of}
    # POSIX makes the arguments of test operands, so `test --version` is true and silent. bracket goes by [.
    for name in ("test", "bracket"):
        del packages[name]
    given = {program.name: program for program in others}
    wrong = []
    for name, package in packages.items():
        manifest = tomllib.loads((USERLAND / package / "Cargo.toml").read_text(encoding="utf-8"))
        # Bash has one name in this line, also as rbash.
        want = f"{'bash' if name == 'rbash' else name} (Wonderland) {manifest['package']['version']}"
        if name == "jq":
            wanted = {"--version": "jq-1.7", "-V": "jq-1.7", "--help": want}
        else:
            wanted = dict.fromkeys(["--version", *(option for option, names in SHORT.items() if name in names.split())], want)
        for option, want in wanted.items():
            try:
                lines = said(given.get(name, folder / name), option)[name in ON_STDERR].splitlines() or [""]
                line = lines[-1 if option == "--help" else 0]
            except OSError as error:
                wrong.append(f"{name}: {error.strerror}")
                break
            if line != want:
                wrong.append(f"{name} {option}: {line!r}, and not {want!r}")
    print(f"{len(packages)} programs, {len(wrong)} wrong")
    print("\n".join(wrong), end="\n" if wrong else "")
    return bool(wrong)


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    sys.exit(main(*(Path(arg).absolute() for arg in sys.argv[1:])))
