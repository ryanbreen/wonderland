echo 's/foo/bar/' | ./compile; echo foo | ./sed-bin; for s in samples/*.sed; do echo "== $s"; sed -nf par.sed < $s 2>/dev/null | md5sum; ./par.sed < $s | md5sum; done
