#!/bin/bash
# WSL Core and the scenario's inert agents.
set -euo pipefail
id=${1:?run ID required}
mode=${2:?mode required}
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
base=${here%/scripts}
root="$base/runs/run-$id"
core="$root/core/herdr-core"
export HC_SESSION="$id" HC_SOCKET="$root/runtime/core.sock" HC_NO_AUTOSTART=1 XDG_RUNTIME_DIR="$root/runtime"
export HOME="$root/home" PI_CODING_AGENT_DIR="$root/profile/agent" PI_OFFLINE=1 HC_BIN="$core"
# Per-run tools may shadow system commands without changing the shared Pi snapshot.
export PATH="$root/bin:$(jq -er '.piBinDir' "$root/profile/receipt.json"):$PATH"

stop_serve() {
    local status=$?
    # Only the session leader signals its own group, not a possibly reused PID.
    trap - EXIT
    trap '' TERM INT
    # SIGTERM alone preserves Core holders; request their shutdown before stopping the group.
    if [[ -n ${core_pid:-} ]]; then
        "$core" --json server stop >"$root/core-stop.json" 2>"$root/core-stop.log" || : > "$root/runtime/core-stop-failed"
    fi
    kill -TERM -- "-$$" 2>/dev/null || true
    [[ -z ${core_pid:-} ]] || wait "$core_pid" 2>/dev/null || true
    [[ -z ${provider:-} ]] || wait "$provider" 2>/dev/null || true
    exit "$status"
}

case $mode in
    init)
        mkdir -p -- "$root"/{bin,home/Workbench,home/Notes,runtime}
        ;;
    serve)
        [[ $(ps -o pgid= -p "$$" | tr -d ' ') == "$$" ]] || { echo 'fixture requires its own process group' >&2; exit 98; }
        trap 'exit 143' TERM
        trap 'exit 130' INT
        trap stop_serve EXIT
        printf '%s\n' "$$" > "$root/runtime/serve-ready.tmp"
        mv -f -- "$root/runtime/serve-ready.tmp" "$root/runtime/serve-ready"
        # The owner authorizes startup only after recording and checking our identity.
        while [[ ! -f $root/runtime/serve-go ]]; do sleep .05; done
        /usr/bin/node "$here/provider/host.mjs" "$PI_CODING_AGENT_DIR" "$here/scenarios/${3:?scenario required}.provider.json" >"$root/provider.log" 2>&1 &
        provider=$!
        for _ in {1..120}; do [[ -f $PI_CODING_AGENT_DIR/models.json ]] && break; kill -0 "$provider"; sleep .25; done
        [[ -f $PI_CODING_AGENT_DIR/models.json ]] || { echo 'WSL provider did not start' >&2; exit 1; }
        cd -- "$root/home"
        env -i HOME="$HOME" PATH="$PATH" HC_SESSION="$HC_SESSION" HC_SOCKET="$HC_SOCKET" HC_NO_AUTOSTART="$HC_NO_AUTOSTART" XDG_RUNTIME_DIR="$XDG_RUNTIME_DIR" \
            PI_CODING_AGENT_DIR="$PI_CODING_AGENT_DIR" PI_OFFLINE=1 HC_BIN="$core" "$core" serve &
        core_pid=$!
        wait "$core_pid"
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
