#!/bin/bash
# Powers this VM off after a period without requests to the model. It runs every minute
# on the VM, so it works while the dashboard is closed.
set -euo pipefail
state=${LLMD_STATE:-/var/lib/llmd}
run=${LLMD_RUN:-/run/llmd}
limit=$(curl -fsS --max-time 5 -H 'Metadata-Flavor: Google' \
  http://metadata.google.internal/computeMetadata/v1/instance/attributes/llmd-idle) || exit 0
if [[ ! "$limit" =~ ^[1-9][0-9]*$ ]]; then exit 0; fi
mkdir -p "$run"
# /run is empty after a boot, so counting starts again then.
if [[ ! -e "$run/active" ]]; then touch "$run/active"; fi
# Setup holds the lock. An open connection to the model is an answer in progress.
if ! flock -n "$run/setup" true || [[ -n "$(ss -Htn state established '( dport = :11434 )')" ]]; then
  touch "$run/active"
  exit 0
fi
last=$(stat -c %Y "$run/active")
used=$(stat -c %Y "$state/requests" 2>/dev/null || echo 0)
if ((used > last)); then last=$used; fi
if (($(date +%s) - last >= limit)); then
  echo "No requests for $limit seconds. Powering off."
  systemctl poweroff
fi
