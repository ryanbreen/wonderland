#!/bin/bash
# Stands in for the monitor.
if [ "$1" = monitor ]; then echo "watching every $2 s"; exec sleep 60; fi
echo '{"timestamp": "2026-12-27T19:33:20Z", "swarm": {"agent_count": 3}}' > "$(dirname "$0")/../../.claude-flow/metrics/swarm-activity.json"
