#!/usr/bin/env python3
"""Put Wonderland's commands in place of Debian's, and keep Debian's beside them: install.py FOLDER

It runs once, while the image is built, after apt has installed the packages with the originals.
FOLDER has bu, the program that holds all commands, and those that own-files names as programs of their
own. For each command NAME of the repository's README:

  /usr/bin/NAME               leads to bu or the command's own program, or whatever the path of the original is
  /usr/lib/debian/bin/NAME    the original, moved there by dpkg-divert, which also makes dpkg put
                              every newer version there
  /usr/local/bin/debian-NAME  leads to the original, or is a line of shell where a link is not enough
                              (starters.tsv says for which, and why)
  man NAME, man debian-NAME   the manual pages of both

Two of ours have names of their own, teapot and waxseal. Here NAME is the original's, nginx or certbot, because
that is what people and scripts type. The name of ours leads to the same program, and to the same page.
"""
import os
import re
import shutil
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path

BUILD = "/build"
OURS = "/usr/lib/wonderland"
DEBIAN = "/usr/lib/debian"
ORIGINALS = DEBIAN + "/bin"
LINKS = "/usr/local/bin"
FOLDERS = ["/usr/sbin", "/usr/bin", "/usr/libexec/man-db", "/usr/libexec/sysstat", "/usr/libexec/sendmail",
           "/usr/lib/openssh"]

# Commands that are left out of the image, and why.
LEFT_OUT = {
    "tones": "it plays only on Breenix",
}
# Commands whose program is ours by a name of its own.
ANSWERS = {"nginx": "teapot", "certbot": "waxseal"}
# Where Debian has the same program under another name.
RENAMED = {
    "inetd": "/usr/sbin/inetutils-inetd",
    "ipcalc": "/usr/bin/ipcalc-ng",
    "rename": "/usr/bin/rename.ul",
    "tftpd": "/usr/sbin/in.tftpd",
}
# Names of Debian's for whatever program does the job. Here they start ours, by a line of shell, because
# bu goes by the name that it is started with.
JOBS = {"editor": "nano", "infobrowser": "info", "nawk": "gawk", "pager": "less", "pico": "nano"}
# The originals in packages that cannot be installed beside another one. The Dockerfile unpacks them.
UNPACKED = {
    "crond": DEBIAN + "/cronie/usr/sbin/crond",
    "cronnext": DEBIAN + "/cronie/usr/bin/cronnext",
    "ping6": DEBIAN + "/iputils-ping/usr/bin/ping6",
}


@dataclass
class Command:
    name: str
    original: str = ""  # where Debian's program is, before anything is moved
    ours: str = ""      # where ours goes
    how: str = "new"    # new, or in place of a file by dpkg-divert (divert) or update-alternatives
    #                     (alternative), or by a chain of Debian's links that ends at ours (link)


def ask(*words):
    return subprocess.run(words, check=True, capture_output=True, text=True).stdout


def commands():
    """The names in the tables of the README, but the original's where ours has a name of its own."""
    text = Path(BUILD, "README.md").read_text(encoding="utf-8")
    tables = text.split("\n## Every command\n")[1].split("\n## ")[0]
    names = sorted(set(re.findall(r"\[`([^`]+)`\]\(docs/commands/", tables)))
    count = int(re.search(r"\*\*(\d+) commands\.\*\*", text)[1])
    if len(names) != count:
        sys.exit(f"install.py: the README says {count} commands, and its tables have {len(names)}")
    originals = {ours: name for name, ours in ANSWERS.items()}
    return sorted(originals.get(name, name) for name in names)


def packaged():
    """Which package each file of FOLDERS is from."""
    files = {}
    names = ask("dpkg-query", "-W", "-f=${binary:Package}\n").split()
    for package in names:
        for path in ask("dpkg-query", "-L", package).splitlines():
            if os.path.dirname(path) in FOLDERS:
                files[path] = package.partition(":")[0]
    return files


def place(name):
    """Where a command goes that Debian does not have: with the programs for root, if its own page is there."""
    page = Path(BUILD, "man/man8", name + ".8")
    if page.exists() and not page.read_bytes().startswith(b".so "):
        return "/usr/sbin/" + name
    return "/usr/bin/" + name


def plan():
    """What to do for each command. Nothing is changed yet."""
    files, names, found = packaged(), commands(), []
    for name in names:
        if name in LEFT_OUT:
            continue
        paths = [f"{folder}/{name}" for folder in FOLDERS if os.path.lexists(f"{folder}/{name}")]
        paths = [path for path in paths if path in files or os.readlink(path).startswith("/etc/alternatives/")]
        # /usr/sbin/ip is a link to /usr/bin/ip, which is enough to change.
        real = [path for path in paths if not (os.path.islink(path) and os.path.realpath(path) in paths)]
        if len(real) > 1:
            sys.exit(f"install.py: {name} is in {' and '.join(real)}")
        if name in RENAMED:
            path = RENAMED[name]
            found.append(Command(name, path, os.path.dirname(path) + "/" + name))
        elif not real:
            found.append(Command(name, UNPACKED.get(name, ""), place(name)))
        elif real[0] in files:
            found.append(Command(name, real[0], real[0], "divert"))
        else:
            path = real[0]
            target = "/etc/alternatives/" + name
            while os.path.islink(target) and not (target in files and os.path.basename(target) in names):
                target = os.path.join(os.path.dirname(target), os.readlink(target))
            target = target.replace("/bin/", "/usr/bin/", 1) if target.startswith("/bin/") else target
            how = "link" if os.path.basename(target) in names else "alternative"
            found.append(Command(name, target, path, how))
    return found


def link(target, path):
    """A link at a path where there may be another file. The name is never missing."""
    os.symlink(target, path + ".new")
    os.replace(path + ".new", path)


def divert(command, target):
    kept = f"{ORIGINALS}/{command.name}"
    ask("dpkg-divert", "--local", "--no-rename", "--divert", kept, "--add", command.original)
    if os.path.islink(command.original):
        # A link such as addr2line -> aarch64-linux-gnu-addr2line has to lead somewhere from there too.
        leads = os.readlink(command.original)
        there, here = (os.path.join(folder, leads) for folder in (ORIGINALS, os.path.dirname(command.original)))
        if not leads.startswith("/") and os.path.basename(leads) not in NAMES and not os.path.lexists(there):
            os.symlink(os.path.normpath(here), there)
    # When a new version of such a package is installed, its script gives /usr/bin/ssh-agent these rights
    # again. Through our link that would be bu, which refuses to run with them, and with it every command.
    # The script leaves a file alone that is in dpkg's list of rights, and dpkg gives them to the original.
    rights = os.lstat(command.original)
    if rights.st_mode & 0o6000 and not os.path.islink(command.original):
        ask("dpkg-statoverride", "--force-statoverride-add", "--add", f"#{rights.st_uid}", f"#{rights.st_gid}",
            f"{rights.st_mode & 0o7777:o}", command.original)
    # A copy and a rename, and not a move, so that the name is never missing: this may be sh's tool, or ours.
    if os.path.islink(command.original):
        os.symlink(os.readlink(command.original), kept)
    else:
        os.link(command.original, kept)
    link(target, command.original)


def alternatives(names, target):
    """Names that Debian gives by update-alternatives, such as vi. target(NAME) joins the choice, and is chosen."""
    for name in names:
        query = subprocess.run(["update-alternatives", "--query", name], capture_output=True, text=True)
        if query.returncode:
            continue  # It follows another name, as updatedb follows locate.
        head, _, choices = query.stdout.partition("\n\n")
        links = dict(re.findall(r"^ (\S+) (\S+)$", head.split("Slaves:")[1].split("Status:")[0], re.M))
        value = re.search(r"^Value: (.+)$", head, re.M)[1]
        chosen = next(part for part in choices.split("\n\n") if part.startswith(f"Alternative: {value}\n"))
        follows = re.findall(r"^ (\S+) (\S+)$", chosen.partition("Slaves:")[2], re.M)
        words = ["--install", re.search(r"^Link: (.+)$", head, re.M)[1], name, target(name), "1000"]
        for slave, path in follows:
            if slave in links:
                words += ["--slave", links[slave], slave, target(slave) if slave in names else path]
        ask("update-alternatives", *words)
        ask("update-alternatives", "--set", name, target(name))


def swap(found, target):
    """Put target(NAME) in place of each command, and the originals in their folder."""
    os.makedirs(ORIGINALS, exist_ok=True)
    os.symlink("bin", DEBIAN + "/sbin")  # pidof is a link to ../sbin/killall5.
    for one in found:
        if one.how == "divert":
            divert(one, target(one.name))
        elif one.how == "new":
            os.symlink(target(one.name), one.ours)
    alternatives([one.name for one in found if one.how == "alternative"], target)
    for one in found:
        kept = f"{ORIGINALS}/{one.name}"
        if one.original and not os.path.lexists(kept):
            moved = f"{ORIGINALS}/{os.path.basename(one.original)}"
            os.symlink(moved if one.how == "link" else one.original, kept)


def is_ours(path):
    return os.path.realpath(path).startswith((OURS + "/bu", OURS + "/bin/"))


def others(known):
    """Links of Debian's that lead to one of the commands under a name that Wonderland does not have, such as
    rbash. They lead to Debian's program as before, but for the names in JOBS."""
    chosen = {}
    for folder in FOLDERS:
        for name in sorted(os.listdir(folder)):
            path = f"{folder}/{name}"
            if name in known or not os.path.islink(path) or not is_ours(path):
                continue
            leads = os.readlink(path)
            if leads.startswith("/etc/alternatives/"):
                original = f"{ORIGINALS}/{os.path.basename(os.readlink(leads))}"
                if name in JOBS:
                    original = f"{OURS}/jobs/{name}"
                    os.makedirs(OURS + "/jobs", exist_ok=True)
                    Path(original).write_text(f'#!/bin/sh\nexec {JOBS[name]} "$@"\n')
                    os.chmod(original, 0o755)
                chosen[name] = original
            elif leads in NAMES:
                kept = f"{ORIGINALS}/{name}"
                ask("dpkg-divert", "--local", "--no-rename", "--divert", kept, "--add", path)
                os.symlink(leads, kept)
                link(kept, path)
    if "nawk" in chosen:
        chosen["awk"] = OURS + "/bin/awk"  # nawk has no choice of its own, and follows awk.
    alternatives(chosen, chosen.get)
    left = [f"{folder}/{name}" for folder in FOLDERS for name in os.listdir(folder)
            if name not in known and is_ours(f"{folder}/{name}")]
    if left:
        sys.exit(f"install.py: bu does not know the name of {' '.join(left)}")


def own_files():
    lines = Path(BUILD, "own-files").read_text(encoding="utf-8").splitlines()
    return [line for line in lines if line and not line.startswith("#")]


def starters():
    """What starters.tsv says that a program needs: NAME to (name or path)."""
    rows = {}
    for line in Path(BUILD, "starters.tsv").read_text(encoding="utf-8").splitlines():
        if line and not line.startswith("#"):
            name, kind, _ = line.split("\t")
            rows[name] = kind if kind != "fixed" else ""
    return rows


def starter(name, kind):
    """The line of shell that starts an original, or nothing if a link does."""
    program = original = f"{ORIGINALS}/{name}"
    if name in UNPACKED:
        program = original = UNPACKED[name]
    with open(original, "rb") as file:
        first = file.readline(80)
    if re.match(rb"#! ?/bin/bash\b", first):
        program = f"{ORIGINALS}/bash {program}"  # /bin/bash is ours.
        kind = kind or "name"
    if name in ("scp", "sftp"):
        program += f" -S {ORIGINALS}/ssh"  # They start /usr/bin/ssh, whatever PATH says.
        kind = kind or "name"
    if not kind:
        return ""
    path = f"PATH={ORIGINALS}:$PATH\n" if kind == "path" else ""
    return f'#!/bin/sh\n{path}exec {program} "$@"\n'


def debian_names(found):
    kinds = starters()
    for one in found:
        if not one.original:
            continue
        path = f"{LINKS}/debian-{one.name}"
        text = starter(one.name, kinds.get(one.name, ""))
        if text:
            Path(path).write_text(text)
            os.chmod(path, 0o755)
        else:
            os.symlink(UNPACKED.get(one.name) or f"{ORIGINALS}/{one.name}", path)


def manuals(found):
    """Ours go where man looks first, and nothing of Debian's is moved for them."""
    local = Path("/usr/local/share/man")
    shutil.copytree(BUILD + "/man", local, dirs_exist_ok=True)
    for name, ours in ANSWERS.items():
        for page in local.glob(f"man*/{ours}.*"):  # teapot.8 and teapot.conf.5
            os.symlink(page.name, page.with_name(name + page.name[len(ours):]))
    for one in found:
        # An original's page can have the name of its file: ipcalc-ng for ipcalc.
        for name in dict.fromkeys([one.name, os.path.basename(one.original)]):
            pages = [page for section in "18" for page in Path(f"/usr/share/man/man{section}").glob(f"{glob(name)}.{section}*.gz")]
            if pages:
                page = pages[0]
                (local / page.parent.name).mkdir(exist_ok=True)
                os.symlink(page, local / page.parent.name / f"debian-{one.name}{page.name[len(name):]}")
                break


def glob(name):
    return name.replace("[", "[[]")


def program(built, path):
    shutil.copy2(built, path)
    os.chmod(path, 0o755)


def main():
    global NAMES
    os.makedirs(OURS)
    program(sys.argv[1] + "/bu", OURS + "/bu")
    found = plan()
    NAMES = {one.name for one in found}
    known = set(ask(OURS + "/bu", "--list").split()) | set(ANSWERS)
    if not NAMES <= known:
        sys.exit(f"install.py: bu does not have {' '.join(sorted(NAMES - known))}")
    # update-alternatives wants a file for each choice, so its names get links in a folder.
    os.makedirs(OURS + "/bin")
    own = own_files()
    for one in found:
        ours = ANSWERS.get(one.name, one.name)
        if ours in own:
            program(f"{sys.argv[1]}/{ours}", f"{OURS}/bin/{ours}")
        else:
            os.symlink("../bu", f"{OURS}/bin/{ours}")
        if ours != one.name:
            os.symlink(ours if ours in own else "../bu", f"{OURS}/bin/{one.name}")
            os.symlink(f"{OURS}/bin/{ours}", f"{os.path.dirname(one.ours)}/{ours}")
    os.symlink(OURS + "/bu", "/usr/bin/bu")
    swap(found, lambda name: f"{OURS}/bin/{name}")
    others(known | {"bu"})
    debian_names(found)
    manuals(found)
    with open(OURS + "/commands.tsv", "w") as out:
        out.write("# Each command: where Wonderland's is, where Debian's is now, and what ours is called if not the same\n")
        for one in found:
            kept = UNPACKED.get(one.name) or (one.original and f"{ORIGINALS}/{one.name}")
            ours = f"\t{ANSWERS[one.name]}" if one.name in ANSWERS else ""
            out.write(f"{one.name}\t{one.ours}\t{kept or 'Debian has none'}{ours}\n")
    print(f"{len(found)} commands, and {sum(bool(one.original) for one in found)} originals", file=sys.stderr)


NAMES = set()
if __name__ == "__main__":
    main()
