#!/bin/bash
# Accept only private run roots owned by this session, on either supported stand layout.
set -euo pipefail
[[ $# == 2 && $2 =~ ^[a-z0-9][a-z0-9-]{5,31}$ ]]
root=$1
session=$2
[[ $root =~ ^/home/user/\.tmp/herdr-stand(-[a-z0-9][a-z0-9-]{0,20})?/runs/run-$session$ || $root =~ ^/home/user/\.tmp/pi-worker/n/[a-f0-9]{8}/s/runs/run-$session$ ]]
