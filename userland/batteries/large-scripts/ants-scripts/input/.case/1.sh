export PATH=/work/.case/bin:$PATH
export PATH=$PATH:/work/Scripts ANTSPATH=/usr/local/bin; for s in Scripts/*.sh; do echo "== $s"; bash $s; echo "= $?"; bash $s -h; echo "= $?"; bash $s -d 9 -Z; echo "= $?"; done
