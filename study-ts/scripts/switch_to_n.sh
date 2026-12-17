#!/bin/bash
# Waits for the current Corpus A commit to finish, then runs Corpus N (.github/scripts) up to a cumulative live budget.
cd /home/user/study
until grep -q "commit e375e4bb8 done" driver.log; do sleep 10; done
pkill -f study_ts.py; sleep 1; while pgrep -f runreq.py >/dev/null; do sleep 2; done
PATH=/home/user/node24/cur/bin:$PATH CORPUS=scripts/corpus-nullish-gh.json PREFIX=N python3 -I scripts/study_ts.py /home/user/core-main/target/release/adlc-next /home/user/study/clone /home/user/study/results 52 >> driverN.log 2>&1
echo N-finished >> driverN.log
