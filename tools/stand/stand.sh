#!/bin/bash
# Herdr App stand on ZinPC (LPT-2304): runs a throwaway App through its test surface on a private desktop of the
# machine runner (LPT-2292, windows-desktops/scripts/private-desktop.sh). It takes no desktop lock and is safe to run
# next to other agents' stands; start it as an admission job (PI_WORKER_MEM, PI_WORKER_WINDOWS_MEM) so the
# machine's memory is accounted for.
#
#   stand.sh install                              copy these scripts into the stand home (WSL and Windows side)
#   stand.sh release DIR                          stage the App CI artifact directory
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
files=(Stand.ps1 Fixture.ps1 worker.ps1 fixture-wsl.sh TypographyProbe.js TypographyObserver.js)
die() { echo "stand: $*" >&2; exit 64; }

scenarios=()
for scenario_file in "$src"/scenarios/*.ps1; do
    [[ -f $scenario_file ]] || continue
    scenario=${scenario_file##*/}
    scenario=${scenario%.ps1}
    [[ $scenario =~ ^[a-z0-9][a-z0-9-]{0,31}$ ]] || die "invalid scenario name: $scenario"
    [[ -f $src/scenarios/$scenario.provider.json ]] || die "missing provider for scenario: $scenario"
    scenarios+=("$scenario")
done

check_run_id() { [[ $1 =~ ^[a-z0-9][a-z0-9-]{5,31}$ ]] || die "invalid run ID: $1"; }

# The installed scripts must be the ones of this checkout: a stale copy is the commonest way to test the wrong thing.
check_installed() {
    local f
    for f in "${files[@]}"; do
        cmp -s -- "$src/$f" "$win/scripts/$f" && cmp -s -- "$src/$f" "$wslhome/scripts/$f" || die "installed $f differs from the checkout: run 'stand.sh install'"
    done
    for f in "${scenarios[@]}"; do
        cmp -s -- "$src/scenarios/$f.ps1" "$win/scripts/scenarios/$f.ps1" || die "installed scenario $f differs: run 'stand.sh install'"
        cmp -s -- "$src/scenarios/$f.provider.json" "$win/scripts/scenarios/$f.provider.json" && cmp -s -- "$src/scenarios/$f.provider.json" "$wslhome/scripts/scenarios/$f.provider.json" || die "installed provider $f differs: run 'stand.sh install'"
    done
}

cmd_install() {
    mkdir -p -- "$wslhome/scripts/scenarios" "$wslhome/runs" "$win/scripts/scenarios" "$win/runs" "$win/plugins" "$win/release"
    local f
    for f in "${files[@]}"; do
        install -m 755 -- "$src/$f" "$wslhome/scripts/$f"
        install -m 644 -- "$src/$f" "$win/scripts/$f"
    done
    for f in "${scenarios[@]}"; do
        install -m 644 -- "$src/scenarios/$f.ps1" "$win/scripts/scenarios/$f.ps1"
        install -m 644 -- "$src/scenarios/$f.provider.json" "$win/scripts/scenarios/$f.provider.json"
        install -m 644 -- "$src/scenarios/$f.provider.json" "$wslhome/scripts/scenarios/$f.provider.json"
    done
    [[ -d ${HERDR_STAND_BUNDLES_DIR:-} ]] || die 'set HERDR_STAND_BUNDLES_DIR to the prepared Pi source bundles'
    for dest in "$wslhome/scripts" "$win/scripts"; do
        cp -r -- "$src/profile" "$src/provider" "$dest/"
        mkdir -p "$dest/bundles"
        cp -- "$HERDR_STAND_BUNDLES_DIR"/*.bundle "$HERDR_STAND_BUNDLES_DIR"/app-orchestration.tar "$HERDR_STAND_BUNDLES_DIR"/app-revision.txt "$HERDR_STAND_BUNDLES_DIR"/stereo-revision.txt "$dest/bundles/"
    done
    echo "installed ${#files[@]} scripts and ${#scenarios[@]} scenarios into $wslhome/scripts and $win/scripts"
}

cmd_release() {
    local artifact=${1:?App artifact directory required}
    mkdir -p -- "$win/release"
    cp -rL -- "$artifact/." "$win/release/"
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
    [[ $scenario =~ ^[a-z0-9][a-z0-9-]{0,31}$ ]] || die "invalid scenario name: $scenario"
    [[ " ${scenarios[*]} " == *" $scenario "* ]] || die "unknown scenario $scenario (${scenarios[*]})"
    [[ $(hostname) == ZinPC && $(id -un) == user ]] || die 'the stand is pinned to ZinPC'
    [[ -n ${HERDR_STAND_CORE_WINDOWS_DIR:-} && -n ${HERDR_STAND_CORE_LINUX_DIR:-} ]] || die 'Windows and Linux Core artifact directories are required'
    [[ -f ${HERDR_STAND_BUNDLES_DIR:-}/stereo-revision.txt ]] || die 'prepared Stereo revision is missing'
    local stereo_revision
    stereo_revision=$(<"$HERDR_STAND_BUNDLES_DIR/stereo-revision.txt")
    [[ $stereo_revision =~ ^[a-f0-9]{40}$ ]] || die 'prepared Stereo revision must be a full lowercase Git SHA'
    [[ ! ${STAND_STEREO_REVISION+x} || $STAND_STEREO_REVISION == "$stereo_revision" ]] || die 'STAND_STEREO_REVISION does not match prepared Stereo bundle'
    [[ -x $pd ]] || die "no private-desktop.sh at $pd (set PRIVATE_DESKTOP_SH)"
    check_installed
    # Refresh the scripts used by this run, rather than silently retaining an older install.
    for dest in "$wslhome/scripts" "$win/scripts"; do
        cp -r -- "$src/profile/." "$dest/profile/"
        cp -r -- "$src/provider/." "$dest/provider/"
        cp -- "$src/scenarios/$scenario.provider.json" "$dest/scenarios/$scenario.provider.json"
        cp -- "$HERDR_STAND_BUNDLES_DIR"/*.bundle "$HERDR_STAND_BUNDLES_DIR"/app-orchestration.tar "$HERDR_STAND_BUNDLES_DIR"/app-revision.txt "$HERDR_STAND_BUNDLES_DIR"/stereo-revision.txt "$dest/bundles/"
    done
    local exe="$win/release/herdr-app.exe" runs="$win/runs" root="$wslhome/runs/run-$run" unit
    unit=$(core_unit "$run")
    [[ -f $exe ]] || die 'no published App: run stand.sh release ARTIFACT_DIR'
    [[ -f $win/plugins/$plugins.tar.gz && -f $win/plugins/$plugins.archive.json ]] || die "no plugins archive $plugins: run stand.sh plugins"
    printf '%s  %s\n' "$(jq -er '.sha256' "$win/plugins/$plugins.archive.json")" "$win/plugins/$plugins.tar.gz" | sha256sum --status -c - || die 'plugins archive does not match its pin'
    [[ -f '/mnt/c/Program Files/nodejs/node.exe' ]] || die 'Node.js is missing on Windows'
    local f
    for f in "$runs/$run.result.json" "$runs/$run.worker.json" "$runs/run-$run" "$root"; do
        [[ ! -e $f ]] || die "already used: $f"
    done
    [[ $(systemctl --user show "$unit" --property=LoadState --value) == not-found ]] || die "unit $unit exists"
    RUN_STARTED=$SECONDS
    RUN_SCENARIO=$scenario
    RUN_PLUGINS=$plugins
    RUN_RESULTS=$runs
    started_core=0
    trap 'cleanup "$run"' EXIT
    trap 'exit 143' TERM
    trap 'exit 130' INT
    printf 'stand run %s (%s) preparing %s\n' "$run" "$scenario" "$(date -u +%FT%TZ)"
    mkdir -p -- "$runs/run-$run/core" "$runs/run-$run/app-build" "$root/core"
    cp -rL -- "$HERDR_STAND_CORE_WINDOWS_DIR/." "$runs/run-$run/core/"
    cp -rL -- "$HERDR_STAND_CORE_LINUX_DIR/." "$root/core/"
    chmod u+x "$root/core/herdr-core"
    cp -rL -- "$win/release/." "$runs/run-$run/app-build/"
    local app_revision
    app_revision=$(jq -er '.commit' "$win/release/manifest.json")
    python3 "$wslhome/scripts/profile/create.py" --root "$root/profile" \
        --app-source "$wslhome/scripts/bundles" --app-revision "$app_revision" --bundles "$wslhome/scripts/bundles" \
        --session-size "${HERDR_STAND_SESSION_SIZE:-short}" --stereo-revision "$stereo_revision"
    local win_profile win_create win_source win_bundles
    win_profile=$(wslpath -w "$runs/run-$run/profile")
    win_create=$(wslpath -w "$win/scripts/profile/create.py")
    win_source=$(wslpath -w "$win/scripts/bundles")
    win_bundles=$(wslpath -w "$win/scripts/bundles")
    "$ps" -NoProfile -NonInteractive -Command "& py -3 '$win_create' --root '$win_profile' --app-source '$win_source' --app-revision '$app_revision' --bundles '$win_bundles' --stereo-revision '$stereo_revision'; exit \$LASTEXITCODE" </dev/null
    bash "$wslhome/scripts/fixture-wsl.sh" "$run" init
    started_core=1
    systemd-run --user --unit="$unit" --property=RuntimeMaxSec=1380 --property=KillMode=control-group \
        /bin/bash "$wslhome/scripts/fixture-wsl.sh" "$run" serve "$scenario"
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
        -Id "$run" -Scenario "$scenario" -PluginsName "$plugins" -PdExe "$pdexe" -WslHome "$wslhome" -PdHome "${PRIVATE_DESKTOP_HOME:-}") || status=$?
    printf '%s\n' "$out"
    local identity='{}'
    if [[ -f $runs/$run.worker.json ]]; then
        identity=$(jq '{core, app, pi, scenarioSeconds, agentStartups} | with_entries(select(.value != null))' "$runs/$run.worker.json")
    fi
    local screenshots
    screenshots=$(find "$runs/run-$run" -maxdepth 1 -name '*.png' -printf '%f\n' | sort | jq -Rsc 'split("\n") | map(select(length > 0))')
    jq -n --arg id "$run" --argjson code "$status" --arg scenario "$scenario" --arg plugins "$plugins" --argjson identity "$identity" --argjson screenshots "$screenshots" --argjson totalSeconds "$((SECONDS-RUN_STARTED))" \
        '{id:$id, code:$code, scenario:$scenario, plugins:$plugins, totalSeconds:$totalSeconds, screenshots:$screenshots} + $identity' > "$runs/$run.result.json"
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
    if [[ ! -f $RUN_RESULTS/$run.result.json ]]; then
        jq -n --arg id "$run" --arg scenario "$RUN_SCENARIO" --arg plugins "$RUN_PLUGINS" --argjson code "$status" --argjson totalSeconds "$((SECONDS-RUN_STARTED))" \
            '{id:$id, code:$code, scenario:$scenario, plugins:$plugins, totalSeconds:$totalSeconds, stage:"prepare"}' > "$RUN_RESULTS/$run.result.json"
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
