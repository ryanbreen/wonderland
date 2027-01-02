#!/usr/bin/env python3
"""Find out which of Debian's programs need a starter, by running them: names.py [NAME...] >> starters.tsv

scripts/container.py starts it, and puts the rows in their places: python3 scripts/container.py names NAME...

An original has its own name in /usr/lib/debian/bin, and debian-NAME in /usr/local/bin. That is a
link where nothing speaks against it. Two things do, and this program tests each original for both:

  name    The program looks at the name that started it. It runs twice with the same arguments, once
          as NAME and once as debian-NAME, and what it does must be the same. A name in a message does
          not count.
  path    The program starts other programs of the list, as tar starts gzip. A link would then time
          Wonderland's gzip. Each command of the list is covered by a line that notes who was started.
          Then the program does a task in which it could start others.

Some look for the others in a place of their own, and no PATH changes that. These rows say "fixed":
debian-NAME then runs with Wonderland's commands behind it. The rows of the others say "link", and
those of commands that Debian does not have say "none", with the reason in NO_ORIGINAL.

It runs in a container made from the stage "originals" of the Dockerfile, as root, with nothing in it
that matters: some of these programs change the system. Programs are only run, never read.
"""
import os
import re
import shutil
import signal
import subprocess
import sys
import threading
from concurrent.futures import ThreadPoolExecutor

import install

ROOM = "/tmp/names"
NOTES = ROOM + "/started"
PLAIN = ROOM + "/plain"      # the originals under their own names
OTHER = ROOM + "/other"      # and as debian-NAME
COVERS = ROOM + "/covers"

# Without an argument these end every process or stay behind as servers, so they get only options that
# print something.
OPTIONS_ONLY = ("halt poweroff reboot shutdown telinit "
                "agetty atd cron crond ftpd getty inetd nginx ntpd sendmail sshd syslogd telnetd tftpd watchdog").split()
# This one was found the hard way: pidof is killall5 by another name, and as debian-pidof it did what
# killall5 does, which ended the test and all else in the container.
UNSAFE = {"pidof": "pidof: as debian-pidof it is killall5, which ends every process", "killall5": "killall5: pidof is the same program",
          # These two can take longer than a probe may, by either name.
          "mailq": "mailq: as debian-mailq it is sendmail", "newaliases": "newaliases: as debian-newaliases it is sendmail"}

# Commands of ours without a program of Debian's beside them, and why.
NO_ORIGINAL = {
    "bsh psh": "a shell of Wonderland's own",
    "i386 resizecons x86_64": "Debian has it on x86-64 alone",
    "addpart delpart faillog getino groupmems hugetop irqtop klogd lastb lastlog logoutd lsclocks mesg setpgid"
    " uname26 utmpdump write": "no package of Debian 13 has it",
}

# More to try than the probes for everyone: arguments, and what comes on standard input.
MORE = {
    "apropos whatis man": [["printf"]],
    "cal": [["12", "2026"]],
    "dosfsck fsck.fat fsck.msdos fsck.vfat": [["-n", "fat.img"]],
    "dosfslabel fatlabel": [["fat.img"]],
    "e2fsck fsck.ext2 fsck.ext3 fsck.ext4": [["-n", "ext.img"], ["-fn", "ext.img"]],
    "e2label tune2fs dumpe2fs": [["ext.img"], ["-l", "ext.img"]],
    "egrep fgrep grep zgrep zegrep zfgrep": [["o+", "text"], ["o+", "text.gz"]],
    "bzgrep bzegrep bzfgrep": [["o+", "text.bz2"]],
    "lzgrep lzegrep lzfgrep xzgrep xzegrep xzfgrep": [["o+", "text.xz"]],
    "bzcmp bzdiff": [["text.bz2", "other.bz2"]],
    "zcmp zdiff": [["text.gz", "other.gz"]],
    "xzcmp xzdiff lzcmp lzdiff": [["text.xz", "other.xz"]],
    "i386 linux32 linux64 setarch uname26 x86_64": [["uname", "-m"], ["uname", "-r"]],
    "mke2fs mkfs.ext2 mkfs.ext3 mkfs.ext4": [["-n", "-F", "empty.img"], ["-q", "-F", "-U", "clear", "empty.img"]],
    "mkdosfs mkfs.fat mkfs.msdos mkfs.vfat": [["-i", "12345678", "empty.img"]],
    "ex vi view vimdiff": [["-e", "-s", "-c", "set readonly?|set insertmode?|set compatible?", "-c", "qa!"]],
    "nano rnano": [["--version"]],
    "ifup ifdown ifquery": [["-a", "-n"], ["--list"], ["lo"]],
    "install": [["-m", "600", "text", "copy"]],
    "newgrp sg": [["root"], ["root", "-c", "id -g"]],
    "sudo sudoedit": [["-l"], ["true"], ["text"]],
    "su runuser": [["-c", "id", "root"]],
    "pgrep pkill pidwait": [["-x", "no-such-one"], ["-c", "no-such-one"]],
    "skill snice": [["-l"], ["-n", "-c", "no-such-one"]],
    "clear reset tput tset tabs": [["-T", "xterm"]],
    "infotocap captoinfo tic": [["xterm.ti"], ["-x", "xterm.ti"]],
    "psfaddtable psfgettable psfstriptable psfxtable": [["text", "copy"]],
    "domainname dnsdomainname hostname nisdomainname ypdomainname": [["-f"], ["-s"]],
    "ssh": [["-G", "example.org"]],
    "ps": [["-ef"], ["aux"]],
    "dash": [["-c", "echo $-; set -o"]],
    "bash": [["-c", "echo $-; shopt; echo $POSIXLY_CORRECT"]],
    "uuencode uudecode": [["text"]],
    "sha1sum sha256sum md5sum": [["-c", "text"]],
    "rg": [["o+", "text"]],
    "fd fdfind": [["text"], ["-e", "gz"]],
    "jq": [[".", "text"]],
    "make gmake": [["-f", "/dev/null"], ["-v"]],
    "openssl": [["version"], ["sha256", "text"]],
    "gpg gpgv": [["--list-keys"], ["--verify", "text"]],
    "gpg-connect-agent": [["--no-autostart", "/echo x", "/bye"]],
    "gpgconf": [["--list-dirs"], ["--list-components"]],
    "mail mailx bsd-mailx": [["-H"], ["-e"]],
    "mailq newaliases": [["-v"], ["-bp"]],
    "rbash": [["-c", "cd /; echo $-"]],
    "at atq batch": [["-l"], ["now"]],
    "parted partprobe": [["-s", "empty.img", "print"]],
}

# A task in which a program could start another one. {} is the program, run by sh in a folder with
# the files that room() makes.
TASKS = {
    "tar": "{0} -czf a.tgz text; {0} -xzOf a.tgz; {0} -cjf a.tbz text; {0} -tjf a.tbz; {0} -cJf a.txz text;"
           " {0} -tJf a.txz; {0} --zstd -cf a.tzst text; {0} --lzop -cf a.lzo text; {0} -cZf a.tZ text",
    "man": "{0} -P cat 1 printf; {0} -k printf; {0} -w printf; {0} printf",
    "mandb": "{0} -q", "apropos": "{0} printf", "whatis": "{0} printf", "catman": "{0} 1", "lexgrog": "{0} page.1.gz",
    "gunzip": "{0} -c text.gz", "zcat": "{0} text.gz", "uncompress": "{0} -c text.gz", "gzexe": "cp /usr/lib/debian/bin/true t; {0} t",
    "zcmp": "{0} text.gz other.gz", "zdiff": "{0} text.gz other.gz", "zgrep": "{0} o text.gz", "zegrep": "{0} o text.gz",
    "zfgrep": "{0} o text.gz", "zforce": "cp text.gz z; {0} z", "zless": "{0} text.gz", "zmore": "{0} text.gz",
    "znew": "cp text t2; {0} t2; cp text.gz t.Z; {0} t.Z",
    "bzcmp": "{0} text.bz2 other.bz2", "bzdiff": "{0} text.bz2 other.bz2", "bzgrep": "{0} o text.bz2",
    "bzegrep": "{0} o text.bz2", "bzfgrep": "{0} o text.bz2", "bzless": "{0} text.bz2", "bzmore": "{0} text.bz2",
    "xzcmp": "{0} text.xz other.xz", "xzdiff": "{0} text.xz other.xz", "xzgrep": "{0} o text.xz", "xzegrep": "{0} o text.xz",
    "xzfgrep": "{0} o text.xz", "xzless": "{0} text.xz", "xzmore": "{0} text.xz",
    "lzcmp": "{0} text.xz other.xz", "lzdiff": "{0} text.xz other.xz", "lzgrep": "{0} o text.xz", "lzegrep": "{0} o text.xz",
    "lzfgrep": "{0} o text.xz", "lzless": "{0} text.xz", "lzmore": "{0} text.xz",
    "zstdgrep": "{0} o text.zst", "zstdless": "{0} text.zst",
    "egrep": "{0} o text", "fgrep": "{0} o text",
    "less": "{0} text; {0} text.gz", "more": "{0} text",
    "ldd": "{0} /usr/lib/debian/bin/ls", "tzselect": "printf '2\\n49\\n1\\n1\\n' | {0}", "nroff": "{0} -man page.1",
    "groff": "{0} -k -s -p -t -e -Tutf8 page.1; {0} -Tps -man page.1; {0} -Tpdf -man page.1; {0} -Thtml -man page.1",
    "neqn": "{0} text", "troff": "{0} -man page.1",
    "info": "{0} ls", "locale": "{0} -a; {0} -m", "localedef": "{0} --list-archive",
    "locate": "{0} text", "updatedb": "{0} --localpaths=/tmp/names --output=db",
    "ssh": "{0} -o BatchMode=yes -J localhost localhost ./given",
    "scp": "{0} -o BatchMode=yes text localhost:", "sftp": "{0} -o BatchMode=yes localhost",
    "ssh-copy-id": "ssh-keygen -q -t ed25519 -N '' -f key; {0} -i key localhost",
    "sshd": "{0} -t", "ssh-add": "{0} -l", "ssh-agent": "{0} ./given",
    "adduser": "{0} --disabled-password --comment '' one", "deluser": "adduser --disabled-password --comment '' two; {0} --remove-home two",
    "addgroup": "{0} three", "delgroup": "groupadd four; {0} four",
    "useradd": "{0} -m five", "userdel": "useradd -m six; {0} -r six", "chsh": "{0} -s /bin/sh root",
    "visudo": "EDITOR=$PWD/given {0}", "vipw": "EDITOR=$PWD/given {0}", "vigr": "EDITOR=$PWD/given {0}", "crontab": "EDITOR=$PWD/given {0} -e; echo '0 0 * * * x' | {0} -",
    "sudoedit": "EDITOR=$PWD/given {0} text",
    "fsck": "{0} -t ext4 -- -n ext.img; {0} -N -t vfat fat.img", "mkfs": "{0} -t ext4 -F empty.img; {0} -t vfat empty.img",
    "mke2fs": "{0} -q -F empty.img", "e2image": "{0} ext.img image", "mount": "{0} -t nfs x:/ /mnt; {0} -o loop ext.img /mnt",
    "umount": "{0} /mnt", "swapon": "{0} empty.img", "losetup": "{0} -a", "partprobe": "{0} empty.img",
    "logrotate": "printf '%s/text {{\\n compress\\n rotate 2\\n postrotate\\n  true\\n endscript\\n}}\\n' $PWD > conf; chmod 644 conf; {0} -f conf -s state",
    "logsave": "{0} log ./given", "run-parts": "mkdir parts; {0} parts", "start-stop-daemon": "{0} --start --exec /usr/lib/debian/bin/true",
    "sa1": "{0} 1 1", "sa2": "{0} -A", "sar": "{0} 1 1; {0} -o sar.data 1 1", "sadf": "{0} -T", "iostat": "{0}", "mpstat": "{0}", "pidstat": "{0}",
    "ifup": "{0} -n -a; printf 'auto lo\\niface lo inet loopback\\n' > ifs; {0} -i ifs lo", "ifdown": "printf 'iface lo inet loopback\\n' > ifs; {0} --force -i ifs lo",
    "ifquery": "{0} --list", "unicode_start": "{0}", "unicode_stop": "{0}", "setfont": "{0}", "loadkeys": "{0} us",
    "shar": "{0} text > s; {0} -C gzip text > s2; {0} -Z text", "unshar": "shar text > s; mkdir u; cd u; {0} ../s",
    "zip": "{0} z.zip text; {0} -T z.zip", "unzip": "zip -q y.zip text; {0} -p y.zip", "zipinfo": "zip -q x.zip text; {0} x.zip", "cpio": "echo text | {0} -o",
    "ed": "printf 'r text\\n!./given\\nq\\n' | {0}", "red": "printf 'q\\n' | {0} text", "ex": "{0} -s -c q text", "vi": "{0} -e -s -c q text", "view": "{0} -e -s -c q text", "vimdiff": "{0} -e -s -c q text",
    "xxd": "{0} text", "nano": "TERM=xterm {0} --version", "file": "{0} text text.gz; {0} -z text.gz", "sort": "{0} -S 1k text", "split": "{0} -l 1 text",
    "patch": "diff -e text other > d; cp text copy; {0} copy d; printf '%s\\n' '--- a' '+++ b' > d; {0} -p0 < d", "sdiff": "{0} text other", "diff3": "{0} text other text",
    "diff": "{0} text other; {0} -l text other", "script": "{0} -c ./given log; {0} -q log2 < /dev/null", "scriptlive": "script -c ./given --log-timing t1 --log-in i1 log1; {0} -T t1 -I i1",
    "su": "{0} -c ./given root", "sudo": "{0} -n ./given", "runuser": "{0} -u root ./given", "login": "{0} -f root < /dev/null", "newgrp": "echo exit | {0} root", "sg": "{0} root ./given",
    "watch": "TERM=xterm timeout 2 {0} -g ./given", "wall": "echo x | {0}", "strip": "cp /usr/lib/debian/bin/true t; {0} t", "ranlib": "ar rc l.a text; {0} l.a", "ar": "{0} rc l.a text",
    "certbot": "{0} plugins", "nginx": "{0} -t", "sendmail": "{0} -bv root", "syslogd": "{0} --help", "cron": "{0} -L 0; kill $(cat /run/crond.pid)", "crond": "{0} -V",
    "anacron": "{0} -T", "awk": "{0} 'BEGIN {{ system(\"./given\") }}'", "gawk": "{0} 'BEGIN {{ system(\"./given\") }}'", "sed": "{0} -n 1p text", "m4": "echo 'syscmd(./given)' | {0}",
    "find": "{0} . -name text -ls", "xargs": "echo x | {0} ./given", "ts": "echo x | {0}", "gettext": "{0} x", "envsubst": "echo x | {0}",
    "socat": "{0} -V; {0} -u SYSTEM:./given STDOUT", "nc": "{0} -h", "ftp": "{0} --help", "telnet": "echo quit | {0}", "wget": "{0} -O- file:x", "curl": "{0} -s file://$PWD/text",
    "lsof": "{0} -p 1", "lspci": "{0}", "lsusb": "{0}", "logger": "{0} -s x", "lslogins": "{0}", "last": "{0}", "hwclock": "{0} --show", "ntpd": "{0} --version",
    "dmesg": "{0}; {0} -H", "journalctl": "{0}", "pstree": "{0}", "top": "TERM=xterm {0} -b -n 1", "resize": "{0}", "tset": "TERM=xterm {0}", "reset": "TERM=xterm {0}",
    "elfedit": "cp /usr/lib/debian/bin/true t; {0} --output-osabi=none t", "objdump": "{0} -h /usr/lib/debian/bin/true", "gzip": "{0} -c text", "bzip2": "{0} -c text", "xz": "{0} -c text", "zstd": "{0} -c text",
    "passwd": "{0} -S root", "chfn": "{0} -f x root", "gpasswd": "{0} -a root root", "newusers": "echo 'seven:x:3000:3000::/tmp/seven:/bin/sh' | {0}", "groupadd": "{0} eight", "shutdown": "{0} -c",
    "rg": "{0} o text; {0} -z o text.gz", "fd": "{0} text -x ./given; {0} -l text", "fdfind": "{0} text -x ./given; {0} -l text",
    "rsync": "{0} text localhost:x; {0} text copy", "rsync-ssl": "{0} --contimeout=1 localhost::x", "make": "printf 'x:\\n\\t./given\\n' | {0} -f -", "gmake": "printf 'x:\\n\\t./given\\n' | {0} -f -",
    "tmux": "TERM=xterm {0} -L x new-session -d ./given; {0} -L x kill-server", "screen": "TERM=xterm {0} -d -m ./given",
    "mail": "echo x | {0} -s x root; {0} -H", "mailx": "echo x | {0} -s x root", "bsd-mailx": "echo x | {0} -s x root",
    "mailq": "{0}", "newaliases": "{0}", "at": "echo true | {0} now", "batch": "echo true | {0}", "atq": "{0}", "atrm": "{0} 1",
    "strace": "{0} ./given", "jq": "echo 1 | {0} .", "ncdu": "{0} -o- .", "openssl": "{0} sha256 text", "gpg": "{0} --list-keys", "gpg-agent": "{0} --daemon ./given",
    "gpg-connect-agent": "{0} /bye", "gpgconf": "{0} --check-programs", "pinentry": "echo GETINFO pid | {0}",
    "htop": "(sleep 1; printf l; sleep 1; printf q; printf q) | TERM=xterm script -qc '{0}' /dev/null",
    "parted": "{0} -s empty.img mklabel gpt print", "nft": "{0} list ruleset", "tcpdump": "{0} -D", "ethtool": "{0} -i lo; {0} lo", "faillock": "{0}", "google-authenticator": "{0} -t -d -f -C -q -u -w 3 -s secret",
    "lsb_release": "{0} -a", "rbash": "{0} -c ./given",
    "vlock": "{0} --help", "agetty": "{0} --help", "sulogin": "{0} --help", "tftpd": "{0} -V", "ftpd": "{0} --version", "telnetd": "{0} --version", "inetd": "{0} --version",
}


def room(folder):
    """A folder with a few small files, one in each format that these programs read."""
    shutil.rmtree(folder, ignore_errors=True)
    os.makedirs(folder)
    text = "".join(f"line {n} of the good book\n" for n in range(1, 21))
    for name, body in ("text", text), ("other", text.replace("line 7", "Line 7")):
        with open(f"{folder}/{name}", "w") as file:
            file.write(body)
        for ending, how in ("gz", "gzip"), ("bz2", "bzip2"), ("xz", "xz"), ("lzma", "lzma"), ("zst", "zstd"), ("Z", "compress"):
            tool = f"{PLAIN}/{how}"
            if os.path.exists(tool):
                with open(f"{folder}/{name}.{ending}", "wb") as out:
                    subprocess.run([tool, "-c", f"{folder}/{name}"], stdout=out, stderr=subprocess.DEVNULL)
    with open(f"{folder}/given", "w") as file:  # for programs that start what they are given
        file.write("#!/bin/sh\n:\n")
    os.chmod(f"{folder}/given", 0o755)
    with open(f"{folder}/xterm.ti", "w") as file:
        subprocess.run([f"{PLAIN}/infocmp", "xterm"], stdout=file)
    with open(f"{folder}/page.1", "w") as file:
        file.write(".TH X 1\n.SH NAME\nx \\- a page\n")
    subprocess.run([f"{PLAIN}/gzip", "-k", f"{folder}/page.1"])
    for name in "empty.img", "ext.img", "fat.img":
        with open(f"{folder}/{name}", "w") as file:
            file.truncate(4 << 20)
    subprocess.run([f"{PLAIN}/mke2fs", "-q", "-F", f"{folder}/ext.img"], capture_output=True)
    subprocess.run([f"{PLAIN}/mkfs.fat", "-i", "12345678", f"{folder}/fat.img"], capture_output=True)


def run(command, cwd, stdin=None, seconds=3, **environment):
    """The status and the output of a command, which ends with all that it started."""
    given = {"PATH": PATH, "TERM": "dumb", "HOME": "/root", "LC_ALL": "C.UTF-8", **environment}
    try:
        child = subprocess.Popen(command, cwd=cwd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                 env=given, start_new_session=True)
    except PermissionError:  # clockdiff has a capability that a container does not.
        return "cannot start", b"", b""
    try:
        out, err = child.communicate(stdin or b"", timeout=seconds)
        status = child.returncode
    except subprocess.TimeoutExpired:
        os.killpg(child.pid, signal.SIGKILL)
        try:
            out, err = child.communicate(timeout=1)
        except subprocess.TimeoutExpired:
            out, err = b"", b""
        status = "did not end"
        out, err = out[:2000], err[:2000]
    try:
        os.killpg(child.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    return status, out, err


def files(folder):
    found = {}
    for name in sorted(os.listdir(folder)):
        path = f"{folder}/{name}"
        if os.path.isfile(path):
            with open(path, "rb") as file:
                found[name] = file.read()
    return found


def result(name, folder, start, arguments, stdin):
    room_here = f"{ROOM}/work-{threading.get_ident()}"
    shutil.rmtree(room_here, ignore_errors=True)
    # The images are large, so only those that a program is given are there.
    shutil.copytree(ROOM + "/files", room_here, ignore=lambda _, names: [x for x in names if x.endswith(".img") and x not in arguments])
    status, out, err = run([start, *arguments], room_here, stdin)
    after = files(room_here)

    def plain(data):
        # The names that differ on purpose.
        data = data.replace(folder.encode() + b"/", b"").replace(room_here.encode(), b"").replace(b"debian-" + name.encode(), name.encode())
        return data
    # A longer name can wrap a message elsewhere.
    return status, plain(out), re.sub(rb"\s+", b" ", plain(err)), {key: plain(value) for key, value in after.items()}


def loose(value):
    """The same without numbers and lengths of blanks, for output that is another each time."""
    status, out, err, after = value
    return status, *(re.sub(rb"[0-9a-f.]+", b"0", re.sub(rb"\s+", b" ", x)) for x in (out, err)), sorted(after)


def by_name(name):
    """The first arguments with which the program does something else as debian-NAME, or nothing."""
    with open(ROOM + "/files/text", "rb") as file:
        text = file.read()
    probes = [(["--version"], None), (["--help"], None), (["--no-such-option"], None)]
    if name not in OPTIONS_ONLY:
        probes += [([], None), ([], text), (["-V"], None), (["-h"], None), (["-Q"], None), (["text"], None),
                   (["text", "other"], None)]
    for ending in "gz", "bz2", "xz", "lzma", "zst":
        if any(word in name for word in ("z", "compress", "less", "tar")):
            with open(f"{ROOM}/files/text.{ending}", "rb") as file:
                probes += [(["text." + ending], None), ([], file.read()), (["-c", "text." + ending], None)]
    for names, more in MORE.items():
        if name in names.split():
            probes += [(arguments, None) for arguments in more]
    for arguments, stdin in probes:
        plain = result(name, PLAIN, f"{PLAIN}/{name}", arguments, stdin)
        other = result(name, OTHER, f"{OTHER}/debian-{name}", arguments, stdin)
        if plain == other:
            continue
        # What is another each time by the same name too, such as a time or a random name, says nothing.
        again = [result(name, PLAIN, f"{PLAIN}/{name}", arguments, stdin) for _ in range(2)]
        if other in again or any(loose(one) != loose(plain) for one in again):
            continue
        if plain not in again and loose(plain) == loose(other):
            continue
        which = "status" if plain[0] != other[0] else "output" if plain[1] != other[1] else "messages" if plain[2] != other[2] else "files"
        if os.environ.get("NAMES_SHOW"):
            print(name, arguments, plain[:3], other[:3], sep="\n    ", file=sys.stderr)
        return " ".join([name, *arguments]) + (" < FILE" if stdin else "") + f": another {which}"
    return ""


def program(name):
    return install.ELSEWHERE.get(name) or f"{install.ORIGINALS}/{name}"


def children(name, start, path):
    """The commands of the list that the program starts in its task."""
    if name not in TASKS:
        return []
    open(NOTES, "w").close()
    folder = ROOM + "/work"
    shutil.rmtree(folder, ignore_errors=True)
    shutil.copytree(ROOM + "/files", folder)
    # What the task itself calls comes from the originals, so that only the program's own show.
    task = TASKS[name].format(f"{install.ORIGINALS}/env PATH={path or PATH} {start}")
    run([f"{install.ORIGINALS}/bash", "-c", task], folder, seconds=20, PATH=f"{install.ORIGINALS}:{PATH}")
    with open(NOTES) as file:
        return sorted({line.strip() for line in file} - {name})


PATH = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin"


def main():
    found = install.plan()
    originals = {one.name: one.original for one in found if one.original}
    shutil.rmtree(ROOM, ignore_errors=True)
    for folder in PLAIN, OTHER, COVERS:
        os.makedirs(folder)
    for name, original in originals.items():
        os.symlink(original, f"{PLAIN}/{name}")
        os.symlink(original, f"{OTHER}/debian-{name}")
    room(ROOM + "/files")
    reasons = {name: reason for names, reason in NO_ORIGINAL.items() for name in names.split()}
    asked = sys.argv[1:] or [one.name for one in found]
    for name in asked:
        if name in originals:
            continue
        if name not in reasons:
            sys.exit(f"names.py: Debian does not have {name}. If its package is missing in scripts/debian-stable.tsv, put it "
                     "there, and if no package has it, say why in NO_ORIGINAL here")
        print(name, "none", reasons[name], sep="\t", flush=True)
    chosen = [name for name in asked if name in originals]
    with ThreadPoolExecutor(8) as pool:
        named = dict(zip(chosen, pool.map(lambda name: UNSAFE.get(name) or by_name(name), chosen)))

    # Cover every command with a line that notes its name, as install.py covers them with ours.
    shutil.copy2("/usr/bin/dash", ROOM + "/sh")
    for name in originals:
        with open(f"{COVERS}/{name}", "w") as file:
            file.write(f"#!{ROOM}/sh\necho {name} >> {NOTES}\nexec {program(name)} \"$@\"\n")
        os.chmod(f"{COVERS}/{name}", 0o755)
    install.NAMES = set(originals)
    install.swap([one for one in found if one.original], lambda name: f"{COVERS}/{name}")
    for name in chosen:
        started = children(name, program(name), "")
        left = children(name, program(name), f"{install.ORIGINALS}:{PATH}") if started else []
        kind = "path" if started != left else "name" if named[name] else "fixed" if left else "link"
        why = [named[name]] if named[name] else []
        if started != left:
            why.append("starts " + " ".join(started))
        if left:
            why.append("starts from a place of its own: " + " ".join(left))
        print(*filter(None, [name, kind, "; ".join(why)]), sep="\t", flush=True)


if __name__ == "__main__":
    main()
