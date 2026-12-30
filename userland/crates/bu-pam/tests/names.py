"""The modules that decide by a name, with accounts, groups, own groups, and cases of letters drawn
at random, against those of Debian's libpam. Runs in a container of Debian with python3, as its root:

    python3 names.py PAMTRY [HOW MANY] [SEED]

Ours differ in some points on purpose. In access.conf the name of a user or a terminal is only
itself, and not one with other letters, and for listfile the case of a host's name does not count:
there Debian's get the rules that say the same to them. Not drawn are pam_wheel with deny and a group
that is not there, for which ours refuses; the number of an own group without an entry, which counts
in ours; and faillock for an account that shares its number, whose own name ours goes by."""
import os, random, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from players import Debians, Log, Ours

if not os.path.exists("/.dockerenv"):
    sys.exit("run this in a container: it replaces the account files")
NAMES = ["ann", "Ann", "ANN", "bob", "Bob", "dev", "Dev", "ops", "1001"]
GROUPS = ["dev", "Dev", "DEV", "ops", "Ops", "wheel", "Wheel", "ann", "Ann", "bob", "floppy", "905"]
UIDS, GIDS = [1000, 1001, 1002, 1003, 900], [900, 901, 902, 903, 904, 1000, 1001]
TERMINALS, HOSTS = ["tty1", "TTY1", "tty2", "Tty1"], ["far.example", "FAR.example", "Far.Example", "near.example", "example"]
NOBODY = "nobody-of-that-name"
FILES = ["/etc/passwd", "/etc/shadow", "/etc/group", "/etc/security/access.conf", "/etc/security/group.conf", "/etc/security/time.conf",
         "/etc/security/limits.conf", "/etc/security/faillock.conf", "/w0/list"]
some = random.choice


def chance(part):
    return random.random() < part


class System:
    """Accounts and groups. An own group can lack its entry, and two groups can share a number."""
    def __init__(self):
        self.users = {name: (some(UIDS), some(GIDS)) for name in random.sample(NAMES, random.randint(2, 6))}
        self.groups = {name: (some(GIDS), random.sample(NAMES, some([0, 0, 1, 1, 2, 3]))) for name in random.sample(GROUPS, random.randint(3, 9))}
    def files(self):
        return {"/etc/passwd": "root:x:0:0:root:/root:/bin/sh\n" + "".join(f"{name}:x:{uid}:{gid}::/:/bin/sh\n" for name, (uid, gid) in self.users.items()),
                "/etc/shadow": "root:*:20000::::::\n" + "".join(f"{name}:*:20000::::::\n" for name in self.users),
                "/etc/group": "root:x:0:\n" + "".join(f"{name}:x:{gid}:{','.join(members)}\n" for name, (gid, members) in self.groups.items())}


def access(system, user):
    remote, origin = chance(0.3), some(TERMINALS + [""])
    source = some(HOSTS) if remote else origin or "t"
    has_groups = chance(0.8)
    known = [gid for gid, _ in system.groups.values()]
    def who():
        return some([some(NAMES), some(NAMES), some(GROUPS), f"({some([*system.groups, 'none'])})", f"({some(known)})", str(some(UIDS)), str(some(GIDS)), some(["ALL", "all"])])
    def where():
        return some([some(TERMINALS), some(HOSTS), "." + some(HOSTS), some(["ALL", "all"]), some(["LOCAL", "local"]), some(["t", "T"])])
    def listed(one):
        words = [one() for _ in range(some([1, 1, 2, 3]))]
        return words + [some(["EXCEPT", "except"])] + [one() for _ in range(random.randint(1, 2))] if chance(0.3) else words
    def users(word):
        if word != user and word.lower() == user.lower():
            return f"({word})" if has_groups else NOBODY
        return word
    def origins(word):
        return NOBODY if not remote and word != source and word.lower() == source.lower() and word.lower() not in ("all", "local") else word
    ours = theirs = ""
    for _ in range(random.randint(1, 4)):
        sign, left, right = some("+-"), listed(who), listed(where)
        ours += f"{sign}:{' '.join(left)}:{' '.join(right)}\n"
        theirs += f"{sign}:{' '.join(map(users, left))}:{' '.join(map(origins, right))}\n"
    last = some(["", "-:ALL:ALL\n"])
    ours, theirs = ours + last, theirs + last
    steps = [f"set tty {origin}"] * bool(origin) + [f"set rhost {source}"] * remote + ["call m"]
    return "account required pam_access.so nodns" + " nodefgroup" * (not has_groups), steps, {"/etc/security/access.conf": ours}, {"/etc/security/access.conf": theirs}


def succeed_if(system, user):
    def condition():
        op = some(["ingroup", "ingroup", "notingroup", "in", "notin", "=", "!=", "=~", "!~", "gid"])
        if op == "gid":
            return f"gid {some(['eq', 'ne', 'lt', 'ge'])} {some(GIDS)}"
        many = ":".join(some(GROUPS if "group" in op else NAMES) for _ in range(some([1, 1, 2, 3])))
        return f"user {op} " + (many if "in" in op else some(NAMES + ["A*", "a*", "[aA]nn", "*n"]))
    rules = "auth required pam_succeed_if.so quiet " + " ".join(condition() for _ in range(some([1, 1, 2])))
    return rules + " use_uid" * chance(0.2), ["call a"], {}, {}


def listfile(system, user):
    item, host, deny = some(["user", "group", "group", "ruser", "rhost", "tty"]), some(HOSTS), some(["allow", "deny"])
    lines = [some({"group": GROUPS, "rhost": HOSTS, "tty": TERMINALS}.get(item, NAMES)) for _ in range(random.randint(0, 3))]
    theirs = [host if item == "rhost" and line.lower() == host.lower() else line for line in lines]
    apply = f" apply={some(['@' + some(GROUPS), some(NAMES)])}" if chance(0.4) else ""
    steps = [f"set rhost {host}", f"set tty {some(TERMINALS)}", f"set ruser {some(NAMES)}", "call a"]
    return f"auth required pam_listfile.so item={item} sense={deny} file=/w0/list onerr=fail{apply}\nauth optional pam_permit.so", steps, \
        *[{"/w0/list": "".join(line + "\n" for line in text)} for text in (lines, theirs)]


def wheel(system, user):
    group = some([*GROUPS, ""])
    is_there = group in system.groups or not group
    args = f" group={group}" * bool(group) + " deny" * (is_there and chance(0.4)) + " trust" * chance(0.4) + " root_only" * chance(0.2)
    return f"auth [success=done ignore=ignore default=die] pam_wheel.so{args}\nauth required pam_debug.so auth=maxtries", ["call a"], {}, {}


def group(system, user):
    def users():
        if chance(0.5):
            return "%" + some(GROUPS)
        return some(["|", "&"]).join(some(["", "", "!"]) + some(NAMES + ["*", "a*", "A*", "*n"]) for _ in range(some([1, 1, 2])))
    lines = "".join(f"{some(['*', 't', 'T'])};*;{users()};Al0000-2400;{some(GROUPS)}\n" for _ in range(random.randint(1, 3)))
    return "auth required pam_group.so", ["call c", "state"], *[{"/etc/security/group.conf": lines}] * 2


def time(system, user):
    def users():
        return some(["|", "&"]).join(some(["", "", "!"]) + some(NAMES + ["*", "a*", "A*"]) for _ in range(some([1, 1, 2])))
    lines = "".join(f"{some(['*', 't', 'T'])};{some(['*', *TERMINALS, '!tty1', 't*'])};{users()};{some(['', '!'])}Al0000-2400\n" for _ in range(random.randint(1, 3)))
    return "account required pam_time.so", [f"set tty {some(TERMINALS)}", "call m"], *[{"/etc/security/time.conf": lines}] * 2


def limits(system, user):
    def domain():
        least = some(GIDS)
        known = [gid for gid, _ in system.groups.values()]
        return some([some(NAMES), "@" + some(GROUPS), "@" + some(GROUPS), "@" + some(GROUPS), "*", f"{some(UIDS)}:", f":{some(UIDS)}", f"@{least}:{least + some([0, 1, 50])}", f"@:{some(known)}"])
    lines = "".join(f"{domain()} - nofile {300 + at}\n" for at in range(random.randint(1, 5)))
    return "session required pam_limits.so", ["call o", "state"], *[{"/etc/security/limits.conf": lines}] * 2


def faillock(system, user):
    # The second call tells whether the first one has locked the account.
    rules = "auth [auth_err=die default=ignore] pam_faillock.so preauth silent\nauth [default=ignore] pam_faillock.so authfail\nauth required pam_permit.so"
    return rules, ["call a", "call a"], *[{"/etc/security/faillock.conf": f"deny=1\nadmin_group={some(GROUPS)}\n" + "even_deny_root\n" * chance(0.1)}] * 2


def main():
    program, many, seed = sys.argv[1], int((sys.argv + ["4000"])[2]), int((sys.argv + ["", ""])[3] or random.randrange(1 << 30))
    random.seed(seed)
    Log()
    os.environ["TZ"] = "UTC"
    os.makedirs("/w0", exist_ok=True)
    with open("/etc/pam.d/other", "w") as file:
        file.write("auth required pam_deny.so\n")
    wrong, counts = 0, {}
    for number in range(many):
        system = System()
        user, caller = some(list(system.users) + ["root"]), some(list(system.users.values()) + [(0, 0)])[0]
        module = some([access, access, succeed_if, listfile, wheel, group, time, limits, faillock])
        if module is faillock and user != "root":
            user = next(name for name, (uid, _) in system.users.items() if uid == system.users[user][0])
        rules, steps, ours, theirs = module(system, user)
        said = []
        for player, files in ((Debians(), theirs), (Ours(program), ours)):
            os.system("rm -rf /run/faillock")
            for path in FILES:
                with open(path, "w") as file:
                    file.write({**system.files(), **files}.get(path, ""))
            with open("/etc/pam.d/t", "w") as file:
                file.write(rules + "\n")
            become = lambda: os.setresuid(caller, 0, 0) if caller else None
            lines = player.play([f"start t {user}", *steps], preexec_fn=become)
            said.append([line.split(" wait<")[0] for line in lines])
        key = f"{module.__name__} {said[0][-1].split(' ')[0]}"
        counts[key] = counts.get(key, 0) + 1
        if said[0] != said[1]:
            wrong += 1
            if wrong <= 8:
                print(f"== {number} of seed {seed}: {user}, called by {caller}\n{rules}\n{steps}\n{ours}\n{theirs if theirs != ours else ''}\n{system.files()['/etc/passwd']}{system.files()['/etc/group']}   Debian {said[0]}\n   ours   {said[1]}")
    print(", ".join(f"{key} {count}" for key, count in sorted(counts.items())))
    print(f"{many} cases of seed {seed}, {wrong} differ")
    return wrong > 0


if __name__ == "__main__":
    sys.exit(main())
