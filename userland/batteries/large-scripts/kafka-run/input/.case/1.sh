export PATH=/work/.case/bin:$PATH
bash bin/kafka-run-class.sh; echo $?; bash bin/kafka-run-class.sh org.x.Main a 'b c'; KAFKA_DEBUG=y bash bin/kafka-run-class.sh org.x.Main; KAFKA_HEAP_OPTS=-Xmx1g JMX_PORT=99 KAFKA_JMX_OPTS= bash bin/kafka-run-class.sh -name me -loggc org.x.Main; INCLUDE_TEST_JARS=true bash bin/kafka-run-class.sh org.x.Main
