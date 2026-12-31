<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man5/pwquality.conf.5. Do not edit it by hand. -->

# pwquality.conf

What a new password must be like.

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

## Examples

Take 12 characters or more, with a digit, and three tries. The rules for new passwords are in `/etc/pam.d/common-password` on Debian:

```
password  requisite  pam_pwquality.so retry=3 minlen=12 dcredit=-1
password  required   pam_pwhistory.so use_authtok
password  required   pam_unix.so use_authtok yescrypt
```

## Description

The module `pam_pwquality` asks for a new password, and holds it against the old one, the name of the user, and a dictionary. Its settings are in the files that end in `.conf` in `/etc/security/pwquality.conf.d`, in the order of their names, and then in `/etc/security/pwquality.conf`. A setting on each line has the form NAME = VALUE, a later one counts for more, and an argument of the same name in a rule for more than all of them. A # starts a comment. From a line that is wrong on, no file counts, and the log says so.

Without any setting a password needs 8 characters, and must not be the old one, one like it, or a word.

### Compared with the old password

- **`difok = NUMBER`**\
  How many characters have to change (1). 0 takes everything but the old password itself. A password that is at least twice as long as the old one is another one. The old one from another place on, as ord1w for word1, is not.

### Length and kinds of characters

- **`minlen = NUMBER`**\
  The least length (8), less the credits below. Under 6 it counts as 6.

- **`dcredit`**, **`ucredit`**, **`lcredit`**, **`ocredit = NUMBER`**\
  Digits, capital letters, small letters, and other characters (0). A number above 0 is the most that these characters take off minlen, one for each. A number below 0, such as `-1`, says how many of them there have to be.

- **`minclass = NUMBER`**\
  How many of these four kinds there have to be (0).

- **`maxrepeat = NUMBER`**\
  The same character comes at most so often in a row (0, no bound).

- **`maxclassrepeat = NUMBER`**\
  Characters of one kind come at most so often in a row (0, no bound). 1 is no bound either, as with the original.

- **`maxsequence = NUMBER`**\
  A sequence such as 12345 or fedcb is at most so long (0, no bound).

### Words

- **`dictcheck = 0|1`**\
  Refuse words of the dictionary (1), also backwards, with up to three characters more at one end, with signs between the letters, and with digits for letters, as in passw0rd. What has fewer than five different characters, or goes mostly along the alphabet, is refused too, and so are the names of the user.

- **`dictpath = FILE`**\
  The dictionary (`/var/cache/cracklib/cracklib_dict`). It is one that cracklib-packer(8) made, without the endings of its three files, or a text with a word on each line.

- **`usercheck = 0|1`**\
  Refuse a password with the name of the user in it, if that has more than three letters (1).

- **`usersubstr = NUMBER`**\
  Refuse one with so many letters of that name in a row (0, not at all).

- **`gecoscheck = 0|1`**\
  Refuse one with a word of more than three letters from the comment of the account, such as the real name (0). A space ends a word there, and a comma does not.

- **`badwords = WORD ...`**\
  Refuse one with one of these words, if it has more than three letters.

### What a refusal does

- **`retry = NUMBER`**\
  How often the user can try (1).

- **`enforcing = 0|1`**\
  With 0, the module only says what it has against a password, and takes it (1).

- **`enforce_for_root`**\
  Hold root to it too. Without this word, root is told, and the password is taken.

- **`local_users_only`**\
  Judge only the passwords of users in `/etc/passwd`.

A rule can also have `use_authtok` (take the password of the module before and ask nothing), `try_first_pass`, `authtok_type=WORD` (a word for the question), and debug, which changes nothing.

## Limits

If there is no dictionary, dictcheck refuses each password, and says "error loading dictionary". Set it to 0 on a system without one, or name a list of words with dictpath. There is no dictionary in Wonderland.

The original takes the names in the comment from the account of the caller, and only for the words of the dictionary check. Here they are those of the user whose password it is.

## Files

- **`/etc/security/pwquality.conf`**, **`/etc/security/pwquality.conf.d/*.conf`**\
  The settings.

- **`/var/cache/cracklib/cracklib_dict.pwd`**, **`.pwi`**, **`.hwm`**\
  The dictionary.

## Related

[pam.d(5)](pam.d.5.md), [pam\_modules(8)](pam_modules.md), [passwd(1)](passwd.md)

[Manual page](../../userland/man/pages/man5/pwquality.conf.5) · [All commands](README.md)
