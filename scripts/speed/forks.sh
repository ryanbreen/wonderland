# A script that mostly starts other programs, as build scripts do. The programs are Debian's.
i=0
while [ "$i" -lt 60 ]; do
    name=$(basename "/some/folder/file$i.c" .c)
    /usr/bin/true && kind=$(echo "$name" | cut -c1-4)
    here=$(echo "$kind$i")
    ( : )
    echo "$here"
    i=$((i + 1))
done
