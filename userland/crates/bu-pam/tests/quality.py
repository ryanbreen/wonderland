"""What pam_pwquality says of random passwords, beside the module of that name in Debian: words of its
dictionary with changes, changes of the old password, names, and noise, under random settings.
Runs in a container of Debian with python3, libpam-pwquality, cracklib-runtime, and wamerican, as its root:

    python3 quality.py PAMTRY [COUNT [SEED]]"""
import ctypes
import os
import random
import re
import string
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import modules as M
from players import Debians, Log, Ours

LEET = [("o", "0"), ("i", "1"), ("l", "1"), ("e", "3"), ("a", "4"), ("a", "2"), ("a", "@"), ("h", "4"), ("s", "5"), ("s", "$"), ("t", "7"), ("i", "!")]
NOISE = "bcdfghjkmpqrtvwxz0123456789BCDFGHJKMPQ!?-_.,+*$@ "
SETTINGS = {
    "difok": (0, 1, 2, 3, 5, 8, 12), "minlen": (0, 6, 7, 9, 12), "dcredit": (-2, -1, 0, 1, 2), "ucredit": (-2, -1, 0, 1, 2), "lcredit": (-3, -1, 0, 1), "ocredit": (-1, 0, 1, 2),
    "minclass": (0, 1, 2, 3, 4), "maxrepeat": (0, 1, 2), "maxsequence": (0, 1, 2, 3), "maxclassrepeat": (0, 1, 3, 4), "gecoscheck": (0, 1), "dictcheck": (0, 1), "usercheck": (0, 1),
    "usersubstr": (0, 3, 4, 5), "badwords": ("frog toad", "smith", "ab 123 1234"),
}


def main():
    program, count, seed = sys.argv[1], int((sys.argv[2:] + [2000])[0]), int((sys.argv[3:] + [1])[0])
    rng = random.Random(seed)
    words = [w.strip() for w in open("/usr/share/dict/american-english", encoding="utf-8")]
    words = [w for w in words if len(w) > 2 and w.isascii()]
    crypt = ctypes.CDLL("libcrypt.so.1").crypt
    crypt.restype, crypt.argtypes = ctypes.c_char_p, [ctypes.c_char_p] * 2
    log = Log()
    for path, text in M.BASE.items():
        M.put(path, text)
    M.put("/etc/pam.d/t", "password requisite pam_pwquality.so\npassword required pam_unix.so md5 use_authtok\n")

    def noise(low, high):
        return "".join(rng.choice(NOISE) for _ in range(rng.randint(low, high)))

    def changed(text):
        for _ in range(rng.choice((0, 1, 1, 1, 2, 3))):
            at = rng.randrange(len(text) + 1)
            text = rng.choice([
                lambda: text[:at] + rng.choice(NOISE) + text[at:], lambda: text[:at] + text[at + 1:] or "x", lambda: text[:at] + rng.choice(NOISE) + text[at + 1:],
                lambda: text[::-1], lambda: text.swapcase(), lambda: text.capitalize(), lambda: text[at:] + text[:at], lambda: text + noise(1, 4), lambda: noise(1, 4) + text, lambda: text + text,
                lambda: text.translate(str.maketrans(dict(rng.sample(LEET, rng.randint(1, 6))))), lambda: text[:at] + rng.choice("-_. '") + text[at:], lambda: text + rng.choice(("s", "ed", "ing", "123", "1999", "!")),
            ])()
        return text

    def made(old):
        kind = rng.random()
        if kind < 0.45:
            text = changed(rng.choice(words))
        elif kind < 0.7:
            text = changed(old)
        elif kind < 0.8:
            text = noise(0, 4) + changed(rng.choice(("frederick", "smith", "O'Brien", "frog", "john", "1234"))) + noise(0, 6)
        elif kind < 0.9:
            text = noise(1, 14)
        else:
            text = "".join(string.ascii_lowercase[at:at + rng.randint(1, 5)][::rng.choice((1, -1))] + noise(0, 3) for at in rng.sample(range(26), 4))
        return text.strip("\n") or "x"

    wrong = 0
    said = {}
    for number in range(count):
        old = changed(rng.choice(words)) + noise(1, 6) if rng.random() < 0.8 else ""
        new = made(old or "xq7zkm9w")
        conf = "".join(f"{key} = {rng.choice(SETTINGS[key])}\n" for key in rng.sample(list(SETTINGS), rng.choice((0, 0, 1, 2, 4))))
        user = rng.choice(("frederick", "ann", "Smith"))
        M.put("/etc/passwd", f"root:x:0:0::/root:/bin/sh\n{user}:x:1000:1000:John Smith O'Brien,room 1234,555-1234:/home/x:/bin/sh\n")
        M.put("/etc/security/pwquality.conf", conf)
        hashed = crypt(old.encode(), b"$1$ab$").decode() if old else ""
        steps = [f"start t {user}"] + ([f"answer {old}"] if old else []) + [f"answer {new}", f"answer {new}", "call k"]
        both = []
        for player in (Debians(), Ours(program)):
            M.put("/etc/shadow", f"root:*:20000::::::\n{user}:{hashed}:20000::::::\n")
            lines = player.play(steps, preexec_fn=lambda: os.setresuid(1000, 0, 0))
            both.append(re.sub("wait<[^>]*>", "wait", "\n".join(lines)))
        log.lines.clear()
        found = re.search("BAD PASSWORD: ([^>]*)", both[0])
        kind = re.sub(r"\d+", "N", found[1]) if found else "good" if "k=0" in both[0] else "refused by pam_unix"
        said[kind] = said.get(kind, 0) + 1
        if both[0] != both[1]:
            wrong += 1
            if wrong <= 40:
                texts = [(re.findall("BAD PASSWORD: ([^>]*)", text) or [text.splitlines()[-1][:120]])[0] for text in both]
                print(f"{user} {old!r} -> {new!r} {conf!r}\n   Debian {texts[0]}\n   ours   {texts[1]}")
    for kind, many in sorted(said.items(), key=lambda item: -item[1]):
        print(f"{many:6} {kind}")
    print(f"{count} passwords, {wrong} differ (seed {seed})")
    return wrong > 0


if __name__ == "__main__":
    sys.exit(main())
