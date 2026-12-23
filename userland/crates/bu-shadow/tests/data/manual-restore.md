# Restore the account files by hand

vipw, vigr, and the other account commands save the four files in a private
directory, `etc/.account-edit-PID`, before they publish an edit: each old file as
`original-NAME`, and a file named `publishing` that lists them with their lengths.
If the writer dies, the next command puts the saved files back. When it cannot tell
whether that is right, it refuses, changes nothing, and names the directory. Then
an administrator has to decide.

A refusal does not say that the `original-` files are good. One of them can be
the damaged file, and the database of that name can then hold the only whole
record. So do not copy them over the databases before this rehearsal. It keeps a
copy of `etc`, and tries the restore and the recovery in a second copy:

```sh
root=/                      # the root that the command was given
keep=/root/account-rescue   # a new directory, not under etc
mkdir -m 700 "$keep" && mkdir "$keep/saved" "$keep/try" &&
cp -a "$root/etc" "$keep/saved/" && cp -a "$root/etc" "$keep/try/" &&
( for copy in "$keep"/try/etc/.account-edit-*/original-*; do
    cp "$copy" "$keep/try/etc/${copy##*/original-}" || exit 1
done ) &&
pwck -r -q --root "$keep/try" && grpck -r --root "$keep/try"
```

The rehearsal passes if the last line succeeds. `pwck` runs the recovery, which
checks that each file that `publishing` lists is there with its length, and then
compares passwd with shadow. The length does not show a change that kept it. So
compare each database in `saved/etc` with the one in `try/etc`, for example with
`diff`. The restore drops what is only in `saved/etc`, and that must be no more
than the lost edit.

To go back to the files from before the lost edit, after a rehearsal that passed
and that comparison, do the same to the live files, in the same shell:

```sh
( for copy in "$root"/etc/.account-edit-*/original-*; do
    cp "$copy" "$root/etc/${copy##*/original-}" || exit 1
done ) &&
pwck -r -q --root "$root"
```

If the rehearsal failed, or the comparison shows another loss, do not run that
block. Take each database that is not whole from a known-good backup, or keep the
present one. Make the pairs consistent. Then move the private directory out of
`etc`, and remove `passwd.lock`, `shadow.lock`, `group.lock`, and `gshadow.lock`.
This is also the way to keep the present files.

Delete `/root/account-rescue` only after the accounts are right. It has password
hashes.
