export PATH=/work/.case/bin:$PATH KISS_PATH='/work/repo' KISS_ROOT='/work/root' KISS_SU='env' KISS_PROMPT='0' KISS_COLOR='0' LOGNAME=$(id -un)
./kiss; ./kiss version; ./kiss search '*a*'; ./kiss checksum a b c; cat repo/a/checksums; ./kiss b b; echo "= $?"; ./kiss i a b; ./kiss list; ./kiss list a; find root -type f | sort; cat root/var/db/kiss/installed/a/manifest
