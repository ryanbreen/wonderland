export PATH=/work/.case/bin:$PATH HOSTNAME=host
bash bin/zkServer.sh start; bash bin/zkServer.sh start; echo $?; ls /tmp/zk; bash bin/zkServer.sh stop; echo $?; bash bin/zkServer.sh status; echo $?; bash bin/zkCleanup.sh; echo $?; bash bin/zkCli.sh -server a:1 ls /; ls logs
