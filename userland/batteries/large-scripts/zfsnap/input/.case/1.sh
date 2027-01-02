export PATH=/work/.case/bin:$PATH
for s in dash bash; do $s sbin/zfsnap.sh; $s sbin/zfsnap.sh help; $s sbin/zfsnap.sh version; $s sbin/zfsnap.sh snapshot -n -v -a 2w -r tank tank/a; $s sbin/zfsnap.sh destroy -n -v -r tank; $s sbin/zfsnap.sh destroy -v tank/a; $s sbin/zfsnap.sh snapshot nosuch; $s sbin/zfsnap.sh recurseback; $s sbin/zfsnap.sh snapshot -a zz tank; echo "= $?"; done
