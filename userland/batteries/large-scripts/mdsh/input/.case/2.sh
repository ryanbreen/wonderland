bin/mdsh --compile mdsh.md | md5sum; bin/mdsh -c mdsh.md | bash -n; ls specs; bash -c '. bin/mdsh; mdsh-parse printf-x < a.md' ; . bin/mdsh; cb() { printf '<%s|%s|%s>\n' "$@"; }; mdsh-parse cb < a.md
