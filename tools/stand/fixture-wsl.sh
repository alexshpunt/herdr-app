#!/bin/bash
# WSL Core and the scenario's inert agents.
set -euo pipefail
id=${1:?run ID required}
mode=${2:?mode required}
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
base=${here%/scripts}
root="$base/runs/run-$id"
core="$root/core/herdr-core"
export HC_SESSION="$id" HC_SOCKET="$root/runtime/core.sock"

case $mode in
    init)
        mkdir -p -- "$root"/{home/Workbench,home/Notes,runtime,bin/node_modules/@earendil-works/pi-coding-agent/dist}
        cp -- "$here/inert-pi.cjs" "$root/bin/node_modules/@earendil-works/pi-coding-agent/dist/cli.js"
        ;;
    serve) cd -- "$root/home"; exec "$core" serve ;;
    identity)
        version=$("$core" --version)
        jq --arg version "$version" '{commit, run_id, version:$version}' "$root/core/manifest.json"
        ;;
    connect) exec "$core" connect ;;
    set-state)
        slot=${3%%=*}
        printf '%s\n' "${3#*=}" > "$root/home/.$slot-state.tmp"
        mv -T -- "$root/home/.$slot-state.tmp" "$root/home/.$slot-state"
        ;;
    status) exec "$core" --json server status ;;
    list) exec "$core" --json machine ls ;;
    stop) exec "$core" --json server stop ;;
    *) echo 'Unknown fixture command' >&2; exit 64 ;;
esac
