export PATH=/work/.case/bin:$PATH
cd test; for t in stack-spec.sh shared-spec.sh ssm-spec.sh; do echo "== $t"; timeout 30 bash ./$t; echo "= $?"; done; timeout 30 bash exercise-functions.sh 2>&1 | head -200; . ../aliases; alias | head -30; . ../functions; echo "a b" | skim-stdin x; column --version >/dev/null; printf 'a b\nlong x\n' | columnise
