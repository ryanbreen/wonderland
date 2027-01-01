use super::*;
use std::{
    collections::HashMap,
    io::{BufWriter, IsTerminal, Read, Write},
    os::{fd::AsFd, unix::fs::MetadataExt},
};

/// The shortest password that a user who is not root may choose.
pub(super) const LEAST: usize = 6;
/// What passwd says after the reason, when it changes nothing.
fn unchanged() -> Failure {
    let text = "Authentication token manipulation error\npasswd: password unchanged";
    Kind::Status(10).with(text)
}

/// The new password by the rules of pam.d(5), if the system has them.
pub(super) fn by_rules(a: &Args, uid: u32, user: &[u8], rules: Rules) -> Option<Result<()>> {
    let from_stdin = a.has("stdin");
    if from_stdin && uid != 0 {
        return Some(Err(only_root()));
    }
    let answer = rules(Question::NewPassword {
        user,
        expired_only: a.has("keep-tokens"),
        silent: a.has("quiet"),
        from_stdin,
    })?;
    Some(answer.map_err(|why| Kind::Status(10).with(format!("{why}\npasswd: password unchanged"))))
}

/// Tell the user why a new password is not taken.
pub(super) fn aloud(why: &str) {
    bu_sys::eprintln!("{why}");
}

fn only_root() -> Failure {
    Kind::Option.with("only root can use --stdin/-s option")
}

/// Why passwd -u refuses a lock without a password behind it.
const PASSWORDLESS: &str = "unlocking the password would result in a passwordless account.\n\
     You should set a password with usermod -p to unlock the password of this account.";

pub(super) fn prompt(message: &str) -> Result<Secret> {
    let tty = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .map_err(ioerr)?;
    Ok(session::read_password(tty.as_fd(), message)?)
}

/// Like `prompt`, but without a terminal on standard input the answer is the
/// next line there.
pub(super) fn answer(message: &str) -> Result<Secret> {
    if io::stdin().is_terminal() {
        return prompt(message);
    }
    let _ = io::stderr().write_all(message.as_bytes());
    next_line()
}
/// The next line of standard input, whatever that is. Reading by bytes leaves the
/// lines behind it.
fn next_line() -> Result<Secret> {
    let stdin = io::stdin();
    // A growing buffer would leave copies of the password.
    let mut secret = Secret(Vec::with_capacity(session::MAX_PASSWORD));
    let mut file = fs::File::from(stdin.as_fd().try_clone_to_owned().map_err(ioerr)?);
    loop {
        let mut byte = [0];
        match file.read(&mut byte) {
            Ok(0) if secret.0.is_empty() => return Err(Kind::Ended.with("password input ended")),
            Ok(0) => return Ok(secret),
            Ok(_) if byte[0] == b'\n' => return Ok(secret),
            Ok(_) if byte[0] == 0 || secret.0.len() == session::MAX_PASSWORD => {
                return Err("password input invalid".into())
            }
            Ok(_) => secret.0.push(byte[0]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(ioerr(e).into()),
        }
    }
}

/// The new password of an account that adduser makes. After one that failed, it
/// asks whether to go on.
pub(super) fn insisted(hash: Hash) -> Result<Vec<u8>> {
    loop {
        let refused = match new_password(1, None, hash, &mut aloud, &mut answer) {
            Ok(hash) => return Ok(hash),
            Err(why) => why,
        };
        bu_sys::eprintln!("warn: wrong password given or password retyped incorrectly");
        bu_sys::print!("Try again? [y/N] ");
        io::stdout().flush().map_err(ioerr)?;
        if !next_line().is_ok_and(|line| line.0.eq_ignore_ascii_case(b"y")) {
            return Err(refused);
        }
    }
}

pub(super) fn verify(stored: &[u8], input: &Secret) -> Result<()> {
    let checked = bu_crypt::check(stored, &input.0);
    if checked.matches {
        Ok(())
    } else if checked.by.is_none() && bu_crypt::is_hash(stored) {
        Err(Kind::Unchecked.with(checked.unchecked()))
    } else {
        Err("authentication failed".into())
    }
}
/// How a new password is hashed.
pub(super) enum Method {
    /// The start of a setting of crypt(5), and the length of its salt.
    Own(String, usize),
    /// With this cost.
    Yescrypt(u32),
    Bcrypt,
}
/// What makes the hash of a new password.
pub(super) type Hash<'a> = &'a dyn Fn(&[u8]) -> Result<Vec<u8>>;

/// The cost of a new hash: the number of the option, or else what login.defs has.
pub(super) struct Costs<'a>(pub Option<u32>, pub &'a edit::Defaults);
impl Costs<'_> {
    /// That of yescrypt, where 0 is Debian's usual one.
    pub(super) fn yescrypt(&self) -> u32 {
        let set = || std::str::from_utf8(self.1.value("YESCRYPT_COST_FACTOR", b"")).ok()?.parse().ok();
        match (self.0, self.0.or_else(set)) {
            (Some(0), _) | (_, None) => 5,
            (_, Some(cost)) => cost.clamp(1, 11),
        }
    }
    /// The rounds of the SHA methods, within the limits of crypt(5), where 0 is the usual number.
    pub(super) fn sha(&self) -> u32 {
        match self.0.or_else(|| self.1.rounds()).unwrap_or(0) {
            0 => bu_crypt::DEFAULT_ROUNDS,
            rounds => rounds.clamp(1000, 999_999_999),
        }
    }
}

/// Why no account below `root` can have a yescrypt hash: the program for it is not here, or not in
/// that installation, which is one of Breenix and so cannot check the hash in another way.
fn no_yescrypt(root: &Path) -> Option<String> {
    if !bu_crypt::has_yescrypt() {
        return Some(bu_crypt::NO_PROGRAM.into());
    }
    let program = bu_crypt::YESCRYPT_PROGRAM;
    let is_there = fs::metadata(root.join(&program[1..])).is_ok_and(|own| own.is_file() && own.mode() & 0o111 != 0);
    let about = ["etc/os-release", "usr/lib/os-release"];
    let about = about.iter().find_map(|name| fs::read_to_string(root.join(name)).ok()).unwrap_or_default();
    let is_breenix = about.lines().any(|line| {
        line.trim().strip_prefix("ID=").is_some_and(|id| id.trim_matches(['"', '\'']) == "breenix")
    });
    (is_breenix && !is_there).then(|| format!("{} has no {program}", shown(root.as_os_str().as_bytes())))
}

impl Method {
    fn sha(id: u8, rounds: u32) -> Self {
        Self::Own(format!("${id}$rounds={rounds}$"), 16)
    }
    /// The method of a new password when nobody asks for one: that of Debian on Linux and Breenix.
    /// It is for an account below `root`, with the costs of login.defs there.
    pub(super) fn usual(tool: &str, root: &Path, c: &edit::Defaults) -> Self {
        // FreeBSD has it in login.conf(5), as `passwd_format` of a login class. The one of
        // `default` counts for every account here. MD5 and DES are too weak for a new
        // password, and give way to SHA512.
        if cfg!(target_os = "freebsd") {
            let format = bu_sys::accounts::class::class_text(b"", "passwd_format");
            return match format.as_deref() {
                Some("sha256") => Self::sha(5, bu_crypt::DEFAULT_ROUNDS),
                Some("blf") => Self::Bcrypt,
                _ => Self::sha(6, bu_crypt::DEFAULT_ROUNDS),
            };
        }
        Self::yescrypt(tool, root, &Costs(None, c))
    }
    /// yescrypt, or SHA512 where the program for it is not there.
    fn yescrypt(tool: &str, root: &Path, costs: &Costs) -> Self {
        if cfg!(any(target_os = "linux", target_os = "breenix")) {
            match no_yescrypt(root) {
                None => return Self::Yescrypt(costs.yescrypt()),
                Some(why) => bu_sys::eprintln!("{tool}: {why}, using SHA512"),
            }
        }
        Self::sha(6, costs.sha())
    }
    /// The method that chpasswd, chgpasswd, gpasswd, and newusers with a tree of its own are
    /// asked for, by an option or by login.defs.
    pub(super) fn asked(tool: &str, a: &Args, root: &Path, c: &edit::Defaults) -> Result<Self> {
        if a.has("encrypted") {
            return Ok(Self::sha(6, bu_crypt::DEFAULT_ROUNDS));
        }
        let given = a.get("sha-rounds").map(|n| edit::typed("numeric argument", n)).transpose()?;
        let costs = Costs(given, c);
        let sha = |id| Self::sha(id, costs.sha());
        let known = |name: &[u8]| match name {
            b"SHA512" => Some(sha(6)),
            b"SHA256" => Some(sha(5)),
            b"MD5" => Some(Self::Own("$1$".into(), 8)),
            b"DES" => Some(Self::Own(String::new(), 2)),
            _ => None,
        };
        if let Some(name) = a.get("crypt-method").or(a.has("md5").then_some(b"MD5")) {
            if name == b"YESCRYPT" {
                return match no_yescrypt(root) {
                    None => Ok(Self::Yescrypt(costs.yescrypt())),
                    Some(why) => Err(why.into()),
                };
            }
            let unknown = || Kind::Option.with(format!("unsupported crypt method: {}", shown(name)));
            return known(name).ok_or_else(unknown);
        }
        // For the accounts of this system the original leaves the method to PAM.
        if tool == "chpasswd" && !a.has("prefix") {
            return Ok(Self::usual(tool, root, c));
        }
        let old = match c.value("MD5_CRYPT_ENAB", b"no") {
            b"yes" => &b"MD5"[..],
            _ => b"SHA512",
        };
        let name = c.value("ENCRYPT_METHOD", old);
        if name == b"YESCRYPT" && cfg!(any(target_os = "linux", target_os = "breenix")) {
            return Ok(Self::yescrypt(tool, root, &costs));
        }
        Ok(known(name).unwrap_or_else(|| {
            let name = shown(name);
            bu_sys::eprintln!("{tool}: ENCRYPT_METHOD {name} is not supported, using SHA512");
            sha(6)
        }))
    }
    pub(super) fn hash(&self, pw: &[u8]) -> Result<Vec<u8>> {
        let most = match self {
            // FreeBSD's own login takes no longer one.
            Self::Own(..) if cfg!(target_os = "freebsd") => 127,
            Self::Own(..) => session::MAX_PASSWORD,
            // The method leaves out what is behind that.
            Self::Bcrypt => 72,
            Self::Yescrypt(_) => bu_crypt::LONGEST_YESCRYPT,
        };
        if !(1..=most).contains(&pw.len()) {
            return Err(format!("password must contain 1 to {most} bytes").into());
        }
        let made = match self {
            Self::Own(start, salt) => {
                bu_crypt::hash(pw, &format!("{start}{}", &bu_crypt::salt()?[..*salt]))?
            }
            Self::Yescrypt(cost) => bu_crypt::yescrypt(pw, *cost)?,
            Self::Bcrypt => {
                // The last of 22 characters has only two bits.
                let salt = bu_crypt::salt()? + &bu_crypt::salt()?;
                let last = [".", "O", "e", "u"][usize::from(salt.as_bytes()[31]) % 4];
                bu_crypt::hash(pw, &format!("$2b$10${}{last}", &salt[..21]))?
            }
        };
        Ok(made.into_bytes())
    }
}
/// The hash of a password that a user chooses.
pub(super) fn chosen(pw: &Secret, hash: Hash) -> Result<Vec<u8>> {
    if pw.0.len() < LEAST {
        return Err(format!("password must contain at least {LEAST} bytes").into());
    }
    hash(&pw.0)
}
/// The hash of a password that the owner of this entry chooses, who has to know the
/// old one if there is one. `say` gets each reason to refuse.
pub(super) fn own(
    row: &Row,
    quiet: bool,
    hash: Hash,
    say: &mut dyn FnMut(&str),
    ask: &mut dyn FnMut(&str) -> Result<Secret>,
) -> Result<Vec<u8>> {
    let mut old = None;
    if !row[1].is_empty() {
        if !quiet {
            bu_sys::println!("Changing password for {}.", shown(&row[0]));
        }
        let current = ask("Current password: ").map_err(|_| unchanged())?;
        verify(&row[1], &current).map_err(|why| {
            if why.kind == Kind::Unchecked {
                say(&format!("passwd: {why}"));
            }
            unchanged()
        })?;
        old = Some(current);
    }
    let line = row.join(&b':');
    let entry = parse::Shadow::parse(&line).ok_or_else(unchanged)?;
    let today = ac::today();
    let age = entry.password_age(today);
    if entry.expired(today) || age == parse::PasswordAge::Inactive {
        return Err(unchanged());
    }
    // One that has to be changed can be, whatever the minimum is, and so can one
    // from a day to come, which a wrong clock wrote.
    let early = |(last, min): (u32, u32)| last <= today && today < last.saturating_add(min);
    if age == parse::PasswordAge::Current && entry.last_change.zip(entry.minimum).is_some_and(early) {
        say("You must wait longer to change your password.");
        return Err(unchanged());
    }
    new_password(LEAST, old.as_ref(), hash, say, ask)
}
/// Ask twice for a new password of at least `least` bytes that is not the old one, up
/// to three times.
pub(super) fn new_password(
    least: usize,
    old: Option<&Secret>,
    hash: Hash,
    say: &mut dyn FnMut(&str),
    ask: &mut dyn FnMut(&str) -> Result<Secret>,
) -> Result<Vec<u8>> {
    let mut refuse = |why: &str| {
        say(why);
        unchanged()
    };
    for _ in 0..3 {
        let mut next = |message| {
            ask(message).map_err(|why| match why.kind {
                Kind::Ended => refuse("Password change has been aborted."),
                _ => refuse(&why.to_string()),
            })
        };
        let first = next("New password: ")?;
        let second = next("Retype new password: ")?;
        if first.0 != second.0 {
            return Err(refuse("Sorry, passwords do not match."));
        }
        if first.0.is_empty() {
            refuse("No password has been supplied.");
        } else if old.is_some_and(|old| old.0 == first.0) {
            refuse("The password has not been changed.");
        } else if first.0.len() < least {
            refuse("You must choose a longer password.");
        } else {
            return hash(&first.0);
        }
    }
    Err(unchanged())
}
/// The new password of -s: one line of the input, or what there is, unasked. That is
/// so for a terminal too, which need not be the one that /dev/tty names.
fn given(hash: Hash) -> Result<Vec<u8>> {
    let why = match next_line() {
        Ok(new) if !new.0.is_empty() => return hash(&new.0),
        Err(why) if why.kind != Kind::Ended => why.to_string(),
        _ => "No password has been supplied.".into(),
    };
    bu_sys::eprintln!("{why}");
    Err(unchanged())
}
/// The state of a user. Without an entry in shadow(5) it is that of the password.
fn state(out: &mut impl Write, user: &Row, secret: Option<&Row>, plain: bool) -> Result<()> {
    let mut row = secret.unwrap_or(&user[..2].to_vec()).clone();
    if plain {
        row.truncate(2);
    }
    if ac::parse::own_password(&user[1]) {
        row[1].clone_from(&user[1]);
    }
    report(out, &row)
}
/// Whether the day of the last change stands for one that nobody knows, because
/// master.passwd(5) of FreeBSD has only the time of the next one.
pub(crate) fn unknown_day(row: &Row) -> bool {
    cfg!(target_os = "freebsd") && row[2] == b"1"
}
fn report(out: &mut impl Write, row: &Row) -> Result<()> {
    let state = match row[1].first() {
        None => "NP",
        Some(b'!' | b'*') => "L",
        _ => "P",
    };
    let login = std::str::from_utf8(&row[0]).map_err(|_| "invalid login")?;
    if row.len() == 2 {
        writeln!(out, "{login} {state}").map_err(ioerr)?;
        return Ok(());
    }
    let date = if row[2].is_empty() {
        "never".into()
    } else if unknown_day(row) {
        "unknown".into()
    } else {
        bu_time::Zone::utc()
            .format(
                bu_time::Timestamp::new(i64::from(number(&row[2])?) * 86400, 0)
                    .map_err(|_| Kind::Value.with("invalid date"))?,
                "%F",
            )
            .map_err(|_| Kind::Value.with("invalid date"))?
    };
    let age = |n: usize| parse::id(&row[n]).filter(|_| n != 4 || !unknown_day(row)).map(i64::from).unwrap_or(-1);
    writeln!(
        out,
        "{login} {state} {date} {} {} {} {}",
        age(3),
        age(4),
        age(5),
        age(6)
    )
    .map_err(ioerr)
    .map_err(Failure::from)
}
/// Whether an option changes a field of the entry.
pub(super) fn updates(a: &Args) -> bool {
    [
        "delete", "lock", "unlock", "expire", "mindays", "maxdays", "inactive", "warndays",
    ]
    .iter()
    .any(|k| a.has(k))
}
/// Whether passwd asks for a new password.
pub(super) fn asks(a: &Args) -> bool {
    !a.has("status") && !updates(a)
}
pub(super) fn all(db: &Db, a: &Args, uid: u32) -> Result<()> {
    if uid != 0 {
        return Err(denied("passwd"));
    }
    if !a.has("status") || updates(a) || !a.0.operands.is_empty() {
        return Err(Kind::Combination.with("incompatible options"));
    }
    let mut out = BufWriter::new(bu_sys::stdout());
    let secrets: HashMap<_, _> = db.passwords.iter().rev().map(|row| (&row[0], row)).collect();
    for user in db.public().iter() {
        let secret = secrets.get(&user[0]).filter(|_| !db.plain);
        state(&mut out, user, secret.copied(), db.plain)?;
    }
    out.flush().map_err(ioerr).map_err(Failure::from)
}

/// What does not depend on an account: the place of -r, and that -k is only for a
/// new password.
pub(super) fn check(a: &Args) -> Result<()> {
    if let Some(place) = a.get("repository").filter(|place| *place != b"files") {
        return Err(Kind::Option.with(format!("repository {} not supported", shown(place))));
    }
    if a.has("keep-tokens") && !asks(a) {
        return Err(Kind::Combination.with("incompatible options"));
    }
    Ok(())
}

pub(super) fn change(root: &Path, db: &mut Db, a: &Args, uid: u32, user: &[u8]) -> Result<()> {
    if a.has("status") {
        if updates(a) {
            return Err(Kind::Combination.with("incompatible options"));
        }
        let secret = index(&db.passwords, user).map(|j| &db.passwords[j]);
        return state(&mut std::io::stdout(), &db.users[user_row(&db.users, user)?], secret, db.plain);
    }
    let c = edit::Defaults::load(root)?;
    let fresh = if updates(a) { aging } else { undated };
    let n = db.password(user, |user| fresh(&c, user, b""))?;
    let plain = db.plain;
    let row = &mut db.passwords[n];
    if a.has("stdin") && uid != 0 {
        return Err(only_root());
    }
    if !updates(a) {
        let hash: Hash = &|new| Method::usual("passwd", root, &c).hash(new);
        row[1] = match (a.has("stdin"), uid) {
            (true, _) => given(hash)?,
            (_, 0) if !a.has("keep-tokens") => new_password(1, None, hash, &mut aloud, &mut answer)?,
            _ => own(row, a.has("quiet"), hash, &mut aloud, &mut answer)?,
        };
        row[2] = change_day().to_string().into_bytes();
        return Ok(());
    }
    if uid != 0 {
        return Err(denied("passwd"));
    }
    if ["lock", "unlock", "delete"]
        .iter()
        .filter(|k| a.has(k))
        .count()
        > 1
    {
        return Err(Kind::Combination.with("incompatible options"));
    }
    if plain && ["expire", "mindays", "maxdays", "inactive", "warndays"].iter().any(|k| a.has(k)) {
        return Err(age::NO_SHADOW.into());
    }
    if a.has("lock") && !row[1].starts_with(b"!") {
        row[1].insert(0, b'!')
    }
    if a.has("unlock") && row[1].starts_with(b"!") {
        if row[1].len() == 1 {
            return Err(Kind::Status(3).with(PASSWORDLESS));
        }
        row[1].remove(0);
    }
    if a.has("delete") {
        row[1].clear();
    }
    // The original records a day here in a tree of -P, whatever changes, and
    // leaves that of a system alone.
    if a.has("prefix") {
        row[2] = change_day().to_string().into_bytes()
    }
    if a.has("expire") {
        row[2] = b"0".to_vec()
    }
    for (i, key) in [
        (3, "mindays"),
        (4, "maxdays"),
        (5, "warndays"),
        (6, "inactive"),
    ] {
        if let Some(v) = a.get(key) {
            row[i] = if v == b"-1" {
                vec![]
            } else {
                edit::typed("numeric argument", v)?.to_string().into_bytes()
            }
        }
    }
    Ok(())
}

/// How chpasswd and chgpasswd write a password: hashed by one method, or as it is.
pub(super) fn one_form(a: &Args) -> Result<()> {
    if ["crypt-method", "encrypted", "md5"].iter().filter(|k| a.has(k)).count() > 1 {
        return Err(Kind::Combination.with("the -c, -e, and -m flags are exclusive"));
    }
    if a.has("sha-rounds") && !a.has("crypt-method") {
        return Err(Kind::Combination.with("-s flag is only allowed with the -c flag"));
    }
    Ok(())
}

/// All lines with passwords. No copy of them stays behind when the room grows.
pub(super) fn whole(mut source: impl Read) -> Result<Secret> {
    let mut data = Secret(vec![0; 1 << 16]);
    let mut used = 0;
    loop {
        if used == data.0.len() {
            let mut wider = Secret(vec![0; used * 2]);
            wider.0[..used].copy_from_slice(&data.0);
            data = wider;
        }
        let n = source.read(&mut data.0[used..]).map_err(ioerr)?;
        if n == 0 {
            data.0.truncate(used);
            return Ok(data);
        }
        used += n;
    }
}

pub(super) fn batch(root: &Path, db: &mut Db, a: &Args) -> Result<()> {
    batch_from(root, db, a, io::stdin().lock())
}
pub(super) fn batch_from(root: &Path, db: &mut Db, a: &Args, stdin: impl Read) -> Result<()> {
    if !a.0.operands.is_empty() {
        return Err(Kind::Combination.with("unexpected operand"));
    }
    one_form(a)?;
    let c = edit::Defaults::load(root)?;
    let method = Method::asked("chpasswd", a, root, &c)?;
    let input = whole(stdin)?;
    for (line_no, line) in (1..).zip(input.0.split_inclusive(|b| *b == b'\n')) {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        let i = line.iter().position(|b| *b == b':').ok_or_else(|| {
            format!(
                "line {line_no}: missing new password\nchpasswd: error detected, changes ignored"
            )
        })?;
        let user = &line[..i];
        let refuse = |e: Failure| {
            format!("line {line_no}: {e}\nchpasswd: error detected, changes ignored")
        };
        user_row(&db.users, user).map_err(refuse)?;
        let n = db.password(user, |user| aging(&c, user, b"")).map_err(refuse)?;
        let value = &line[i + 1..];
        db.passwords[n][1] = if a.has("encrypted") {
            if value.is_empty() || value.contains(&b':') {
                return Err("invalid password field".into());
            }
            value.to_vec()
        } else {
            method.hash(value)?
        };
        db.passwords[n][2] = change_day().to_string().into_bytes();
    }
    Ok(())
}
