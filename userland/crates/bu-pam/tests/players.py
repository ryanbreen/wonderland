"""Two players of the same list of calls: Debian's libpam through ctypes, and ours through
the example program pamtry, whose head has the steps. For a container with libpam alone."""
import ctypes as C, os, re, signal, socket, subprocess, threading
CALLS = dict(a="pam_authenticate", c="pam_setcred", d="pam_setcred", m="pam_acct_mgmt", k="pam_chauthtok",
             o="pam_open_session", x="pam_close_session")
ITEMS = dict(user=2, tty=3, rhost=4, ruser=8, prompt=9, type=13)
FLAGS = dict(silent=0x8000, nonull=1, expired=0x20)


def plain(text):
    return re.sub(rb"\\x([0-9a-f]{2})", lambda m: bytes([int(m[1], 16)]), text.encode())


def shown(text):
    """As escape_ascii of Rust."""
    named = {9: "\\t", 10: "\\n", 13: "\\r", 34: '\\"', 39: "\\'", 92: "\\\\"}
    return "".join(named.get(b) or (chr(b) if 32 <= b < 127 else f"\\x{b:02x}") for b in text)


class Log:
    """Stands in for syslogd, and keeps the lines."""
    def __init__(self):
        if os.path.lexists("/dev/log"):
            os.unlink("/dev/log")
        self.socket = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
        self.socket.bind("/dev/log")
        os.chmod("/dev/log", 0o666)
        self.lines = []
        threading.Thread(target=self.read, daemon=True).start()
    def read(self):
        while True:
            _, rest = self.socket.recv(65536).split(b">", 1)
            self.lines.append(rest[16:].rstrip(b"\n\0").decode("utf-8", "replace"))
    def take(self):
        import time
        time.sleep(0.02)
        found, self.lines = self.lines, []
        return found


class Ours:
    def __init__(self, program):
        self.program = program
    def play(self, steps, **more):
        text = "".join(step + "\n" for step in steps)
        done = subprocess.run([self.program], input=text.encode(), stdout=subprocess.PIPE, timeout=60, **more)
        return done.stdout.decode("utf-8", "replace").splitlines() + ([f"status {done.returncode}"] if done.returncode else [])


class Debians:
    """Each list is played in a child, which a session or a crash of libpam then ends."""
    def play(self, steps, **more):
        out, end = os.pipe()
        pid = os.fork()
        if pid == 0:
            os.close(out)
            signal.alarm(20)
            try:
                if more.get("preexec_fn"):
                    more["preexec_fn"]()
                self.steps(steps, os.fdopen(end, "w", buffering=1, errors="surrogateescape"))
            finally:
                os._exit(0)
        os.close(end)
        with os.fdopen(out, errors="surrogateescape") as file:
            lines = file.read().splitlines()
        _, status = os.waitpid(pid, 0)
        return lines + ([f"status {status}"] if status else [])

    def steps(self, steps, out):
        lib, libc = C.CDLL("libpam.so.0"), C.CDLL(None)
        class Msg(C.Structure): _fields_ = [("style", C.c_int), ("text", C.c_char_p)]
        class Resp(C.Structure): _fields_ = [("resp", C.c_void_p), ("code", C.c_int)]
        CONV = C.CFUNCTYPE(C.c_int, C.c_int, C.POINTER(C.POINTER(Msg)), C.POINTER(C.POINTER(Resp)), C.c_void_p)
        class Conv(C.Structure): _fields_ = [("conv", CONV), ("data", C.c_void_p)]
        DELAY = C.CFUNCTYPE(None, C.c_int, C.c_uint, C.c_void_p)
        libc.calloc.restype = libc.strdup.restype = C.c_void_p
        libc.strdup.argtypes = [C.c_char_p]
        lib.pam_getenvlist.restype = C.POINTER(C.c_char_p)
        said, answers = [], []
        def conv(n, msgs, resp, _):
            made = libc.calloc(n, C.sizeof(Resp))
            each = C.cast(made, C.POINTER(Resp))
            for i in range(n):
                msg = msgs[i].contents
                said.append(f" {msg.style}<{shown(msg.text or b'')}>")
                if msg.style in (1, 2):
                    if not answers:
                        return 19
                    each[i].resp = libc.strdup(answers.pop(0))
            resp[0] = each
            return 0
        kept = CONV(conv)
        talk = Conv(kept, None)
        def wait(code, us, _):
            if code and us:
                said.append(f" wait<{us / 1e6:.0f}>")
        delay = DELAY(wait)
        calls = os.memfd_create("calls")
        libc.setenv(b"ANSWER_FD", str(calls).encode(), 1)
        pam = None
        def put(text):
            out.write(text + "\n")
            out.flush()
        for step in steps:
            what, _, rest = step.partition(" ")
            words = rest.split(" ")
            if what == "start":
                pam, name = C.c_void_p(), rest.partition(" ")
                said.clear(), answers.clear()
                code = lib.pam_start(name[0].encode(), plain(name[2]) if name[1] else None, C.byref(talk), C.byref(pam))
                if code:
                    pam = None
                else:
                    lib.pam_set_item(pam, 10, delay)
                put(str(code))
            elif what == "answer":
                answers.append(plain(rest))
            elif what == "state":
                put(state())
            elif pam is None:
                if what != "set":
                    put("-")
            elif what == "set":
                lib.pam_set_item(pam, ITEMS[words[0]], plain(rest.partition(" ")[2]) if len(words) > 1 else None)
            elif what == "env":
                found, each = [], lib.pam_getenvlist(pam)
                while each[len(found)]:
                    found.append(shown(each[len(found)]))
                put(" ".join(sorted(found)))
            elif what == "user":
                name = C.c_char_p()
                lib.pam_get_item(pam, 2, C.byref(name))
                put("None" if name.value is None else f'Some("{shown(name.value)}")')
            elif what == "call":
                flags = sum(FLAGS[word] for word in words[1:]) + dict(c=2, d=4).get(words[0], 0)
                os.ftruncate(calls, 0), os.lseek(calls, 0, 0)
                code = getattr(lib, CALLS[words[0]])(pam, flags)
                os.lseek(calls, 0, 0)
                put(f"{words[0]}={code} [{os.read(calls, 1 << 20).decode('utf-8', 'surrogateescape').strip()}]{''.join(said)}")
                said.clear()


def state():
    import resource
    mask = os.umask(0)
    os.umask(mask)
    files = ", ".join(str(n % 2**64) for n in resource.getrlimit(resource.RLIMIT_NOFILE))
    try:
        uid = open("/proc/self/loginuid").read().strip()
    except OSError:
        uid = ""
    groups = ", ".join(str(g) for g in sorted(set(os.getgroups())))
    return f"umask {mask:o} groups [{groups}] files [{files}] loginuid {uid}"
