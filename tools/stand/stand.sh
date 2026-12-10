#!/bin/bash
# Herdr App stand on ZinPC (LPT-2304): runs a throwaway App through its test surface on a private desktop of the
# machine runner (LPT-2292, windows-desktops/scripts/private-desktop.sh). It takes no desktop lock and is safe to run
# next to other agents' stands; start it as an admission job (PI_WORKER_MEM, PI_WORKER_WINDOWS_MEM) so the
# machine's memory is accounted for.
#
#   stand.sh install                              copy these scripts into the stand home (WSL and Windows side)
#   stand.sh release EXE                          publish the App build under test (with its .sha256)
#   stand.sh plugins NAME COMMIT [REPO]           pin a herdr-app-plugins commit as plugins/NAME.tar.gz + .archive.json
#   stand.sh run RUN_ID SCENARIO PLUGINS_NAME     run a scenario (states | settings | typography); RUN_ID is lowercase letters,
#                                                 digits and dashes, 6-32 characters, "-light" in it picks the light theme
#   stand.sh stop RUN_ID                          stop the run's desktop and fixture Core (for a run that was cut off)
#
# Run folders: Windows C:\Users\user\.tmp\herdr-stand\runs\run-RUN_ID (frames, JSON) and WSL
# /home/user/.tmp/herdr-stand/runs/run-RUN_ID (the WSL Core's world); <run>.worker.json and <run>.result.json sit in
# runs\. Exit code 0 means the worker passed every check.
set -euo pipefail
umask 077

src=$(cd -- "$(dirname -- "$0")" && pwd -P)
stand=herdr-stand
if [[ -n ${HERDR_STAND_INSTANCE:-} ]]; then
    [[ $HERDR_STAND_INSTANCE =~ ^[a-z0-9][a-z0-9-]{0,20}$ ]] || { echo "Invalid HERDR_STAND_INSTANCE" >&2; exit 64; }
    stand+=-$HERDR_STAND_INSTANCE
fi
wslhome=/home/user/.tmp/$stand
win=/mnt/c/Users/user/.tmp/$stand
if [[ -n ${PI_NATIVE_WINDOWS_TMP:-} || -n ${PI_NATIVE_WSL_TMP:-} ]]; then
    [[ ${PI_NATIVE_WINDOWS_TMP:-} =~ ^/mnt/c/Users/user/\.tmp/n/[a-f0-9]{8}$ && ${PI_NATIVE_WSL_TMP:-} =~ ^/home/user/\.tmp/pi-worker/n/[a-f0-9]{8}$ ]] || { echo 'Invalid native-check scratch roots' >&2; exit 64; }
    win=$PI_NATIVE_WINDOWS_TMP/s
    wslhome=$PI_NATIVE_WSL_TMP/s
    export PRIVATE_DESKTOP_HOME
    PRIVATE_DESKTOP_HOME=$(wslpath -w "$win/pd")
    export WSLENV="${WSLENV:+$WSLENV:}PRIVATE_DESKTOP_HOME"
fi
ps=/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe
pd=${PRIVATE_DESKTOP_SH:-/home/user/.pi/dev/pi/native-runner/scripts/private-desktop.sh}
files=(artifact.py fixture-path.sh Stand.ps1 Fixture.ps1 worker.ps1 probe-windows.ps1 probe-wsl.py pi-stub.cmd pi-stub.sh inert-pi.cjs inert-windows.ps1 fixture-wsl.sh TypographyProbe.js TypographyObserver.js)
scenarios=(states settings typography)

die() { echo "stand: $*" >&2; exit 64; }

check_run_id() { [[ $1 =~ ^[a-z0-9][a-z0-9-]{5,31}$ ]] || die "invalid run ID: $1"; }

# The installed scripts must be the ones of this checkout: a stale copy is the commonest way to test the wrong thing.
check_installed() {
    local f
    for f in "${files[@]}"; do
        cmp -s -- "$src/$f" "$win/scripts/$f" && cmp -s -- "$src/$f" "$wslhome/scripts/$f" || die "installed $f differs from the checkout: run 'stand.sh install'"
    done
    for f in "${scenarios[@]}"; do
        cmp -s -- "$src/scenarios/$f.ps1" "$win/scripts/scenarios/$f.ps1" || die "installed scenario $f differs: run 'stand.sh install'"
    done
}

cmd_install() {
    mkdir -p -- "$wslhome/scripts" "$wslhome/runs" "$win/scripts/scenarios" "$win/runs" "$win/plugins" "$win/release"
    local f
    for f in "${files[@]}"; do
        install -m 755 -- "$src/$f" "$wslhome/scripts/$f"
        install -m 644 -- "$src/$f" "$win/scripts/$f"
    done
    for f in "${scenarios[@]}"; do install -m 644 -- "$src/scenarios/$f.ps1" "$win/scripts/scenarios/$f.ps1"; done
    echo "installed ${#files[@]} scripts and ${#scenarios[@]} scenarios into $wslhome/scripts and $win/scripts"
}

cmd_release() {
    local exe=${1:?App exe required}
    mkdir -p -- "$win/release"
    if [[ -d $exe ]]; then
        local staged="$win/release/artifact-$BASHPID"
        python3 "$src/artifact.py" "$exe" "$staged" alexshpunt/herdr-app herdr-app.exe
        cp -- "$staged/herdr-app.exe" "$win/release/herdr-app.exe"
        rm -rf -- "$win/release/artifact"
        mv -- "$staged" "$win/release/artifact"
    else
        [[ -f $exe ]] || die "no such file: $exe"
        cp -- "$exe" "$win/release/herdr-app.exe"
        rm -rf -- "$win/release/artifact"
    fi
    printf '%s  herdr-app.exe\n' "$(sha256sum -- "$win/release/herdr-app.exe" | cut -c1-64)" > "$win/release/herdr-app.exe.sha256"
    cat "$win/release/herdr-app.exe.sha256"
}

cmd_plugins() {
    local name=${1:?name required} commit=${2:?commit required} repo=${3:-/root/dev/herdr/herdr-app-plugins}
    [[ $name =~ ^[a-z0-9-]{1,32}$ && $commit =~ ^[a-f0-9]{40}$ ]] || die 'usage: plugins NAME 40-hex-COMMIT [REPO]'
    mkdir -p -- "$win/plugins"
    # What the fixture installs into the App home. Deterministic: git archive (commit time as mtime) through gzip -n.
    git -C "$repo" cat-file -e "$commit^{commit}"
    git -C "$repo" archive --format=tar "$commit" keys.json settings.json layouts themes vendor mods | gzip -n -9 > "$win/plugins/$name.tar.gz.tmp"
    mv -f -- "$win/plugins/$name.tar.gz.tmp" "$win/plugins/$name.tar.gz"
    printf '{"commit":"%s","sha256":"%s"}' "$commit" "$(sha256sum -- "$win/plugins/$name.tar.gz" | cut -c1-64)" > "$win/plugins/$name.archive.json"
    cat "$win/plugins/$name.archive.json"; echo
}

core_unit() { echo "stand-$1.service"; }

stop_run() {
    local run=$1 unit
    unit=$(core_unit "$run")
    "$pd" stop --desktop "$run" >/dev/null 2>&1 || true
    if systemctl --user is-active --quiet "$unit" 2>/dev/null; then systemctl --user stop "$unit" || true; fi
}

cmd_stop() { check_run_id "${1:?run ID required}"; stop_run "$1"; echo "stopped $1"; }

cmd_run() {
    run=${1:?run ID required}   # global: the EXIT trap reads it
    local scenario=${2:?scenario required} plugins=${3:?plugins name required}
    check_run_id "$run"
    [[ " ${scenarios[*]} " == *" $scenario "* ]] || die "unknown scenario $scenario (${scenarios[*]})"
    [[ $(hostname) == ZinPC && $(id -un) == user ]] || die 'the stand is pinned to ZinPC'
    [[ -n ${HERDR_STAND_CORE_WINDOWS_DIR:-} ]] || die 'HERDR_STAND_CORE_WINDOWS_DIR is required: the Windows fixture Core is no longer available'
    [[ -x $pd ]] || die "no private-desktop.sh at $pd (set PRIVATE_DESKTOP_SH)"
    check_installed
    local exe="$win/release/herdr-app.exe" runs="$win/runs" root="$wslhome/runs/run-$run" unit
    unit=$(core_unit "$run")
    [[ -f $exe && -f $exe.sha256 ]] || die 'no published App: run stand.sh release EXE'
    local sha
    sha=$(cut -c1-64 "$exe.sha256")
    printf '%s  %s\n' "$sha" "$exe" | sha256sum --status -c - || die 'the published App does not match its .sha256'
    [[ -f $win/plugins/$plugins.tar.gz && -f $win/plugins/$plugins.archive.json ]] || die "no plugins archive $plugins: run stand.sh plugins"
    printf '%s  %s\n' "$(jq -er '.sha256' "$win/plugins/$plugins.archive.json")" "$win/plugins/$plugins.tar.gz" | sha256sum --status -c - || die 'plugins archive does not match its pin'
    [[ -f '/mnt/c/Program Files/nodejs/node.exe' ]] || die 'Node.js is missing on Windows'
    local f
    for f in "$runs/$run.result.json" "$runs/$run.worker.json" "$runs/run-$run" "$root"; do
        [[ ! -e $f ]] || die "already used: $f"
    done
    [[ $(systemctl --user show "$unit" --property=LoadState --value) == not-found ]] || die "unit $unit exists"
    printf 'stand run %s (%s) preparing %s\n' "$run" "$scenario" "$(date -u +%FT%TZ)"
    # Stage and verify both artifacts before launching either Core or the desktop.
    python3 "$src/artifact.py" "$HERDR_STAND_CORE_WINDOWS_DIR" "$runs/run-$run/core" alexshpunt/herdr-core herdr-core.exe
    if [[ -n ${HERDR_STAND_CORE_LINUX_DIR:-} ]]; then
        python3 "$src/artifact.py" "$HERDR_STAND_CORE_LINUX_DIR" "$root/core" alexshpunt/herdr-core herdr-core
        chmod 700 "$root/core/herdr-core"
    fi
    if [[ -d $win/release/artifact ]]; then
        python3 "$src/artifact.py" "$win/release/artifact" "$runs/run-$run/app-build" alexshpunt/herdr-app herdr-app.exe
        [[ $(sha256sum "$runs/run-$run/app-build/herdr-app.exe" | cut -c1-64) == "$sha" ]] || die 'App release changed during staging'
    else
        mkdir -- "$runs/run-$run/app-build"
        cp -- "$exe" "$runs/run-$run/app-build/herdr-app.exe"
        [[ $(sha256sum "$runs/run-$run/app-build/herdr-app.exe" | cut -c1-64) == "$sha" ]] || die 'App release changed during staging'
    fi
    printf '%s  herdr-app.exe\n' "$sha" > "$runs/run-$run/app-build/herdr-app.exe.sha256"
    started_core=0
    trap 'cleanup "$run"' EXIT
    trap 'exit 143' TERM
    trap 'exit 130' INT
    bash "$wslhome/scripts/fixture-wsl.sh" "$run" init
    started_core=1
    systemd-run --user --unit="$unit" --property=RuntimeMaxSec=1380 --property=KillMode=control-group \
        /bin/bash "$wslhome/scripts/fixture-wsl.sh" "$run" serve
    for _ in {1..40}; do [[ -S "$root/runtime/core.sock" ]] && break; sleep .25; done
    bash "$wslhome/scripts/fixture-wsl.sh" "$run" status >/dev/null
    local owner=${STAND_OWNER:-${HERDR_TERMINAL:-stand-$run}}
    local pdexe worker status=0 out
    pdexe=$("$pd" exe)
    worker=$(wslpath -w "$win/scripts/worker.ps1")
    # The worker, the fixture Cores and the App all run on desktop pd-RUN_ID, in its job; `run` waits for the worker,
    # kills the job on a timeout and stops the desktop when it is done.
    out=$("$pd" run --desktop "$run" --owner "$owner" --ttl 30m --timeout 22m --propagate-exit \
        --stdout "$(wslpath -w "$runs/$run.stdout.txt")" --stderr "$(wslpath -w "$runs/$run.stderr.txt")" -- \
        "$(wslpath -w "$ps")" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$worker" \
        -Id "$run" -Scenario "$scenario" -PluginsName "$plugins" -AppSha256 "$sha" -PdExe "$pdexe" -WslHome "$wslhome" -PdHome "${PRIVATE_DESKTOP_HOME:-}") || status=$?
    printf '%s\n' "$out"
    local identity='{}'
    if [[ -f $runs/$run.worker.json ]]; then
        identity=$(jq '{core, app} | with_entries(select(.value != null))' "$runs/$run.worker.json")
    fi
    jq -n --arg id "$run" --argjson code "$status" --arg scenario "$scenario" --arg plugins "$plugins" --arg app "$sha" --argjson identity "$identity" \
        '{id:$id, code:$code, scenario:$scenario, plugins:$plugins, appSha256:$app} + $identity' > "$runs/$run.result.json"
    return "$status"
}

cleanup() {
    local status=$? run=$1 unit
    trap - EXIT
    trap '' TERM INT
    unit=$(core_unit "$run")
    "$pd" stop --desktop "$run" >/dev/null 2>&1 || true
    if [[ ${started_core:-0} == 1 ]]; then
        until ! systemctl --user is-active --quiet "$unit" || systemctl --user stop "$unit"; do status=98; sleep 2; done
        while systemctl --user is-active --quiet "$unit"; do sleep 1; done
    fi
    printf 'stand run %s cleared (%s), exit %s\n' "$run" "$(date -u +%FT%TZ)" "$status"
    exit "$status"
}

case ${1:-} in
    install) shift; cmd_install "$@" ;;
    release) shift; cmd_release "$@" ;;
    plugins) shift; cmd_plugins "$@" ;;
    run) shift; cmd_run "$@" ;;
    stop) shift; cmd_stop "$@" ;;
    *) sed -n '2,19p' "$0" | sed 's/^# \{0,1\}//'; exit 64 ;;
esac
