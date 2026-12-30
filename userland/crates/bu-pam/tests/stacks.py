"""Stacks of rules at random, against Debian's libpam. Both sides have a module that answers
as its arguments say and writes down each call, and the calls and the answers have to be the
same. Runs in a container of Debian with libpam0g-dev, gcc, and python3, as its root:

    python3 stacks.py PAMTRY [HOW MANY] [SEED]

PAMTRY is the example of that name, `cargo build --release --example pamtry -p bu-pam`."""
import glob, os, random, shutil, subprocess, sys
here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, here)
from players import Debians, Ours

CODES = """success open_err symbol_err service_err system_err buf_err perm_denied auth_err cred_insufficient
authinfo_unavail user_unknown maxtries new_authtok_reqd acct_expired session_err cred_unavail cred_expired cred_err
no_module_data conv_err authtok_err authtok_recover_err authtok_lock_busy authtok_disable_aging try_again ignore abort
authtok_expired module_unknown bad_item conv_again incomplete""".split()
KINDS = ["auth", "account", "session", "password"]
# What is the last answer of a module often is, and any other but `incomplete`, which ours never give.
LIKELY = [0, 0, 0, 0, 0, 7, 7, 10, 12, 25, 25, 13, 9, 17, 20, 6]


def answer():
    return random.choice(LIKELY) if random.random() < 0.9 else random.randrange(31)


def control():
    if random.random() < 0.55:
        word = random.choice(["required", "requisite", "sufficient", "optional"])
        return random.choice([word, word, word, word.upper(), word.title()])
    if random.random() < 0.06:
        return random.choice(["requird", "[]", "[success]", "[success=0]", "[success=ok,default=bad]", "[sucess=ok]", "[Success=ok]",
                              "[success=OK]", "[success=-1]", "[success=99999999999]", "[default]", "[=ok]", "[success=]", "[success=1x]"])
    action = lambda: random.choice(["ok", "done", "bad", "die", "ignore", "ignore", "reset", "1", "1", "2", "3"])
    names = random.sample([CODES[code] for code in set(LIKELY)] + ["default"] * 1, random.randint(1, 4))
    gap = lambda: random.choice(["", "", "", " ", "  ", "\t"])
    text = random.choice([" ", "  ", "\t"]).join(f"{name}{gap()}={gap()}{action()}" for name in names)
    if "default" not in text and random.random() < 0.7:
        text += " default=" + action()
    return f"[{gap()}{text}{gap()}]"


class Files:
    def __init__(self):
        self.count = 0
        self.all = {}
    def rule(self, kind, depth):
        self.count += 1
        if depth < 3 and random.random() < 0.12:
            name = f"f{len(self.all)}"
            self.all[name] = ""
            self.all[name] = self.file(random.choice([[kind], [kind], KINDS]), depth + 1)
            if random.random() < 0.05:
                del self.all[name]
            how = random.random()
            if how < 0.15 and (name in self.all or random.random() < 0.2):
                return f"@include {name}"
            return f"{kind} {'substack' if how < 0.6 else 'include'} {name}"
        calls = {"auth": "ac", "account": "m", "session": "ox", "password": "pk"}[kind]
        text = " ".join(f"{call}={answer()}" for call in calls)
        odd = random.random()
        module = "pam_answer.so" if odd > 0.04 else random.choice(["pam_nobody.so", "pam_answer", "/tmp/pam_answer.so", ""])
        args = f"id={self.count} {text}"
        if random.random() < 0.05:
            args += " show " + random.choice(["a b", "[a b] c", "[a\\]b]", "a\\b", "x#y", "[]", "a[b c]d", "[a]b"])
        if module == "pam_nobody.so" and random.random() < 0.5:
            kind = "-" + kind
        if random.random() < 0.01:
            kind = random.choice(["auht", "-", "auth,", "sessions"])
        gap = random.choice([" ", " ", " ", "\t", "  ", " \\\n ", "\\\n"])
        if gap == "\\\n":
            gap = " \\\n"
        line = gap.join([random.choice([kind, kind, kind.upper()]), control(), module, args])
        return line + random.choice(["", "", "", " ", " # a comment", " \\\n"  + " "])
    def file(self, kinds, depth=0):
        lines = [self.rule(random.choice(kinds), depth) for _ in range(random.choice([0, 1, 2, 3, 3, 4, 5, 6]))]
        for extra in ["", "# a comment", "   ", "# goes on \\"]:
            if random.random() < 0.05:
                lines.insert(random.randint(0, len(lines)), extra)
        return "\n".join(lines) + random.choice(["\n", "\n", "\n", ""])


def case():
    files = Files()
    main = [random.choice(KINDS)] if random.random() < 0.8 else KINDS
    top = files.file(main) + "\n" + files.file(main)
    files.all["t"] = top
    if random.random() < 0.9:
        files.all["other"] = files.file(KINDS) if random.random() < 0.3 else ""
    steps = ["start t root"]
    calls = {"auth": ["a", "c", "a", "d"], "account": ["m"], "session": ["o", "x", "o"], "password": ["k"]}
    for kind in main:
        some = calls[kind][:]
        if random.random() < 0.15:
            random.shuffle(some)
        steps += [f"call {call}" + random.choice(["", "", "", " silent"]) for call in some]
    return files.all, steps


def main():
    program, many, seed = sys.argv[1], int((sys.argv + ["2000"])[2]), int((sys.argv + ["", ""])[3] or random.randrange(1 << 30))
    folder = glob.glob("/usr/lib/*/security")[0]
    subprocess.run(["gcc", "-shared", "-fPIC", "-o", f"{folder}/pam_answer.so", f"{here}/answer.c", "-lpam"], check=True)
    random.seed(seed)
    wrong = hung = 0
    shutil.move("/etc/pam.d", "/etc/pam.d.kept")
    for number in range(many):
        files, steps = case()
        os.mkdir("/etc/pam.d")
        for name, text in files.items():
            with open(f"/etc/pam.d/{name}", "w") as file:
                file.write(text)
        theirs, ours = Debians().play(steps), Ours(program).play(steps)
        if "status 14" in theirs:
            theirs = ours
            hung += 1
        if theirs != ours:
            wrong += 1
            if wrong <= 6:
                print(f"== {number} of seed {seed}")
                for name, text in files.items():
                    print(f"-- {name}\n{text}")
                for step, their, our in zip([steps[0]] + steps[1:], theirs + ["(nothing)"] * 9, ours + ["(nothing)"] * 9):
                    print(f"{step}: Debian {their}\n{' ' * len(step)}    ours {our}" if their != our else f"{step}: {our}")
        for name in files:
            os.unlink(f"/etc/pam.d/{name}")
        os.rmdir("/etc/pam.d")
    shutil.move("/etc/pam.d.kept", "/etc/pam.d")
    print(f"{many} stacks of seed {seed}, {wrong} differ, and Debian's never ended {hung}")
    return wrong > 0


if __name__ == "__main__":
    sys.exit(main())
