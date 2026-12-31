#!/usr/bin/env python3
"""Log in with Kerberos through one ssh to one sshd, and print what each says of it.

    python3 kerberos.py SSH SSHD [SCENE ...] > transcript

It runs like logins.py, whose accounts it has, in a container of its own with a name server of
nothing but /etc/hosts, and with Debian's openssh-server, openssh-client, krb5-kdc, krb5-admin-server,
and krb5-user: a realm KRB.TEST, whose KDC answers on the loopback interface, is made for the tests
alone. Run it with Debian's two programs, with each of ours beside the other of Debian's, and with
both of ours.
"""
import os
import re
import shutil
import socket
import subprocess
import sys
import time
from pathlib import Path

import logins
from logins import HOME, KEYS, PORT, Lab, clean, sh

SCENES = []
REALM = "KRB.TEST"
HOST = "server.krb.test"
CACHE = HOME / "cache"
KEYTAB = Path("/etc/krb5.keytab")
CONF = f"""[libdefaults]
    default_realm = {REALM}
    dns_lookup_kdc = false
    dns_lookup_realm = false
    rdns = false
    forwardable = true
EXTRA
[realms]
    {REALM} = {{
        kdc = 127.0.0.1
        admin_server = 127.0.0.1
    }}
    OTHER.TEST = {{
        kdc = 127.0.0.1:1
    }}
[domain_realm]
    .krb.test = {REALM}
"""
KDC = f"""[kdcdefaults]
    kdc_ports = 88
    kdc_tcp_ports = 88
[realms]
    {REALM} = {{
        database_name = /tmp/logins/kdc/principal
        key_stash_file = /tmp/logins/kdc/stash
        acl_file = /tmp/logins/kdc/acl
        max_life = 10h
        max_renewable_life = 7d
    }}
"""


def scene(function):
    SCENES.append(function)
    return function


class Realm(Lab):
    def __init__(self, ssh, sshd):
        super().__init__(sshd)
        self.ssh = ssh
        self.kdc = None
        hosts = Path("/etc/hosts").read_text()
        if HOST not in hosts:
            Path("/etc/hosts").write_text(f"127.0.0.1 {HOST} {socket.gethostname()}\n127.0.0.2 alias.krb.test\n{hosts}")
        self.conf()
        (HOME / "kdc").mkdir(mode=0o700)
        os.environ["KRB5_KDC_PROFILE"] = str(HOME / "kdc.conf")
        (HOME / "kdc.conf").write_text(KDC)
        sh("kdb5_util", "create", "-s", "-r", REALM, "-P", "of-the-tests")
        KEYTAB.unlink(missing_ok=True)
        for user in ("una", "ben", "root", "shut", "gone", "una/admin", "stranger"):
            self.admin(f"addprinc -pw {user}-krb {user}")
        for name in (HOST, "other.krb.test"):
            self.admin(f"addprinc -randkey host/{name}")
        self.admin(f"ktadd -k {KEYTAB} host/{HOST}")
        self.admin(f"ktadd -k {HOME}/other.keytab host/other.krb.test")
        self.kdc = subprocess.Popen(["krb5kdc", "-n"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        for _ in range(200):
            try:
                socket.create_connection(("127.0.0.1", 88)).close()
                break
            except OSError:
                time.sleep(0.02)
        key = (KEYS / "host.pub").read_text().rsplit(" ", 1)[0]
        (HOME / "known").write_text(f"[{HOST}]:{PORT} {key}\n[alias.krb.test]:{PORT} {key}\n[127.0.0.1]:{PORT} {key}\n")

    def conf(self, extra=""):
        Path("/etc/krb5.conf").write_text(CONF.replace("EXTRA", extra))

    def admin(self, line):
        return sh("kadmin.local", "-r", REALM, "-q", line)

    def ticket(self, user, *words):
        """A new ticket for the user, or none."""
        CACHE.unlink(missing_ok=True)
        if user:
            sh("kinit", "-c", f"FILE:{CACHE}", *words, user, input=f"{user}-krb\n".encode())

    def rules(self, text):
        Path("/etc/pam.d/sshd").write_text(text)

    def log_in(self, user, *words, options=("GSSAPIAuthentication=yes",), flags=(), host=HOST, show=(), keys=(),
               limit=30, input=b"", env=()):
        """Log in, and print what the client said that is about the login."""
        if self.server is None:
            return None
        command = [self.ssh, "-v", "-F", "none", "-p", str(PORT), "-l", user, "-o", "IdentitiesOnly=yes",
                   "-o", f"UserKnownHostsFile={HOME}/known", "-o", "BatchMode=yes", *flags]
        for option in options:
            command += ["-o", option]
        for key in keys:
            command += ["-i", str(KEYS / key)]
        words = words or ("echo in",)
        env = {"PATH": os.environ["PATH"], "HOME": "/root", "KRB5CCNAME": f"FILE:{CACHE}", **dict(env)}
        try:
            done = subprocess.run([*command, host, *words], input=input, env=env, capture_output=True, timeout=limit)
            status, out, err = done.returncode, done.stdout, done.stderr
        except subprocess.TimeoutExpired as late:
            status, out, err = "too late", late.stdout or b"", late.stderr or b""
        print("$", user, *flags, *options, *keys, host if host != HOST else "", "|", *words)
        for line in err.decode(errors="replace").splitlines():
            line = line.rstrip("\r")
            if line.startswith("debug"):
                found = re.search(r"(Authentications that can continue.*|Authenticated using.*|partial success.*|kex: .*algorithm.*)", line)
                if found:
                    print("  ~", neat(found[1]))
                elif any(re.search(p, line) for p in show):
                    print("  ~", neat(line))
            elif not re.match(r"Authenticated to|Transferred: |Bytes per second|OpenSSH_", line):
                print("  !", neat(line))
        for line in out.decode(errors="replace").splitlines():
            print("  ", neat(line))
        print("  =", status)
        return status

    def caches(self):
        """What is left in /tmp of tickets."""
        time.sleep(0.4)
        left = sorted(Path("/tmp").glob("krb5cc*"))
        print("  caches:", *(neat(f"{f.name} {f.owner()} {f.stat().st_mode & 0o777:o}") for f in left))

    def said(self, *patterns):
        time.sleep(0.2)
        for line in self.log.read_text(errors="replace").splitlines():
            if not patterns or any(re.search(p, line) for p in patterns):
                print("  log:", neat(line))

    def close(self):
        super().close()

    def end(self):
        self.close()
        if self.kdc:
            self.kdc.terminate()
            self.kdc.wait()


def neat(text):
    text = clean(text)
    text = re.sub(r"krb5cc_(\w+?)_\w{6,}", r"krb5cc_\1_XXXXXX", text)
    text = re.sub(r"\b[0-9a-f]{12}\b", "MACHINE", text)
    return re.sub(r"\d\d/\d\d/(\d\d)?\d\d \d\d:\d\d:\d\d", "TIME", text)


LOG = logins.LOG + (r"[Gg][Ss][Ss]", r"krb5|Kerberos")
KEX = ("GSSAPIAuthentication=yes", "GSSAPIKeyExchange=yes")
ON = ("GSSAPIAuthentication yes", "GSSAPIKeyExchange yes")


@scene
def ways(lab):
    """Who gets in by which method, and what the server says of it."""
    for pam in (False, True):
        lab.serve(*ON, pam=pam)
        lab.ticket("una")
        for options in ((), ("GSSAPIAuthentication=yes",), ("GSSAPIKeyExchange=yes",), KEX):
            lab.log_in("una", options=options)
        lab.log_in("ben")
        lab.log_in("nobody-here")
        lab.log_in("nobody-here", options=KEX)
        lab.log_in("root")
        for user in ("root", "shut", "gone", "una/admin", "stranger", None):
            lab.ticket(user)
            name = user or "una"
            lab.log_in({"una/admin": "una", "stranger": "una"}.get(name, name))
            lab.log_in({"una/admin": "una", "stranger": "una"}.get(name, name), options=KEX)
        lab.said(*LOG)


@scene
def gates(lab):
    """The rules of the server for any login, applied to these."""
    lab.ticket("una")
    for lines in (["DenyUsers una"], ["AllowUsers ben"], ["AllowGroups ben"], ["AuthenticationMethods publickey,gssapi-with-mic"],
                  ["AuthenticationMethods gssapi-with-mic,publickey"], ["AuthenticationMethods gssapi-keyex,gssapi-with-mic"],
                  ["AuthenticationMethods gssapi-keyex"], ["ExposeAuthInfo yes"], ["ForceCommand echo forced"]):
        lab.serve(*ON, *lines)
        for options in (("GSSAPIAuthentication=yes",), KEX):
            lab.log_in("una", "cat $SSH_USER_AUTH", options=options, keys=("one",))
        lab.said(*LOG)
    for value in ("no", "prohibit-password", "forced-commands-only", "yes"):
        lab.serve(*ON, f"PermitRootLogin {value}")
        lab.ticket("root")
        lab.log_in("root")
        lab.log_in("root", options=KEX)
        lab.said(*LOG)
    lab.serve(*ON, "MaxAuthTries 2")
    lab.ticket("una")
    lab.log_in("ben", keys=("host",))
    lab.said(*LOG)
    lab.serve("GSSAPIAuthentication no", "GSSAPIKeyExchange yes")
    lab.log_in("una", options=KEX)
    lab.serve("GSSAPIAuthentication no", "Match User una", "GSSAPIAuthentication yes")
    lab.log_in("una", options=KEX)
    lab.serve("GSSAPIAuthentication no", "Match User una", "GSSAPIKeyExchange yes")


@scene
def algorithms(lab):
    """Each key exchange, with and without a host key."""
    lab.ticket("una")
    names = ("gss-gex-sha1-", "gss-group1-sha1-", "gss-group14-sha1-", "gss-group14-sha256-", "gss-group16-sha512-",
             "gss-nistp256-sha256-", "gss-curve25519-sha256-")
    lab.serve(*ON, "GSSAPIKexAlgorithms " + ",".join(names))
    for name in names:
        lab.log_in("una", options=[*KEX, f"GSSAPIKexAlgorithms={name}"])
    lab.serve(*ON)
    for name in names[:2]:
        lab.log_in("una", options=[*KEX, f"GSSAPIKexAlgorithms={name}"])
    lab.log_in("una", options=[*KEX, "StrictHostKeyChecking=yes", "UserKnownHostsFile=/dev/null"])
    lab.log_in("una", options=[*KEX, "StrictHostKeyChecking=yes", "UserKnownHostsFile=/dev/null", "RekeyLimit=20K"],
               input=b"", *("head -c 200000 /dev/zero | wc -c",))
    lab.log_in("una", "head -c 200000 /dev/zero | tr '\\0' x | wc -c; head -c 200000 /dev/zero | tr '\\0' x", options=[*KEX, "RekeyLimit=60K"],
               show=("rekeying", "kex: algorithm"))
    lab.said(*LOG)
    lab.serve(*ON, "HostKey /nowhere")
    lab.log_in("una", options=KEX)
    lab.log_in("una")
    lab.said()


@scene
def names(lab):
    """Which name of the server and of the client is asked for."""
    for lines in ([], ["GSSAPIStrictAcceptorCheck no"]):
        for table in (f"{HOME}/keep.keytab", f"{HOME}/other.keytab"):
            if not (HOME / "keep.keytab").exists():
                shutil.copy(KEYTAB, HOME / "keep.keytab")
            shutil.copy(table, KEYTAB)
            KEYTAB.chmod(0o600)
            lab.serve(*ON, *lines)
            print("  keytab:", Path(table).name)
            lab.ticket("una")
            for more in ((), ("GSSAPIServerIdentity=other.krb.test",), ("GSSAPIServerIdentity=nowhere.krb.test",)):
                for options in (("GSSAPIAuthentication=yes",), KEX):
                    lab.log_in("una", options=[*options, *more])
            lab.said(*LOG)
    shutil.copy(f"{HOME}/keep.keytab", KEYTAB)
    lab.serve(*ON)
    for host in ("alias.krb.test", "127.0.0.1"):
        for more in ((), ("GSSAPITrustDns=yes",)):
            lab.log_in("una", options=["GSSAPIAuthentication=yes", *more], host=host)
    for name in ("una", f"una@{REALM}", "ben", "ben@KRB.TEST", "una@OTHER.TEST"):
        for options in (("GSSAPIAuthentication=yes",), KEX):
            lab.log_in("una", options=[*options, f"GSSAPIClientIdentity={name}"])
    lab.said(*LOG)


@scene
def lists(lab):
    """~/.k5login, and the rules of krb5.conf for names."""
    home = lab.home("una")
    file = home / ".k5login"
    lab.serve(*ON)
    for user in ("una", "ben", "una/admin"):
        lab.ticket(user)
        for text, owner, mode in (("ben@KRB.TEST\n", "una", 0o644), ("una/admin@KRB.TEST\nuna@KRB.TEST\n", "una", 0o644), ("", "una", 0o644),
                                  ("  ben@KRB.TEST  \n", "una", 0o644), ("ben@KRB.TEST # x\n", "una", 0o644), ("#x\nben\n", "una", 0o644),
                                  ("ben@KRB.TEST command\nuna/admin@KRB.TEST ls -l\n", "una", 0o644), ("ben@KRB.TEST\n", "ben", 0o644), ("ben@KRB.TEST\n", "root", 0o600),
                                  ("ben@KRB.TEST\n", "una", 0o666), ("ben@KRB.TEST", "una", 0o600), ("ben@KRB.TEST\r\n", "una", 0o600)):
            file.write_bytes(text.encode())
            sh("chown", owner, file)
            file.chmod(mode)
            print(" ", user, repr(text), owner, oct(mode))
            lab.log_in("una")
        file.unlink()
    for extra in ("    k5login_authoritative = false\n", f"    k5login_directory = {HOME}/lists\n"):
        lab.conf(extra)
        (HOME / "lists").mkdir(exist_ok=True)
        (HOME / "lists/una").write_text("ben@KRB.TEST\n")
        file.write_text("una/admin@KRB.TEST\n")
        lab.serve(*ON)
        for user in ("una", "ben", "una/admin"):
            lab.ticket(user)
            lab.log_in("una")
        file.unlink()
    lab.conf()
    rules = ("RULE:[2:$1](una)", "RULE:[2:$1;$2](^.*;admin$)s/;admin$//", "RULE:[1:$1@$0](ben@KRB.TEST)s/.*/una/", "RULE:[1:$1](^b)s/b/u/ s/e/n/ s/n$/a/",
             "RULE:[1:$1$1](benben)s/ben/una/", "RULE:[1:$1$1](benben)s/.*/una/g", "RULE:[1:$1]", "RULE:[1:$1](n)", "DEFAULT", "DB:x", "nothing", "RULE:[1:una]",
             "RULE:[1:$2una]", "RULE:[1:$1](ben)s/ben/una", "RULE:[1:$1](ben)s:ben:una:", "RULE:una", "RULE:[1:$1](BEN|ben)s/[a-z]+/una/")
    for rule in rules:
        lab.conf()
        text = Path("/etc/krb5.conf").read_text().replace("admin_server", f"auth_to_local = {rule}\n        admin_server", 1)
        Path("/etc/krb5.conf").write_text(text)
        print(" ", rule)
        lab.serve(*ON)
        for user in ("una", "ben", "una/admin"):
            lab.ticket(user)
            lab.log_in("una")
    text = CONF.replace("EXTRA", "").replace("admin_server", "auth_to_local_names = {\n ben = una\n una = ben\n una/admin = una\n}\n        admin_server", 1)
    Path("/etc/krb5.conf").write_text(text)
    lab.serve(*ON)
    for user in ("una", "ben", "una/admin"):
        lab.ticket(user)
        lab.log_in("una")
    lab.conf()
    file.unlink(missing_ok=True)


SHOW = "echo $KRB5CCNAME; klist; ls -l ${KRB5CCNAME#FILE:}"


@scene
def gifts(lab):
    """A ticket that the client hands on."""
    for pam in (False, True):
        for lines in ([], ["GSSAPICleanupCredentials no"]):
            lab.serve(*ON, *lines, pam=pam)
            lab.ticket("una")
            for flags in (("-K",), ("-k",), ("-K", "-k"), ("-k", "-K")):
                lab.log_in("una", SHOW, options=(), flags=flags)
                lab.caches()
            for options in (("GSSAPIDelegateCredentials=yes",), ("GSSAPIDelegateCredentials=yes", "GSSAPIAuthentication=yes"),
                            ("GSSAPIDelegateCredentials=yes", *KEX)):
                lab.log_in("una", SHOW, options=options)
                lab.caches()
            lab.ticket("una", "-F")
            lab.log_in("una", SHOW, options=("GSSAPIDelegateCredentials=yes", *KEX))
            lab.caches()
            lab.said(*LOG)
            for left in Path("/tmp").glob("krb5cc*"):
                left.unlink()


@scene
def renewed(lab):
    """A newer ticket of the client that follows the session."""
    look = "for i in 1 2 3 4 5 6 7 8; do klist -s && klist | grep krbtgt; sleep 1; done"
    for lines in ([], ["GSSAPIStoreCredentialsOnRekey yes"]):
        lab.serve(*ON, *lines)
        for more in ([], ["GSSAPIRenewalForcesRekey=yes"]):
            lab.ticket("una", "-l", "1h")
            options = [*KEX, "GSSAPIDelegateCredentials=yes", *more]
            command = [lab.ssh, "-v", "-F", "none", "-p", str(PORT), "-l", "una", "-o", f"UserKnownHostsFile={HOME}/known", "-o", "BatchMode=yes"]
            for option in options:
                command += ["-o", option]
            client = subprocess.Popen([*command, HOST, look], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                      env={"PATH": os.environ["PATH"], "HOME": "/root", "KRB5CCNAME": f"FILE:{CACHE}"})
            time.sleep(3)
            sh("kinit", "-c", f"FILE:{CACHE}", "-l", "5h", "una", input=b"una-krb\n")
            out, err = client.communicate(timeout=60)
            print("$", *options, *lines)
            lines_out = [neat(line).replace(" ", "") for line in out.decode().splitlines()]
            print("  tickets seen:", len({line for line in out.decode().splitlines()}))
            print("  exchanges:", len(re.findall(r"kex: algorithm: gss", err.decode())))
            for line in err.decode().splitlines():
                if re.search("rekey|enew|redential", line):
                    print("  ~", neat(line))
        lab.said(*LOG, "redential")


@scene
def words(lab):
    """A password that the KDC is asked about."""
    for pam in (False, True):
        for lines in ([], ["KerberosOrLocalPasswd no"], ["KerberosTicketCleanup no"]):
            lab.serve("KerberosAuthentication yes", *lines, pam=pam)
            print(" caches", [neat(p.name) for p in Path("/tmp").glob("krb5cc*")])
            for user, password in (("una", "una-krb"), ("una", "una-pw"), ("ben", "ben-krb"), ("shut", "shut-krb"), ("gone", "gone-krb"), ("root", "root-krb"), ("nobody-here", "x")):
                lab.run(user, "echo $KRB5CCNAME; klist", answers=[password], method="password", options=["NumberOfPasswordPrompts=1"])
                lab.caches()
            lab.said(*LOG)
            for left in Path("/tmp").glob("krb5cc*"):
                left.unlink()


@scene
def without(lab):
    """A server with no keytab, or with one that is no use."""
    kept = KEYTAB.read_bytes()
    for text in (None, b"", b"\x05\x02", b"garbage", kept[:60]):
        KEYTAB.unlink(missing_ok=True)
        if text is not None:
            KEYTAB.write_bytes(text)
        lab.serve(*ON)
        print("  keytab:", None if text is None else len(text))
        lab.ticket("una")
        lab.log_in("una")
        lab.log_in("una", options=KEX)
        lab.said(*LOG)
    KEYTAB.write_bytes(kept)
    for mode, owner in ((0o600, "una"), (0o644, "root"), (0o666, "root")):
        KEYTAB.chmod(mode)
        sh("chown", owner, KEYTAB)
        print("  keytab:", oct(mode), owner)
        lab.serve(*ON)
        lab.log_in("una")
        lab.said(*LOG)
    sh("chown", "root", KEYTAB)
    KEYTAB.chmod(0o600)


@scene
def settings(lab):
    """What each program makes of the settings."""
    def show(*words):
        done = subprocess.run([str(w) for w in words], capture_output=True, text=True)
        print("$", *[w for w in words[1:]])
        for line in (done.stdout + done.stderr).splitlines():
            if re.search("gss|erber", line, re.I):
                print("  ", neat(line))
        print("  =", done.returncode)
    show(lab.ssh, "-Q", "kex-gss")
    show(lab.ssh, "-Q", "GSSAPIKexAlgorithms")
    show(lab.ssh, "-G", "-F", "none", "x")
    for flags in (("-K",), ("-k",), ("-K", "-k"), ("-k", "-K")):
        show(lab.ssh, "-G", "-F", "none", *flags, "x")
    for name in ("GSSAPIAuthentication", "GSSAPIKeyExchange", "GSSAPIDelegateCredentials", "GSSAPITrustDns", "GSSAPIRenewalForcesRekey",
                 "GSSAPIClientIdentity", "GSSAPIServerIdentity", "GSSAPIKexAlgorithms"):
        for value in ("yes", "no", "maybe", "a b", ""):
            show(lab.ssh, "-G", "-F", "none", "-o", f"{name} {value}", "x")
    show(lab.ssh, "-G", "-F", "none", "-o", "GSSAPIKeyExchange=yes", "-o", "GSSAPIKexAlgorithms=+gss-group1-sha1-", "x")
    for value in ("+gss-group1-sha1-", "-gss-group14*", "^gss-gex-sha1-", "gss-*", "gss-gex-sha1-,gss-gex-sha1-", "gss-gex-sha1-toWM5Slw5Ew8Mqkay+al2g==", "curve25519-sha256"):
        show(lab.ssh, "-G", "-F", "none", "-o", f"GSSAPIKexAlgorithms={value}", "x")
        show(lab.sshd, "-T", "-f", "/dev/null", "-h", KEYS / "host", "-o", f"GSSAPIKexAlgorithms={value}")
    show(lab.sshd, "-T", "-f", "/dev/null", "-h", KEYS / "host")
    for name in ("GSSAPIAuthentication", "GSSAPIKeyExchange", "GSSAPICleanupCredentials", "GSSAPIStrictAcceptorCheck", "GSSAPIStoreCredentialsOnRekey",
                 "KerberosAuthentication", "KerberosOrLocalPasswd", "KerberosTicketCleanup", "KerberosGetAFSToken", "GSSAPIKexAlgorithms"):
        for value in ("yes", "no", "maybe", ""):
            show(lab.sshd, "-T", "-f", "/dev/null", "-h", KEYS / "host", "-o", f"{name} {value}")


def main():
    if len(sys.argv) < 3 or os.geteuid() != 0 or not Path("/.dockerenv").exists():
        sys.exit(__doc__)
    sys.stdout.reconfigure(line_buffering=True)
    wanted = sys.argv[3:]
    usual = Path("/etc/pam.d/sshd").read_text()
    lab = Realm(sys.argv[1], sys.argv[2])
    lab.usual = usual
    try:
        for step in SCENES:
            if not wanted or step.__name__ in wanted:
                print(f"\n==== {step.__name__}")
                step(lab)
    finally:
        lab.rules(usual)
        lab.end()


if __name__ == "__main__":
    main()
