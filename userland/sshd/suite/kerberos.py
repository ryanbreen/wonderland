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
import signal
import socket
import subprocess
import sys
import threading
import time
from pathlib import Path

import logins
from logins import HOME, KEYS, PORT, Lab, children, clean, lives, sh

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
[logging]
    kdc = FILE:/tmp/logins/kdc.log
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
    for line in ("GSSAPIAuthentication yes", "GSSAPIKeyExchange yes", "KerberosAuthentication yes"):
        lab.serve("GSSAPIKeyExchange yes", last=("Match User una", line))
        lab.log_in("una", options=KEX)
        lab.log_in("ben", options=KEX)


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
             "RULE:[1:$1$1](benben)s/ben/una/", "RULE:[1:$1]", "RULE:[1:$1](n)", "DEFAULT", "DB:x", "nothing", "RULE:[1:una]",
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
    look = "for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14; do klist -s && klist | grep krbtgt; sleep 1; done"
    for lines in ([], ["GSSAPIStoreCredentialsOnRekey yes"]):
        lab.serve(*ON, *lines)
        for more in ([], ["GSSAPIRenewalForcesRekey=yes"]):
            lab.ticket("una", "-l", "1h")
            options = [*KEX, "GSSAPIDelegateCredentials=yes", "ServerAliveInterval=1", *more]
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
            KEYTAB.chmod(0o600)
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


def answers(port, answer):
    """Give each message that comes to this port over UDP to `answer`, and what that returns back."""
    own = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    own.bind(("127.0.0.1", port))

    def one(message, client):
        reply = answer(message)
        if reply:
            own.sendto(reply, client)

    def all_of_them():
        while True:
            try:
                threading.Thread(target=one, args=own.recvfrom(1 << 16), daemon=True).start()
            except OSError:
                return
    threading.Thread(target=all_of_them, daemon=True).start()
    return own


def name_server(message):
    """What a false name server says: web.krb.test and other.krb.test are other names of the server, and so is that of
    its address. far.krb.test leads to lb.krb.test, whose address is called like the server, in capitals."""
    def packed(name):
        return b"".join(bytes([len(part)]) + part.encode() for part in name.split(".")) + b"\0"
    end = message.index(b"\0", 12) + 1
    name, kind = message[12:end].lower(), int.from_bytes(message[end:end + 2], "big")
    records = []
    hosts = {packed(own): to for own, to in ((HOST, (HOST, 1)), ("web.krb.test", (HOST, 1)), ("other.krb.test", (HOST, 1)),
                                             ("lb.krb.test", ("lb.krb.test", 4)), ("far.krb.test", ("lb.krb.test", 4)))}
    if name == packed("1.0.0.127.in-addr.arpa") and kind == 12:
        records = [(name, 12, packed(HOST))]
    elif name == packed("4.0.0.127.in-addr.arpa") and kind == 12:
        records = [(name, 12, packed("Server.KRB.Test"))]
    elif name in hosts:
        records = [(name, 5, packed(hosts[name][0]))] if name != packed(hosts[name][0]) else []
        records += [(packed(hosts[name][0]), 1, bytes([127, 0, 0, hosts[name][1]]))] if kind == 1 else []
    body = b"".join(own + bytes([0, kind, 0, 1, 0, 0, 0, 9]) + len(data).to_bytes(2, "big") + data for own, kind, data in records)
    status = 0x8180 if name in hosts or records else 0x8183
    return message[:2] + status.to_bytes(2, "big") + bytes([0, 1, 0, len(records), 0, 0, 0, 0]) + message[12:end + 4] + body


@scene
def resolver(lab):
    """A name server that has the name of another host for the one that the user gave, and for its address."""
    files = [(Path(path), Path(path).read_text()) for path in ("/etc/hosts", "/etc/resolv.conf")]
    known = (HOME / "known").read_text()
    server = answers(53, name_server)
    try:
        Path("/etc/hosts").write_text("127.0.0.9 elsewhere\n")
        Path("/etc/resolv.conf").write_text("nameserver 127.0.0.1\noptions timeout:1 attempts:1\n")
        key = known.splitlines()[0].split(" ", 1)[1]
        for extra in ("dns_canonicalize_hostname = true\n    rdns = true", "dns_canonicalize_hostname = true\n    rdns = false",
                      "dns_canonicalize_hostname = false"):
            Path("/etc/krb5.conf").write_text(CONF.replace("    rdns = false\n", "").replace("EXTRA", f"    {extra}"))
            lab.serve(*ON, "GSSAPIStrictAcceptorCheck no")
            print("  krb5.conf:", " ".join(extra.split()))
            for name, line in (("a known key", f"[web.krb.test]:{PORT} {key}\n"), ("no known key", "")):
                (HOME / "known").write_text(line)
                print(" ", name)
                for more in ((), ("GSSAPITrustDns=yes",), (f"GSSAPIServerIdentity={HOST}",)):
                    for options in (("GSSAPIAuthentication=yes",), KEX):
                        lab.ticket("una")
                        lab.log_in("una", options=[*options, *more, "StrictHostKeyChecking=yes"], host="web.krb.test")
    finally:
        server.close()
        for path, text in files:
            path.write_text(text)
        (HOME / "known").write_text(known)
        lab.conf()


@scene
def origins(lab):
    """For each way in which the name of the server can come: which tickets the KDC is asked for, whether one stands
    for the key of the host, and whether the server gets one to use."""
    files = [(Path(path), Path(path).read_text()) for path in ("/etc/hosts", "/etc/resolv.conf")]
    known, wire = (HOME / "known").read_text(), HOME / "kdc.log"
    key = known.splitlines()[0].split(" ", 1)[1]
    server = answers(53, name_server)
    whole = ("CanonicalizeHostname=yes", "CanonicalDomains=krb.test")
    cname = (*whole, "CanonicalizePermittedCNAMEs=web.krb.test:server.krb.test")
    cases = [
        ("the name of the ticket", HOST, (), ""),
        ("a CNAME", "web.krb.test", (), ""),
        ("a CNAME, rdns = false", "web.krb.test", (), "", "rdns = false"),
        ("a CNAME, dns_canonicalize_hostname = fallback", "web.krb.test", (), "", "dns_canonicalize_hostname = fallback"),
        ("a CNAME, dns_canonicalize_hostname = false", "web.krb.test", (), "", "dns_canonicalize_hostname = false"),
        ("a CNAME with a ticket of its own", "other.krb.test", (), ""),
        ("a CNAME of a host whose address has another name", "far.krb.test", (), ""),
        ("a CNAME of a host whose address has another name, GSSAPITrustDns", "far.krb.test", ("GSSAPITrustDns=yes",), ""),
        ("a name whose address has another name", "lb.krb.test", (), ""),
        ("a short name that is a CNAME, search", "web", (), "search krb.test"),
        ("HostName with a CNAME", "box", ("HostName=web.krb.test",), ""),
        ("an alias of /etc/hosts", "table.krb.test", (), ""),
        ("a CNAME, GSSAPITrustDns", "web.krb.test", ("GSSAPITrustDns=yes",), ""),
        ("a CNAME, GSSAPIServerIdentity", "web.krb.test", (f"GSSAPIServerIdentity={HOST}",), ""),
        ("a CNAME, CanonicalizeHostname alone", "web.krb.test", ("CanonicalizeHostname=yes",), ""),
        ("a permitted CNAME", "web.krb.test", cname, ""),
        ("a short name, permitted CNAME", "web", cname, ""),
        ("a short name, CanonicalDomains", "server", whole, ""),
        ("a short name, search", "server", (), "search krb.test"),
        ("a short name, two of search", "server", (), "search a.test krb.test"),
        ("a short name, qualify_shortname", "server", (), "search krb.test", "qualify_shortname = krb.test"),
        ("a short name, search .", "server", ("HostName=server",), "search ."),
        ("HostName", "box", (f"HostName={HOST}",), ""),
        ("HostName with an address", "box", ("HostName=127.0.0.1",), ""),
        ("HostName with an address, rdns = false", "box", ("HostName=127.0.0.1",), "", "rdns = false"),
        ("HostName with an address, GSSAPITrustDns", "box", ("HostName=127.0.0.1", "GSSAPITrustDns=yes"), ""),
        ("HostName with an address, HostKeyAlias", "box", ("HostName=127.0.0.1", f"HostKeyAlias={HOST}"), ""),
        ("HostName with an address, HostKeyAlias for people", "box", ("HostName=127.0.0.1", "HostKeyAlias=our-box"), ""),
        ("HostName, HostKeyAlias", "box", ("HostName=web.krb.test", f"HostKeyAlias={HOST}"), ""),
        ("an address", "127.0.0.1", (), ""),
        ("an address with a name in capitals", "127.0.0.4", (), ""),
        ("an address with a name in capitals, GSSAPITrustDns", "127.0.0.4", ("GSSAPITrustDns=yes",), ""),
        ("an address with a short name, search", "127.0.0.5", (), "search krb.test"),
        ("an address with a short name, search, GSSAPITrustDns", "127.0.0.5", ("GSSAPITrustDns=yes",), "search krb.test"),
        ("an address that has no name", "127.0.0.3", (), ""),
    ]
    trust = [
        ("a key that is known", ("StrictHostKeyChecking=yes",), True),
        ("no key, yes", ("StrictHostKeyChecking=yes",), False),
        ("no key, ask", ("StrictHostKeyChecking=ask",), False),
        ("no key, accept-new", ("StrictHostKeyChecking=accept-new",), False),
        ("no key, no", ("StrictHostKeyChecking=no",), False),
        ("a wrong key, no", ("StrictHostKeyChecking=no",), None),
    ]

    def one(what, host, options, is_known=True, way="AUTH"):
        name = HOME / "known.now"
        line = {True: f"* {key}\n", False: "", None: f"* {(KEYS / 'one.pub').read_text()}"}[is_known]
        name.write_text(line)
        lab.ticket("una")
        begin = len(wire.read_text())
        command = [lab.ssh, "-v", "-F", "none", "-p", str(PORT), "-l", "una", "-K", "-o", f"UserKnownHostsFile={name}",
                   "-o", "GlobalKnownHostsFile=none", "-o", "PreferredAuthentications=gssapi-keyex,gssapi-with-mic", "-o", "NumberOfPasswordPrompts=0"]
        for option in (*(("GSSAPIKeyExchange=yes",) if way == "KEX" else ()), *options):
            command += ["-o", option]
        env = {"PATH": os.environ["PATH"], "HOME": "/root", "KRB5CCNAME": f"FILE:{CACHE}", "SSH_ASKPASS": str(HOME / "yes"), "SSH_ASKPASS_REQUIRE": "force"}
        done = subprocess.run([*command, host, "test -n \"$KRB5CCNAME\" && echo gift"], env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=60)
        said = done.stderr.decode(errors="replace")
        time.sleep(0.05)
        asked = re.findall(r"TGS_REQ.* for (\S+?)(?:@KRB.TEST)?(?:, .*)?$", wire.read_text()[begin:], re.M)
        asked = [name for at, name in enumerate(asked) if name not in asked[:at] and not name.startswith("krbtgt")]
        by_ticket = "kex: algorithm: gss" in said
        print(f"  {what} | {way} | {'in' if 'Authenticated to' in said else 'out'} |", "the ticket" if by_ticket else "known_hosts", "|", *asked or ["nothing"],
              "|", "delegated" if b"gift" in done.stdout else "-")

    (HOME / "yes").write_text("#!/bin/sh\necho yes\n")
    (HOME / "yes").chmod(0o755)
    try:
        Path("/etc/hosts").write_text("127.0.0.9 elsewhere\n")
        lab.serve(*ON, "GSSAPIStrictAcceptorCheck no", *(f"ListenAddress 127.0.0.{at}" for at in (3, 4, 5)))
        for what, host, options, search, *extra in cases:
            line = {"table.krb.test": f"127.0.0.3 {HOST} table.krb.test\n", "127.0.0.5": "127.0.0.5 Server\n"}.get(host, "")
            Path("/etc/hosts").write_text(f"127.0.0.9 elsewhere\n{line}")
            Path("/etc/resolv.conf").write_text(f"nameserver 127.0.0.1\n{search}\noptions timeout:1 attempts:1\n")
            Path("/etc/krb5.conf").write_text(CONF.replace("    rdns = false\n", "").replace("EXTRA", "".join(f"    {line}" for line in extra)))
            for way in ("AUTH", "KEX"):
                one(what, host, ("StrictHostKeyChecking=yes", *options), way=way)
        Path("/etc/hosts").write_text("127.0.0.9 elsewhere\n")
        Path("/etc/resolv.conf").write_text("nameserver 127.0.0.1\nsearch krb.test\noptions timeout:1 attempts:1\n")
        for host in (HOST, "server", "web.krb.test"):
            for what, options, is_known in trust:
                for way in ("AUTH", "KEX"):
                    one(f"{host}, {what}", host, options, is_known, way)
    finally:
        server.close()
        for path, before in files:
            path.write_text(before)
        lab.conf()


@scene
def closed(lab):
    """While /etc/nologin is there: what a client hears of a password, and after how long."""
    night = Path("/etc/nologin")
    rules = Path("/etc/pam.d/sshd").read_text()
    night.write_text("Closed for the night.\n")
    try:
        for lines in (["KerberosAuthentication yes"], ["KerberosAuthentication yes", "KerberosOrLocalPasswd no"], []):
            for pam in (False, True):
                lab.serve(*lines, "PermitRootLogin yes", "DenyUsers ben", pam=pam)
                for method in ("password", "keyboard-interactive"):
                    for user, password in (("una", "una-krb"), ("una", "una-pw"), ("una", "x"), ("ben", "ben-pw"), ("nobody-here", "x"),
                                           ("root", "root-pw"), ("root", "root-krb"), ("root", "x")):
                        lab.run(user, answers=[password], method=method, options=["NumberOfPasswordPrompts=1"])
                        print(f"  {password} after {lab.took:.1f} s")
        lab.rules("".join(line for line in rules.splitlines(True) if "pam_nologin" not in line))
        lab.serve("PermitRootLogin yes", pam=True)
        print("  without pam_nologin")
        for user, password in (("una", "una-pw"), ("una", "x"), ("root", "root-pw")):
            lab.run(user, answers=[password], method="password", options=["NumberOfPasswordPrompts=1"])
        for user in ("una", "root"):
            lab.run(user, keys=["one"])
    finally:
        lab.rules(rules)
        night.unlink()


@scene
def slow(lab):
    """A KDC that takes longer than the wait after a wrong password: how long a refusal takes in all."""
    def late(message):
        time.sleep(0.7)
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as ask:
            ask.connect(("127.0.0.1", 88))
            ask.send(message)
            return ask.recv(1 << 16)
    # The KDC sends the others a ticket without a proof that they know the password.
    for user in ("ben", "root", "stranger"):
        lab.admin(f"modprinc +requires_preauth {user}")
    server = answers(8888, late)
    defs = Path("/etc/login.defs")
    usual = defs.read_text()
    # Two questions take longer than this wait, and three longer than two of them.
    defs.write_text(f"{usual}\nFAIL_DELAY 1\n")
    Path("/etc/krb5.conf").write_text(CONF.replace("EXTRA", "").replace("kdc = 127.0.0.1\n", "kdc = 127.0.0.1:8888\n"))
    for lines in ([], ["KerberosOrLocalPasswd no"]):
        for pam in (False, True):
            lab.serve("KerberosAuthentication yes", "PermitRootLogin prohibit-password", "DenyUsers ben", *lines, pam=pam)
            for user, password in (("una", "x"), ("ben", "ben-krb"), ("ben", "x"), ("root", "root-krb"), ("root", "x"), ("shut", "shut-krb"),
                                   ("shut", "x"), ("stranger", "stranger-krb"), ("stranger", "x"), ("nobody-here", "x")):
                sys.stdout, out = open(os.devnull, "w"), sys.stdout
                status = lab.run(user, answers=[password], method="password", options=["NumberOfPasswordPrompts=1"])
                sys.stdout = out
                print(f"  {user} {password}: {status} after {lab.took:.1f} s")
    server.close()
    defs.write_text(usual)
    lab.conf()


@scene
def ends(lab):
    """What a connection leaves of the tickets that it got, however it ends."""
    renew = "cp ${KRB5CCNAME#FILE:} /tmp/new && cat /tmp/new > ${KRB5CCNAME#FILE:} && rm /tmp/new"
    other = "cp ${KRB5CCNAME#FILE:} /tmp/new && mv /tmp/new ${KRB5CCNAME#FILE:}"
    for pam in (False, True):
        lab.serve(*ON, pam=pam)
        lab.ticket("una")
        for change in (renew, other):
            lab.log_in("una", change, flags=("-K",))
            lab.caches()
            for left in Path("/tmp").glob("krb5cc_[1-9]*_*"):
                left.unlink()
        for number in ("SIGHUP", "SIGINT", "SIGQUIT", "SIGTERM", "SIGUSR1", "SIGALRM", "SIGABRT", "SIGSEGV", "SIGKILL"):
            command = [lab.ssh, "-F", "none", "-p", str(PORT), "-l", "una", "-K", "-o", "GSSAPIAuthentication=yes", "-o", "BatchMode=yes",
                       "-o", f"UserKnownHostsFile={HOME}/known", HOST, f"{renew}; echo in; exec sleep 20"]
            env = {"PATH": os.environ["PATH"], "HOME": "/root", "KRB5CCNAME": f"FILE:{CACHE}"}
            with subprocess.Popen(command, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as client:
                client.stdout.readline()
                below = children(lab.server.pid)
                os.kill(below[0], getattr(signal, number))
                print(" ", number)
                time.sleep(0.6)
                lab.caches()
                client.kill()
            for pid in below:
                if lives(pid):
                    os.kill(pid, signal.SIGKILL)
            for left in Path("/tmp").glob("krb5cc*"):
                left.unlink()


@scene
def keys(lab):
    """A keytab with old names of the host and with other services, for passwords and for tickets."""
    kept = KEYTAB.read_bytes()
    for name in ("host/gone.krb.test", "host", "HTTP/server.krb.test"):
        lab.admin(f"addprinc -randkey {name}")
    lab.ticket("una")
    for names in ((f"host/{HOST}", "HTTP/server.krb.test", "host", "host/gone.krb.test"), ("host/gone.krb.test", f"host/{HOST}"), ("HTTP/server.krb.test",)):
        KEYTAB.unlink()
        for name in names:
            lab.admin(f"ktadd -norandkey -k {KEYTAB} {name}")
        if "host/gone.krb.test" in names:
            lab.admin("delprinc -force host/gone.krb.test")
        print("  keytab:", *names)
        for line in ("no", "yes"):
            lab.serve(*ON, "KerberosAuthentication yes", "KerberosOrLocalPasswd no", f"GSSAPIStrictAcceptorCheck {line}")
            lab.log_in("una")
            lab.run("una", answers=["una-krb"], method="password", options=["NumberOfPasswordPrompts=1"])
            lab.said(*LOG)
        lab.admin("addprinc -randkey host/gone.krb.test")
    KEYTAB.write_bytes(kept)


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
