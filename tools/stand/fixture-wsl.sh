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
export HOME="$root/home" PI_CODING_AGENT_DIR="$root/profile/agent" PI_OFFLINE=1 HC_BIN="$core"
# Per-run tools may shadow system commands without changing the shared Pi snapshot.
export PATH="$root/bin:$(jq -er '.piBinDir' "$root/profile/receipt.json"):$PATH"

case $mode in
    init)
        mkdir -p -- "$root"/{bin,home/Workbench,home/Notes,runtime}
        ;;
    serve)
        node "$here/provider/host.mjs" "$PI_CODING_AGENT_DIR" "$here/scenarios/${3:?scenario required}.provider.json" >"$root/provider.log" 2>&1 &
        provider=$!
        trap 'kill "$provider" 2>/dev/null || true' EXIT
        for _ in {1..120}; do [[ -f $PI_CODING_AGENT_DIR/models.json ]] && break; kill -0 "$provider"; sleep .25; done
        [[ -f $PI_CODING_AGENT_DIR/models.json ]] || { echo 'WSL provider did not start' >&2; exit 1; }
        cd -- "$root/home"
        env -i HOME="$HOME" PATH="$PATH" HC_SESSION="$HC_SESSION" HC_SOCKET="$HC_SOCKET" \
            PI_CODING_AGENT_DIR="$PI_CODING_AGENT_DIR" PI_OFFLINE=1 HC_BIN="$core" "$core" serve
        ;;
    identity)
        version=$("$core" --version)
        sha256=$(sha256sum -- "$core" | cut -d ' ' -f 1)
        jq --arg version "$version" --arg sha256 "$sha256" '{commit, run_id, release, version:$version, sha256:$sha256}' "$root/core/manifest.json"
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
