#!/usr/bin/env python3
"""Put Wonderland's commands in place of Debian's, and keep Debian's beside them: install.py FOLDER

It runs once, while the image is built, after apt has installed the packages with the originals.
FOLDER is what scripts/install.sh makes: a program for each command, and a link for each second name.
It goes to /usr/lib/wonderland/bin, but for its folder languages, which goes where the commands with more
rights than their caller look for it too, /usr/share/wonderland. For each command NAME of the repository's README:

  /usr/bin/NAME               leads to our program there, or whatever the path of the original is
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
# Names of Debian's for whatever program does the job. Here they lead to ours.
JOBS = {"Mail": "mail", "editor": "nano", "infobrowser": "info", "nawk": "gawk", "pager": "less", "pico": "nano"}
# Originals that are in none of FOLDERS. The package of the first two cannot be installed beside another one, and
# the Dockerfile unpacks it. fd is there under this name for scripts that ask for it, and on PATH it is fdfind.
ELSEWHERE = {
    "crond": DEBIAN + "/cronie/usr/sbin/crond",
    "cronnext": DEBIAN + "/cronie/usr/bin/cronnext",
    "fd": "/usr/lib/cargo/bin/fd",
}
# Files of Debian's that a name on PATH leads to, and that start the command. They become ours too.
ALSO = {"mailq": "/usr/share/sendmail/mailq", "newaliases": "/usr/share/sendmail/newaliases"}


@dataclass
class Command:
    name: str
    original: str = ""  # where Debian's program is, before anything is moved
    ours: str = ""      # where ours goes
    how: str = "new"    # new, or in place of a file by dpkg-divert (divert) or update-alternatives
    #                     (alternative), or a link of Debian's to a program that is replaced too (link)


def ask(*words):
    return subprocess.run(words, check=True, capture_output=True, text=True).stdout


def commands(readme=BUILD + "/README.md", second=BUILD + "/names.tsv"):
    """The names in the tables of the README, and the second names that scripts/install.sh links, such as gmake.
    Where ours has a name of its own, it is the original's."""
    text = Path(readme).read_text(encoding="utf-8")
    tables = text.split("\n## Every command\n")[1].split("\n## ")[0]
    names = set(re.findall(r"\[`([^`]+)`\]\(docs/commands/", tables))
    rows = [line.split("\t") for line in Path(second).read_text(encoding="utf-8").splitlines()]
    names |= {row[1] for row in rows if row[0] in ("link", "original")}
    return sorted(names - set(ANSWERS.values()))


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
            # /usr/bin/mailq is a choice, and the package has the program in another folder. ALSO has the choice.
            # Of the two choices of traceroute, one is called traceroute.sbin, and follows the other.
            real = [path for path in real if path in files or os.readlink(path) == "/etc/alternatives/" + name and
                    not files.keys() & set(real)]
        if len(real) > 1:
            sys.exit(f"install.py: {name} is in {' and '.join(real)}")
        if name in RENAMED:
            path = RENAMED[name]
            found.append(Command(name, path, os.path.dirname(path) + "/" + name))
        elif not real:
            found.append(Command(name, ELSEWHERE.get(name, ""), place(name)))
        elif real[0] in files:
            found.append(Command(name, real[0], real[0], "divert"))
        else:
            path = real[0]
            target = "/etc/alternatives/" + name
            while os.path.islink(target) and not (target in files and os.path.basename(target) in names):
                target = os.path.join(os.path.dirname(target), os.readlink(target))
            target = target.replace("/bin/", "/usr/bin/", 1) if target.startswith("/bin/") else target
            how = "link" if target in files and os.path.basename(target) in names else "alternative"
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
        here = os.path.normpath(here)
        ours = os.path.basename(here) in NAMES and os.path.dirname(here) in FOLDERS
        if not leads.startswith("/") and not ours and not os.path.lexists(there):
            os.makedirs(os.path.dirname(there), exist_ok=True)
            os.symlink(here, there)
    # When a new version of such a package is installed, its script gives /usr/bin/ssh-agent these rights
    # again. Through our link that would be our program, which has no need of them. The script
    # leaves a file alone that is in dpkg's list of rights, and dpkg gives them to the original.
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
        links = dict(re.findall(r"^ (\S+) (\S+)$", head.partition("Slaves:")[2].split("Status:")[0], re.M))
        value = re.search(r"^Value: (.+)$", head, re.M)[1]
        chosen = next(part for part in choices.split("\n\n") if part.startswith(f"Alternative: {value}\n"))
        follows = re.findall(r"^ (\S+) (\S+)$", chosen.partition("Slaves:")[2], re.M)
        words = ["--install", re.search(r"^Link: (.+)$", head, re.M)[1], name, target(name), "1000"]
        for slave, path in follows:
            if slave in links:
                words += ["--slave", links[slave], slave,
                          target(os.path.basename(links[slave])) if os.path.basename(links[slave]) in names else path]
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
    for name, path in ALSO.items():
        kept = path + ".debian"  # in its folder, because it is a link to a file there
        ask("dpkg-divert", "--local", "--no-rename", "--divert", kept, "--add", path)
        os.symlink(os.readlink(path), kept)
        link(target(name), path)
    # Debian's lzma is a link to its xz, which goes by its name. Ours are two programs.
    alternatives([one.name for one in found if one.how == "alternative"
                  or one.how == "link" and os.path.basename(one.original) != one.name], target)
    for one in found:
        kept = f"{ORIGINALS}/{one.name}"
        if one.original and not os.path.lexists(kept):
            moved = f"{ORIGINALS}/{os.path.basename(one.original)}"
            os.symlink(moved if one.how == "link" else one.original, kept)


def folders():
    """Our at takes only jobs from a folder that root owns. Debian's gets into it by its group, as before."""
    ask("dpkg-statoverride", "--update", "--add", "root", "daemon", "1770", "/var/spool/cron/atjobs")


def is_ours(path):
    return os.path.realpath(path).startswith(OURS + "/bin/")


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
                chosen[name] = f"{OURS}/bin/{JOBS[name]}" if name in JOBS else original
            elif leads in NAMES:
                kept = f"{ORIGINALS}/{name}"
                ask("dpkg-divert", "--local", "--no-rename", "--divert", kept, "--add", path)
                os.symlink(leads, kept)
                link(kept, path)
    if "nawk" in chosen:
        chosen["awk"] = OURS + "/bin/awk"  # nawk has no choice of its own, and follows awk.
    alternatives(chosen, chosen.get)
    left = [f"{folder}/{name}" for folder in FOLDERS for name in os.listdir(folder)
            if name not in known and name not in JOBS and is_ours(f"{folder}/{name}")]
    if left:
        sys.exit(f"install.py: these lead to ours, and are not names of ours: {' '.join(left)}")


def starters(table=BUILD + "/starters.tsv"):
    """The rows of starters.tsv: NAME to link, name, path, fixed, or none."""
    lines = Path(table).read_text(encoding="utf-8").splitlines()
    return dict(line.split("\t")[:2] for line in lines if line and not line.startswith("#"))


def starter(name, kind):
    """The line of shell that starts an original, or nothing if a link does."""
    program = original = f"{ORIGINALS}/{name}"
    if name in ELSEWHERE:
        program = original = ELSEWHERE[name]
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
    unknown = [one.name for one in found if one.name not in kinds or not one.original and kinds[one.name] != "none"]
    if unknown:
        sys.exit(f"install.py: starters.tsv says nothing of these, or Debian has none: {' '.join(unknown)}")
    # Three names of setarch and kbd have an original on x86-64 alone, and names.py ran on ARM64. A name never hurts.
    need = {"name": "name", "path": "path", "none": "name"}
    for one in found:
        if not one.original:
            continue
        path = f"{LINKS}/debian-{one.name}"
        text = starter(one.name, need.get(kinds[one.name], ""))
        if text:
            Path(path).write_text(text)
            os.chmod(path, 0o755)
        else:
            os.symlink(ELSEWHERE.get(one.name) or f"{ORIGINALS}/{one.name}", path)


def manuals(found):
    """Ours go where man looks first, and nothing of Debian's is moved for them."""
    local = Path("/usr/local/share/man")
    shutil.copytree(BUILD + "/man", local, dirs_exist_ok=True)
    for name, ours in ANSWERS.items():
        for page in local.glob(f"man*/{ours}.*"):  # teapot.8 and teapot.conf.5
            os.symlink(page.name, page.with_name(name + page.name[len(ours):]))
    for one in found:
        # An original's page can have the name of its file: ipcalc-ng for ipcalc. That of fd is called fdfind.
        for name in dict.fromkeys([one.name, os.path.basename(one.original), "fdfind" if one.name == "fd" else one.name]):
            pages = [page for section in "18" for page in Path(f"/usr/share/man/man{section}").glob(f"{glob(name)}.{section}*.gz")]
            if pages:
                page = pages[0]
                (local / page.parent.name).mkdir(exist_ok=True)
                os.symlink(page, local / page.parent.name / f"debian-{one.name}{page.name[len(name):]}")
                break


def glob(name):
    return name.replace("[", "[[]")


def languages(made, to="/usr/share/wonderland/languages"):
    shutil.copytree(made, to, copy_function=shutil.copyfile)


def program(built, path):
    shutil.copy2(built, path)
    os.chmod(path, 0o755)


def main():
    global NAMES
    found = plan()
    NAMES = {one.name for one in found}
    missing = NAMES - set(os.listdir(sys.argv[1]))
    if missing:
        sys.exit(f"install.py: {sys.argv[1]} does not have {' '.join(sorted(missing))}")
    shutil.copytree(sys.argv[1], OURS + "/bin", symlinks=True, copy_function=program,
                    # The second is the list of scripts/install.sh.
                    ignore=lambda *_: [*LEFT_OUT, ".wonderland", "languages"])
    languages(sys.argv[1] + "/languages")
    for one in found:
        if one.name in ANSWERS:
            ours = ANSWERS[one.name]
            os.symlink(f"{OURS}/bin/{ours}", f"{os.path.dirname(one.ours)}/{ours}")
    swap(found, lambda name: f"{OURS}/bin/{name}")
    others(NAMES | set(ANSWERS.values()))
    folders()
    debian_names(found)
    manuals(found)
    with open(OURS + "/commands.tsv", "w") as out:
        out.write("# Each command: where Wonderland's is, where Debian's is now, and what ours is called if not the same\n")
        for one in found:
            kept = ELSEWHERE.get(one.name) or (one.original and f"{ORIGINALS}/{one.name}")
            ours = f"\t{ANSWERS[one.name]}" if one.name in ANSWERS else ""
            out.write(f"{one.name}\t{one.ours}\t{kept or 'Debian has none'}{ours}\n")
    print(f"{len(found)} commands, and {sum(bool(one.original) for one in found)} originals", file=sys.stderr)


NAMES = set()
if __name__ == "__main__":
    main()
