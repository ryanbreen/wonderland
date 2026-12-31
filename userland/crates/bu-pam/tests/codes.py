"""The modules for one-time codes against those of Debian: pam_google_authenticator and pam_oath.
Both play the same calls from the same files, with codes of the time of the run. The answers, what
the user is shown, and the files that are left have to be the same, times apart. Runs as root in a
container of Debian with python3, libpam-google-authenticator, libpam-oath, oathtool, and zbar-tools:

    python3 codes.py PAMTRY [GOOGLE-AUTHENTICATOR] [PART OF A NAME]...

With the program google-authenticator, the file of each side has to let somebody in by the module of
the other one. With --show it prints what Debian's say."""
import base64, datetime, hashlib, hmac, os, re, struct, subprocess, sys, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import modules as M
from players import Debians, Log, Ours

os.environ["TZ"] = "UTC"
SECRET, HEX = "JBSWY3DPEHPK3PXPJBSWY3DPEH", "3132333435363738393031323334353637383930"


def letters(text):
    return base64.b32decode(text + "=" * (-len(text) % 8))


def code(key, count, digits=6, hash="sha1"):
    d = hmac.new(key, struct.pack(">Q", count), hash).digest()
    at = d[-1] & 15
    return str((struct.unpack(">I", d[at:at + 4])[0] & 0x7fffffff) % 10 ** digits).zfill(digits)


def filled(text, now, key):
    """{c1}, {d1}, {e1}: the code of a count, with 6, 7, or 8 digits. {t+1}, {u}, {m}, {x}: that of a
    step of 30 seconds, with 8 digits, of a minute, and by SHA-256. {s}, {n}, {l}: a step, a second,
    and a time in words."""
    def one(m):
        n = int(m[2] or 0)
        return {"c": lambda: code(key, n), "d": lambda: code(key, n, 7), "e": lambda: code(key, n, 8), "t": lambda: code(key, now // 30 + n), "u": lambda: code(key, now // 30 + n, 8),
                "m": lambda: code(key, now // 60 + n), "x": lambda: code(key, now // 30 + n, 6, "sha256"), "s": lambda: str(now // 30 + n), "n": lambda: str(now + n),
                "l": lambda: time.strftime("%Y-%m-%dT%H:%M:%SL", time.gmtime(now + n))}[m[1]]()
    return re.sub(r"\{([cdetumxsnl])([+-]?\d*)\}", one, text)


def without_times(line, now):
    def number(m):
        for name, base, far in (("now", now, 9999), ("step", now // 30, 4999)):
            far_from = int(m[0]) - base
            if abs(far_from) < far:
                return f"<{name}{0 if name == 'now' and abs(far_from) < 4 else far_from:+d}>"
        return m[0]
    def words(m):
        far = int(datetime.datetime.fromisoformat(m[1] + "+00:00").timestamp()) - now
        return f"<now{0 if abs(far) < 4 else far:+d}>L"
    line = re.sub(r"(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)L", words, line)
    line = re.sub(r"wait<[^>]*>", "wait", line)
    return re.sub(r"(?<![\d.])\d{8,10}(?!\d)", number, line)


CASES = []


def case(name, text, answers=(), args="", *, user="ann", mode="600", own="", rules="auth required {}", steps=None, before="", again=1, module, key, file, look):
    rules = rules.format(module + (f" {args}" if args else ""))
    own = own or ("ann:ann" if module.startswith("pam_g") else "root:root")
    set_up = (f"chown {own} {file}; chmod {mode} {file};" if text is not None else "") + before
    steps = steps or "".join(f"answer {one};" for one in answers) + "call a;" * again
    CASES.append(dict(name=name, text=text, key=key, file=file, one=dict(name=name, rules=rules, steps=steps, user=user, files={}, look=look, uid=0, log=False, before=set_up, env={"TZ": "UTC"})))


# pam_google_authenticator
G, F = "pam_google_authenticator.so", "/home/ann/.google_authenticator"
def ga(name, text, answers=(), args="", **more):
    case(f"ga {name}", text, answers, args, module=G, key=letters(SECRET), file=F, look=["/home/ann"], **more)
def with_lines(*options):
    return "\n".join([SECRET, *(f'" {option}' for option in options), ""])
T, H = with_lines("TOTP_AUTH"), with_lines("HOTP_COUNTER 1")
R = with_lines("DISALLOW_REUSE", "TOTP_AUTH")
FULL = with_lines("RATE_LIMIT 3 30", "WINDOW_SIZE 17", "DISALLOW_REUSE", "TOTP_AUTH") + "12345678\n87654321\n"

ga("no file", None, ["123456"]), ga("no file, nullok", None, ["123456"], "nullok"), ga("no file, nullok and permit", None, [], "nullok", rules="auth required {}\nauth required pam_permit.so")
for user, args in (("nobody-here", ""), ("nobody-here", "nullok")):
    ga(f"unknown user {args}", None, ["123456"], args, user=user)
for step in range(-3, 4):
    ga(f"time {step:+d}", R, ["{t%+d}" % step])
ga("neither kind", SECRET + "\n", ["{t}"]), ga("no newline", SECRET, ["{t}"]), ga("empty file", "", ["{t}"]), ga("no answer", R)
for answer in ("", " {t}", "12345", "1234567", "abcdef", "{t}x", "99999999"):
    ga(f"answer {answer!r}", R, [answer])
for name, answers in {"a code": ["{t}"], "a spare one": ["12345678"], "another spare one": ["87654321"], "wrong": ["99999999"], "four": ["{t}", "{t+1}", "{t+2}", "{t+3}"], "twice": ["{t}", "{t}"], "older": ["{t}", "{t-1}"],
                      "a spare one twice": ["12345678", "12345678"], "far away": ["{t+20}", "{t+21}", "{t+22}"], "no": ["", "", "", ""]}.items():
    ga(f"full, {name}", FULL, answers, again=len(answers))
for count in range(6):
    ga(f"count {count}", H, ["{c%d}" % count])
for args in ("", "no_increment_hotp"):
    ga(f"count wrong {args}", H, ["000000"], args), ga(f"count 3 {args}", H, ["{c3}"], args), ga(f"count wrong spare one {args}", H, ["99999999"], args)
ga("count twice", H, ["{c1}", "{c1}"], again=2), ga("count, a spare one", H + "12345678\n", ["12345678"])
for window, count in ((1, 1), (1, 2), (17, 17), (17, 18), (0, 1), (101, 1)):
    ga(f"count, window {window}, {count}", with_lines("HOTP_COUNTER 1", f"WINDOW_SIZE {window}"), ["{c%d}" % count])
for value in ("0", "", "x", "7", "7 ", "9999999999", "-1"):
    for count in (0, 1, 7):
        ga(f"count from {value!r}, {count}", with_lines(f"HOTP_COUNTER {value}"), ["{c%d}" % count])
for answer in ("{t}", "{c1}", "", "12", "abc"):
    ga(f"count and time, {answer}", with_lines("HOTP_COUNTER 1", "TOTP_AUTH"), [answer])
for window in ("1", "2", "3", "4", "5", "17", "100", "101", "0", "x", "-1", ""):
    for step in (-9, -8, -3, -2, -1, 0, 1, 2, 3, 8, 9) if window == "17" else range(-3, 4):
        ga(f"window {window} {step:+d}", with_lines(f"WINDOW_SIZE {window}", "DISALLOW_REUSE", "TOTP_AUTH"), ["{t%+d}" % step], "noskewadj")
for mode in ("600", "400", "640", "604", "700", "000", "200", "4600", "1600"):
    ga(f"mode {mode}", R, ["{t}"], mode=mode)
for args, mode in (("0640", "640"), ("0640", "600"), ("x", "600"), ("640", "640"), ("0400", "600"), ("0640", "644"), ("", "600")):
    ga(f"allowed_perm={args} with {mode}", R, ["{t}"], f"allowed_perm={args}", mode=mode)
ga("others may read", R, ["{t}"], "allowed_perm=0644", mode="644")
for own in ("root:root", "bob:bob", "ann:root", "ann:dev"):
    for args in ("", "no_strict_owner", "nullok"):
        ga(f"owner {own} {args}", R, ["{t}"], args, own=own)
ga("a link", R, ["{t}"], before=f"mv {F} {F}2; ln -s {F}2 {F}"), ga("a folder", None, ["{t}"], before=f"mkdir {F}; chown ann {F}"), ga("a loop", None, ["{t}"], "nullok", before=f"ln -s {F} {F}")
for args in ("", "nullok"):
    ga(f"home closed {args}", R, ["{t}"], args, before="chown root /home/ann; chmod 700 /home/ann")
for args in ("", "allow_readonly"):
    ga(f"home read only {args}", R, ["{t}"], args, before="chown root /home/ann; chmod 755 /home/ann")
ga("a file is beside it", R, ["{t}"], before=f"touch {F}~; chown ann {F}~")
ga("long", R + "# x\n" * 2000, ["{t}"]), ga("a long line", R + '" X_Y ' + "a" * 65000 + "\n", ["{t}"]), ga("a zero byte", R + "\0\n", ["{t}"])
for far in (5, 700, 1498, 1499, 1500, 1501, -1498, -1499, -1500, -1501, 3000):
    ga(f"clock {far:+d}", R, ["{t%+d}" % far])
ga("clock, not adjusted", R, ["{t+5}"], "noskewadj")
for name, answers in {"three and more": [5, 6, 7, 5, 0], "a gap": [5, 7, 8], "the same": [5, 5, 5], "backwards": [7, 6, 5], "two different": [5, 9, 10, 11]}.items():
    ga(f"clock, {name}", R, ["{t%+d}" % one for one in answers], again=len(answers))
NEAR = ("{s-1}+5", "{s-1}+5 {s}+5", "{s-2}+5 {s-1}+5", "{s-2}+4 {s-1}+5", "{s-2}+5 {s-1}+4", "{s-2}+7 {s-1}+6", "{s-2}+3 {s-1}+4", "{s-2}+6 {s-1}+4", "{s-3}+5 {s-2}+5", "{s-3}+5 {s-1}+5", "{s-4}+5 {s-3}+5", "{s-2}+6 {s-1}+6", "{s-40}+5 {s-39}+5",
        "{s-4}+5 {s-2}+5", "{s-5}+5 {s-2}+5", "x", "{s-2}-5 {s-1}-5", "{s-9}+1 {s-2}+5 {s-1}+5", "{s-2}+5  {s-1}+5", "{s-2}+5 {s-1}+5 ", "{s-2}+5 {s-1}5")
for old in NEAR:
    ga(f"clock with {old!r}", with_lines(f"RESETTING_TIME_SKEW {old}", "DISALLOW_REUSE", "TOTP_AUTH"), ["{t+5}"])
for answer in ("000000", "{t}"):
    ga(f"clock and then {answer}", with_lines("RESETTING_TIME_SKEW {s-1}+5", "DISALLOW_REUSE", "TOTP_AUTH"), [answer])
for skew in ("5", "+5", "-5", "x", "", "5x"):
    for step in (-5, 0, 5):
        ga(f"skew {skew} {step}", with_lines(f"TIME_SKEW {skew}", "DISALLOW_REUSE", "TOTP_AUTH"), ["{t%+d}" % step])
ga("clock with a skew", with_lines("TIME_SKEW 5", "RESETTING_TIME_SKEW {s-2}-9 {s-1}-9", "DISALLOW_REUSE", "TOTP_AUTH"), ["{t-9}"])
for limit in ("1 30", "1 30 {n-28}", "1 30 {n-30}", "1 30 {n-32}", "3 30 {n-10} {n-40} {n-5}", "3 30 {n-10} {n-9} {n-5}", "3 30 {n-10} {n-9} {n-5} {n-4} {n-3}", "2 30 {n+100}", "2 30 {n+100} {n+100}", "0 30", "101 30", "100 30",
              "3 0", "3 3601", "3 3600", "3", "", "x 30", "3 x", "3 30 x", "3  30", "3 30 {n-5} "):
    ga(f"limit {limit!r}", with_lines(f"RATE_LIMIT {limit}", "DISALLOW_REUSE", "TOTP_AUTH"), ["{t}"])
ga("limit, wrong code", with_lines("RATE_LIMIT 1 30 {n-20}", "TOTP_AUTH"), ["000000"]), ga("limit, a spare one", with_lines("RATE_LIMIT 1 30 {n-2}", "TOTP_AUTH") + "12345678\n", ["12345678"])
for used in ("{s-1}", "{s-9} {s-1}", "{s-20}", "{s-3} {s-2} {s-1}", "x", "{s-1} x", "{s+3}", "{s+30}", "{s+1} {s+2}", "{s}", "{s} {s+1}"):
    ga(f"used {used}", with_lines(f"DISALLOW_REUSE {used}", "TOTP_AUTH"), ["{t}"])
HOST = "set rhost 10.0.0.1;"
ga("grace", R, [], "grace_period=100", steps=HOST + "answer {t};answer 000000;call a;call a"), ga("grace without a host", R, [], "grace_period=100", steps="answer {t};answer 000000;call a;call a")
ga("grace, another host", R, [], "grace_period=100", steps=HOST + "answer {t};answer {t+1};answer 0;call a;set rhost 10.0.0.2;call a;set rhost 10.0.0.1;call a")
for time_ in ("{n-50}", "{n-150}", "x", ""):
    ga(f"grace since {time_}", with_lines(f"LAST0 10.0.0.1 {time_}", "DISALLOW_REUSE", "TOTP_AUTH"), [], "grace_period=100", steps=HOST + "answer 000000;call a")
ga("grace from tomorrow", with_lines("LAST0 10.0.0.1 {n+50}", "DISALLOW_REUSE", "TOTP_AUTH"), [], "grace_period=100", steps=HOST + "answer 000000;call a")
ga("grace, many hosts", with_lines(*(f"LAST{i} 10.0.1.{i} {{n-{i + 5}}}" for i in range(10)), "DISALLOW_REUSE", "TOTP_AUTH"), [], "grace_period=100", steps=HOST + "answer {t};call a")
ga("grace and a limit", with_lines("LAST0 10.0.0.1 {n-5}", "RATE_LIMIT 1 30 {n-5}", "TOTP_AUTH"), [], "grace_period=100", steps=HOST + "call a")
for grace in ("x", "0", "-5"):
    ga(f"grace_period={grace}", R, [], f"grace_period={grace}", steps=HOST + "answer {t};call a")
ga("grace after a spare one", R + "12345678\n", [], "grace_period=100", steps=HOST + "answer 12345678;call a")
UNIX = "auth optional pam_unix.so\n"
for how in ("try_first_pass", "use_first_pass", "forward_pass", "try_first_pass forward_pass", "use_first_pass forward_pass", ""):
    for answers in (["{t}"], ["good-secret{t}"], ["good-secret", "{t}"], ["good-secret", "bad"], ["12345678"], ["good-secret12345678"], ["good-secret{t-1}", "x"], ["good-secret000000", "{t}"], ["good-secret", "good-secret{t}"]):
        for name, rules in {"alone": "auth required {}", "before unix": "auth required {}\nauth required pam_unix.so use_first_pass", "after unix": UNIX + "auth required {}"}.items():
            ga(f"password, {name} [{how}] {answers}", R + "12345678\n", answers, how, rules=rules)
ga("password with a count", H, ["good-secret", "{c2}"], "try_first_pass", rules=UNIX + "auth required {}"), ga("password that ends with digits", H, ["good-secret123456", "{c2}"], "try_first_pass", rules=UNIX + "auth required {}")
ga("prompt", R, ["{t}"], "[authtok_prompt=Your token: ]"), ga("prompt empty", R, ["{t}"], "authtok_prompt="), ga("prompt of both", R, ["good-secret{t}"], "forward_pass [authtok_prompt=Both: ]")
ga("echo", R, ["{t}"], "echo_verification_code"), ga("silent", R, steps="answer {t};call a silent"), ga("option unknown", R, ["{t}"], "nonsense"), ga("debug", R, ["{t}"], "debug")
for args in ("secret=${HOME}/.other", "secret=~/.other", "secret=/home/${USER}/.other", "secret=/home/${USER}/../${USER}/.other", "secret=${HOME}/.other user=root", "secret=${HOME}/.other user=ann", "secret=/home/ann/.other user=nobody-here", "secret=.other",
             "secret=/x~/.other", "secret=", "secret=~ann/.other", "secret=$HOME/.other", "secret=/home/ann/.other user=1000", "secret=/home/ann/.other user=ann", "secret=/home/ann/.other user=0"):
    ga(f"place {args}", R, ["{t}"], args, before=f"mv {F} /home/ann/.other")
ga("calls of credentials", R, steps="call c;answer {t};call a;call c;call d"), ga("no user", R, steps="start t;answer ann;answer {t};call a;user")
for kind, calls in (("account", "call m"), ("session", "call o;call x"), ("password", "call k")):
    ga(f"rule of {kind}", R, rules=f"{kind} required {{}}", steps=calls)
for name, text, more in (("damaged", "", {}), ("no secret", "\n", {}), ("open", R, dict(mode="644")), ("closed", R, dict(mode="000"))):
    ga(f"nullok, {name}", text, ["{t}"], "nullok", **more)
for name, secret in dict(small=SECRET.lower(), spaces="JBSW Y3DP EHPK 3PXP JBSW Y3DP EH", dashes="JBSW-Y3DP-EHPK-3PXP-JBSW-Y3DP-EH", filled=SECRET + "======", bad="!" + SECRET[1:], nine="9" + SECRET[1:], crlf=SECRET + "\r").items():
    ga(f"secret, {name}", secret + '\n" DISALLOW_REUSE\n" TOTP_AUTH\n', ["{t}"])
for sign, letter in ("0O", "1L", "8B"):
    ga(f"secret, a {sign} for {letter}", (SECRET[:6] + sign + SECRET[7:]) + '\n" HOTP_COUNTER 1\n', [code(letters(SECRET[:6] + letter + SECRET[7:]), 1)])
ga("secret on the second line", "\n" + R, ["{t}"]), ga("secret after the options", '" TOTP_AUTH\n' + SECRET + "\n", ["{t}"])
for option in ('" TOTP_AUTH x', '" TOTP_AUTHX', '"TOTP_AUTH', '"\tTOTP_AUTH', ' " TOTP_AUTH', '"  TOTP_AUTH', '" TOTP_AUTH\r'):
    ga(f"option {option!r}", f'{SECRET}\n" DISALLOW_REUSE\n{option}\n', ["{t}"])
ga("no end", SECRET + '\n" DISALLOW_REUSE\n" TOTP_AUTH', ["{t}"]), ga("no end, full", FULL.rstrip("\n"), ["{t}"]), ga("no end, spare one", FULL.rstrip("\n"), ["87654321"])
for answer in ("{t}", "12345678"):
    ga(f"crlf {answer}", FULL.replace("\n", "\r\n"), [answer])
for spare in ("1234567", "123456789", "02345678", "1234567a", "12345678 ", " 12345678"):
    ga(f"spare {spare!r}", R + spare + "\n", [spare.strip()])
ga("spare one twice in the file", R + "12345678\n12345678\n", ["12345678"]), ga("spare one before the options", SECRET + '\n12345678\n" TOTP_AUTH\n', ["12345678"])
for size in ("1", "10", "30", "60", "61", "0", "x", "300"):
    ga(f"step of {size}", with_lines(f"STEP_SIZE {size}", "DISALLOW_REUSE", "TOTP_AUTH"), ["{m}" if size == "60" else "{t}"], "noskewadj")
ga("two lists", with_lines("DISALLOW_REUSE", "DISALLOW_REUSE {s}", "TOTP_AUTH"), ["{t}"]), ga("two windows", with_lines("WINDOW_SIZE 1", "WINDOW_SIZE 17", "DISALLOW_REUSE", "TOTP_AUTH"), ["{t+5}"], "noskewadj")
# Without DISALLOW_REUSE, ours still takes a code once.
ga("again is allowed", T, ["{t}"]), ga("again is allowed, twice", T, ["{t}", "{t}"], again=2)

# pam_oath
A, U = "pam_oath.so", "/w0/users"
def oath(name, text, answers=(), args="", place=U, look=("/w0",), **more):
    text = None if text is None else text.replace("{k}", HEX)
    case(f"oath {name}", text, answers, f"usersfile={place} {args}".strip(), module=A, key=bytes.fromhex(HEX), file=U, look=list(look), **more)
L = "HOTP ann - {k}\n"
for count in range(8):
    oath(f"count {count}", L, ["{c%d}" % count]), oath(f"count {count} after 2", "HOTP ann - {k} 2 {c2} {l-90}\n", ["{c%d}" % count])
    oath(f"count {count} from 2", "HOTP ann - {k} 2\n", ["{c%d}" % count])
oath("wrong", L, ["000000"]), oath("no file", None, ["1"]), oath("another user", "HOTP bob - {k}\n", ["{c0}"]), oath("nobody", "HOTP bob - {k}\n", ["{c0}"], user="nobody-here"), oath("no account", "HOTP nobody-here - {k}\n", ["{c0}"], user="nobody-here")
oath("again", L, ["{c0}", "{c0}", "{c1}"], again=3), oath("older", L, ["{c2}", "{c1}"], "window=20", again=2)
for window, count in ((20, 19), (20, 20), (20, 21), (0, 0), (0, 1), ("x", 0), ("x", 5), ("x", 6), ("", 0), ("-1", 0)):
    oath(f"window {window}, {count}", L, ["{c%d}" % count], f"window={window}")
oath("others stay", "# a comment\n\nHOTP bob - 00 7 123456 2020-01-01T00:00:00L\nHOTP   ann\t-  {k}   \n  # more\nHOTP old pw 0102\n", ["{c0}"])
for name, text in {"bad key": "HOTP ann - xyz\n", "odd key": "HOTP ann - 123\n", "no key": "HOTP ann -\n", "no pin": "HOTP ann\n", "two lines": "HOTP ann - 00\nHOTP ann - {k}\n", "bad count": "HOTP ann - {k} x\n", "bad time": "HOTP ann - {k} 0 123456 x\n",
                   "no end": L.strip(), "crlf": L.strip() + "\r\n", "tabs": L.replace(" ", "\t"), "indented": "  " + L, "more words": "HOTP ann - {k} 0 123456 2020-01-01T00:00:00L more words\n", "a comment behind": "HOTP ann - {k} # x\n",
                   "a long line": "HOTP ann - {k} " + " " * 5000 + "\n"}.items():
    oath(f"line, {name}", text, ["{c1}"])
oath("line, a key in capitals", "HOTP ann - ABCDEF\n", [code(b"\xab\xcd\xef", 1)]), oath("line, a key of one byte", "HOTP ann - 00\n", [code(b"\0", 1)])
KINDS = ("HOTP", "HOTP/E", "HOTP/E/6", "HOTP/E/7", "HOTP/E/8", "HOTP/T", "HOTP/T30", "HOTP/T30/6", "HOTP/T30/7", "HOTP/T30/8", "HOTP/T60", "HOTP/T60/6", "HOTP/T60/7", "HOTP/T60/8", "HOTP/T45", "HOTP/T1", "HOTP/T0", "TOTP", "TOTP/30", "HOTP/T30/SHA256",
         "HOTP/SHA256/T30", "HOTP/T30/6/SHA256", "HOTP/T/30", "MOTP", "HOTP/D", "hotp", "HOTP/e", "HOTP/T30/9", "HOTP/T30/5", "HOTP/6", "HOTP/8", "HOTP/T120", "HOTP/T300", "HOTP/", "HOTP/E/")
for kind in KINDS:
    for name in "cdetumx":
        oath(f"type {kind} {name}", kind + " ann - {k}\n", ["{%s}" % name])
K = "HOTP/T30 ann - {k}\n"
for window in ("", "window=0", "window=1", "window=3"):
    for step in range(-6, 7):
        oath(f"time [{window}] {step:+d}", K, ["{t%+d}" % step], window)
for name, answers in {"twice": ["{t}", "{t}"], "then older": ["{t}", "{t-1}"], "then newer": ["{t}", "{t+1}"], "three": ["{t-2}", "{t}", "{t-2}"], "ahead, and then now": ["{t+1}", "{t}", "{t+1}"]}.items():
    oath(f"time {name}", K, answers, again=len(answers))
for old in ("0 {t} {l-5}", "0 {t} {l-25}", "0 {t-1} {l-5}", "0 {t-1} {l-35}", "1 {t-1} {l-35}", "3 {t-3} {l-200}", "0 {t-9} {l-270}"):
    for step in (-3, -2, -1, 0, 1):
        oath(f"time after {old} {step:+d}", "HOTP/T30 ann - {k} " + old + "\n", ["{t%+d}" % step])
P = "HOTP ann pw {k}\n"
oath("pin without digits=", P, ["pw{c0}"]), oath("pin alone", P, ["{c0}"])
for answer in ("pw{c0}", "px{c0}", "{c0}", "pw000000", "p{c0}", "pwx{c0}"):
    oath(f"pin {answer}", P, [answer], "digits=6")
for pin in "+-":
    for args in ("", "digits=6"):
        for answer in ("good-secret{c0}", "{c0}"):
            oath(f"pin {pin} [{args}] {answer}", f"HOTP ann {pin} " + "{k}\n", [answer], args)
for digits in ("5", "6", "7", "8", "9", "0", "x"):
    for kind, answer in (("HOTP", "{c0}"), ("HOTP/E/7", "{d0}"), ("HOTP/E/8", "{e0}")):
        oath(f"digits={digits} {answer}", kind + " ann - {k}\n", [answer], f"digits={digits}")
for answers in (["{c0}"], ["good-secret{c0}"], ["good-secret", "{c0}"], ["good-secret", "x"]):
    for how in ("try_first_pass", "use_first_pass", "", "try_first_pass digits=6", "use_first_pass digits=6"):
        oath(f"after unix [{how}] {answers}", "HOTP ann + {k}\n", answers, how, rules=UNIX + "auth required {}")
        oath(f"before unix [{how}] {answers}", "HOTP ann + {k}\n", answers, how, rules="auth required {}\nauth required pam_unix.so use_first_pass")
for name, text, answers in (("wrong", L, ["000000"]), ("no file", None, ["0"]), ("another user", "HOTP bob - {k}\n", ["0"])):
    oath(f"alwaysok {name}", text, answers, "alwaysok")
oath("unknown option", L, ["{c0}"], "nonsense"), oath("nullok", "HOTP bob - {k}\n", ["{c0}"], "nullok"), oath("no answer", L)
for answer in ("", "12345", "abcdef", "1{c0}", " {c0}", "{c0} "):
    oath(f"answer {answer!r}", L, [answer])
oath("credentials", L, steps="call c;answer {c0};call a;call c;call d"), oath("credentials after a no", L, steps="answer 000000;call a;call c"), oath("silent", L, steps="answer {c0};call a silent"), oath("no user", L, steps="start t;answer ann;answer {c0};call a")
for kind, calls in (("account", "call m"), ("session", "call o;call x"), ("password", "call k")):
    oath(f"rule of {kind}", L, rules=f"{kind} required {{}}", steps=calls)
for mode in ("600", "640", "400", "000"):
    oath(f"mode {mode}", L, ["{c0}"], mode=mode)
for mode in ("644", "666", "602"):
    oath(f"open to others, {mode}", L, ["{c0}"], mode=mode)
oath("owner ann", L, ["{c0}"], own="ann:ann"), oath("owner bob 640", L, ["{c0}"], own="bob:dev", mode="640"), oath("a link", L, ["{c0}"], before=f"mv {U} /w0/real; ln -s real {U}"), oath("a folder", None, ["{c0}"], before=f"mkdir -p {U}")
OWN = f"mkdir -p /w0; echo 'HOTP ann - {HEX}' > "
oath("a file for each user", None, ["{c0}"], place="/w0/${USER}.x", before=OWN + "/w0/ann.x; chmod 600 /w0/ann.x")
HOME = OWN + "/home/ann/.oath; chmod 600 /home/ann/.oath"
oath("in the home", None, ["{c0}"], place="${HOME}/.oath", look=["/home/ann"], before=HOME + "; chown ann:ann /home/ann/.oath"), oath("in the home, by root", None, ["{c0}"], place="${HOME}/.oath", look=["/home/ann"], before=HOME)
oath("in the home of nobody", None, ["{c0}"], place="${HOME}/.oath", user="nobody-here")

# Where ours differs on purpose, and why. The second text has to be in what ours say.
ONCE = "a code is good once, also where the file does not ask for it, and also one that sets the clock right"
MEANT = {
    **{name: ("who does not answer is not asked again", "a=7 ") for name in ("ga no answer", "ga password, after unix [forward_pass]", "ga password, after unix []")},
    **{name: ("what others can read is no secret", "a=7 ") for name in ("ga others may read", "oath open to others")},
    **{name: (ONCE, "+5>") for name in ("ga clock with '{s-2}+5", "ga clock with '{s-2}+4 {s-1}+5", "ga clock with '{s-2}+6 {s-1}+4", "ga clock with '{s-3}+5", "ga clock with '{s-4}+5 {s-2}+5", "ga clock with '{s-9}+1")},
    "ga clock with a skew": (ONCE, "DISALLOW_REUSE <step-9>"), "ga again is allowed": (ONCE, "USED_CODES <step+0>"),
    "ga grace from tomorrow": ("a time that has not come gives nothing", "a=7 "),
    "oath a folder": ("what cannot be read lets nobody in", "a=7 "),
    "ga unknown user": ("nobody hears before the question that there is no such user", "a=7 [] 1<Verification code: >"),
    **{f"ga {name}": ("a code before the newest used one is good only if the list shows that it was not used", "a=7 ") for name in ("full, older", "used {s+3}", "used {s+30}", "used {s+1} {s+2}")},
    **{f"ga count, window {window}, 1": ("the count goes on before the code is looked at, and stays so", "HOTP_COUNTER 2") for window in (0, 101)},
}
# How many digits each sort of code of the cases has.
LONG = {**dict.fromkeys("ctmx", 6), "d": 7, "e": 8, "u": 8}


def is_meant(name, theirs, ours):
    """Whether two answers of pam_oath differ on purpose."""
    question = re.compile(r" 1<One-time password \(OATH\) for `[^>]*>")
    their, our = "\n".join(theirs), "\n".join(ours)
    # Who has no line is asked too, and so is who has typed a password that is no code.
    if question.sub("", their) == question.sub("", our) and len(question.findall(our)) == 1 + len(question.findall(their)):
        return True
    # The file says how long a code is, and not the one who types.
    kind = re.fullmatch(r"oath type HOTP(?:/E|/T30|/T60)?(?:/([678]))? (\w)", name)
    if kind and int(kind[1] or 6) != LONG[kind[2]]:
        return "a=0 " in their and "a=7 " in our
    # The question comes after a password that is no code, and the code that is typed then is good.
    return name.startswith("oath after unix [try_first_pass") and "a=7 " in their and ("a=0 " in our if name.endswith("['good-secret', '{c0}']") else "a=19 " in our)


def written(program, kind):
    """The file that a program makes for somebody."""
    place = "/tmp/codes-of-somebody"
    done = subprocess.run([program, "-s", place, "-f", "-C", "-q", "-w", "3", "-e", "2", *kind.split()], stdin=subprocess.DEVNULL, timeout=20)
    text, mode = open(place).read(), os.stat(place).st_mode & 0o7777
    os.unlink(place)
    return text, (done.returncode, oct(mode), re.sub(r"\b[1-9]\d{7}\b", "SPARE", text.partition("\n")[2]))


def read_picture(text, is_utf8):
    """What zbar reads from the picture for a terminal."""
    rows = []
    for line in text.splitlines():
        if is_utf8 and line.startswith("\x1b[30;47m"):
            signs = line[len("\x1b[30;47m"):].removesuffix("\x1b[0m")
            rows += ["".join("1" if sign in both else "0" for sign in signs) for both in ("\u2580\u2588", "\u2584\u2588")]
        elif not is_utf8 and line.startswith("\x1b[4"):
            rows.append("".join("1" if part == "0" else "0" for part in re.findall(r"\x1b\[4([07])m  ", line)))
    size = len(rows[0]) * 4
    lines = [" ".join(sign for sign in row for _ in range(4)) for row in rows for _ in range(4)]
    open("/tmp/picture.pbm", "w").write(f"P1\n{size} {len(lines)}\n" + "\n".join(lines) + "\n")
    return subprocess.run(["zbarimg", "--raw", "-q", "/tmp/picture.pbm"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, timeout=60).stdout.strip()


def program(command, player, log):
    """What each program writes lets somebody in by both modules, and a phone can read the picture."""
    wrong = 0
    for kind in ("-t -d -u", "-t -D -u", "-t -d -r 3 -R 30", "-c -u", "-t -d -u -S 60"):
        files = {name: written(path, kind) for name, path in (("Debian", "/usr/bin/google-authenticator"), ("ours", command))}
        if files["Debian"][1] != files["ours"][1]:
            wrong += 1
            print(f"## the file of {kind}\n   Debian {files['Debian'][1]}\n   ours   {files['ours'][1]}")
        for writer, (text, _) in files.items():
            secret, spare = text.split("\n")[0], text.split("\n")[-2]
            for reader in (Debians(), player):
                while time.time() % 30 > 24:
                    time.sleep(0.05)
                count = 1 if "-c" in kind else int(time.time()) // (60 if "60" in kind else 30)
                right = code(letters(secret), count)
                one = dict(rules=f"auth required {G}", steps=f"answer {right};answer {spare};answer {spare};call a;call a;call a", user="ann", files={F: text}, look=[], uid=0, log=False, before=f"chown ann:ann {F}; chmod 400 {F}", env={})
                found = [line.split("[")[0].split("=")[-1].strip() for line in M.play(reader, one, log)[1:]]
                if found != ["0", "0", "7"]:
                    wrong += 1
                    print(f"## {kind}, written by {writer}, read by {type(reader).__name__}: {found}")
    for mode in ("utf8", "ansi"):
        for length in (1, 5, 30, 60, 100, 130, 200, 260, 330, 420, 500, 700, 900):
            done = subprocess.run([command, "-t", "-d", "-u", "-f", "-C", "-W", "-Q", mode, "-s", "/tmp/one", "-l", "x" * length, "-i", "My Issuer: \u00e9&1"], stdout=subprocess.PIPE, timeout=20)
            text = done.stdout.decode()
            link = re.search(r"otpauth://\S+", text)[0]
            if read_picture(text, mode == "utf8") != link:
                wrong += 1
                print(f"## the {mode} picture of {len(link)} bytes is not read")
    print(f"the programs: {wrong} differ")
    return wrong


def main():
    show = "--show" in sys.argv
    tool, *names = [arg for arg in sys.argv[1:] if arg != "--show"]
    command = names.pop(0) if names and "/" in names[0] else None
    log = Log()
    def play(player, one):
        # A whole second, and a step that does not end before the case does.
        while time.time() % 30 > 24 or "{n" in str(one) and time.time() % 1 > 0.3:
            time.sleep(0.05)
        now = int(time.time())
        fill = lambda text: filled(text, now, one["key"])
        files = {} if one["text"] is None else {one["file"]: fill(one["text"])}
        found = M.play(player, {**one["one"], "steps": fill(one["one"]["steps"]), "files": files}, log)
        return [without_times(line, now) for line in found]
    many, wrong, meant = 0, 0, 0
    for one in CASES:
        if names and not any(one["name"].startswith(name) for name in names):
            continue
        many += 1
        theirs = play(Debians(), one)
        if show:
            print(f"## {one['name']}\n   " + "\n   ".join(line[:900] for line in theirs))
            continue
        ours = play(Ours(tool), one)
        if theirs == ours:
            continue
        why = next((MEANT[name] for name in MEANT if one["name"].startswith(name)), None)
        if why and why[1] in "\n".join(ours) or one["name"].startswith("oath ") and is_meant(one["name"], theirs, ours):
            meant += 1
            continue
        wrong += 1
        print(f"## {one['name']}: {one['one']['rules'][:300]!r}")
        for at in range(max(len(theirs), len(ours))):
            their, our = [(lines + [""] * 99)[at] for lines in (theirs, ours)]
            print(f"   {our[:300]}" if their == our else f"   Debian {their[:500]}\n   ours   {our[:500]}")
    print(f"{many} cases, {wrong} differ, and {meant} on purpose")
    if command and not names:
        wrong += program(command, Ours(tool), log)
    return wrong > 0


if __name__ == "__main__":
    sys.exit(main())
