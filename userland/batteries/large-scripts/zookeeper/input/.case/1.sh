export PATH=/work/.case/bin:$PATH HOSTNAME=host
bash bin/zkServer.sh; echo $?; bash bin/zkServer.sh --help; bash bin/zkServer.sh version; bash bin/zkServer.sh print-cmd; bash bin/zkServer.sh stop; echo $?; bash bin/zkServer.sh nosuch; echo $?; bash bin/zkServer.sh --config /nosuch status; echo $?
