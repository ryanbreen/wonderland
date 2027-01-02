export PATH=/work/.case/bin:$PATH
bash bin/kafka-topics.sh --list; bash bin/kafka-server-stop.sh; echo $?; bash bin/kafka-storage.sh random-uuid; bash bin/kafka-run-class.sh -daemon -name d org.x.Main; sleep 0.3; ls logs; cat logs/*.out
