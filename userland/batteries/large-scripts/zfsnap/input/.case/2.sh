export PATH=/work/.case/bin:$PATH
ls tests tests/unit; cd tests; sh run.sh 2>&1 | head -200; for t in unit/*/*.sh unit/*.sh; do [ -f $t ] && { echo "== $t"; (cd $(dirname $t); timeout 20 sh ./$(basename $t) 2>&1 | tail -30); }; done
