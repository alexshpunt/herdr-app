#!/bin/bash
# Herdr App stand on ZinPC (LPT-2304): runs a throwaway App through its test surface on a private desktop of the
# machine runner (LPT-2292, windows-desktops/scripts/private-desktop.sh). It takes no desktop lock and is safe to run
# next to other agents' stands; start it as an admission job (PI_WORKER_MEM, PI_WORKER_WINDOWS_MEM) so the
# machine's memory is accounted for.
#
#   stand.sh install                              copy these scripts into the stand home (WSL and Windows side)
#   stand.sh plugins NAME COMMIT [REPO]           pin a herdr-app-plugins commit as plugins/NAME.tar.gz + .archive.json
#   stand.sh run RUN_ID SCENARIO PLUGINS_NAME     run a discovered scenario; RUN_ID is lowercase letters,
#                                                 digits and dashes, 6-32 characters, "-light" in it picks the light theme
#   stand.sh stop RUN_ID                          refuse unsafe recovery; identify the native job and its result archive
#
# Run folders: Windows C:\Users\user\.tmp\herdr-stand\runs\run-RUN_ID (frames, JSON) and WSL
# /home/user/.tmp/herdr-stand/runs/run-RUN_ID (the WSL Core's world); <run>.worker.json and <run>.result.json sit in
# runs\. Exit code 0 means the worker passed every check.
set -euo pipefail
umask 077

src=$(cd -- "$(dirname -- "$0")" && pwd -P)
# shellcheck source=profile/fixture-marker.sh
source "$src/profile/fixture-marker.sh"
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
fi
ps=/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe
pd=${PI_NATIVE_DESKTOP_TOOL:-${PRIVATE_DESKTOP_SH:-/home/user/.pi/dev/pi/native-runner/scripts/private-desktop.sh}}
files=(Stand.ps1 Fixture.ps1 worker.ps1 fixture-wsl.sh TypographyProbe.js TypographyObserver.js TypographyFrameControls.js VirtualFollowProbe.js)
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

check_run_id() { [[ $1 =~ ^[a-z0-9][a-z0-9-]{5,31}$ ]] || die "invalid run ID"; }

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
    diff -qr -- "$src/../../defaults/frame/settings" "$win/scripts/typography-settings" >/dev/null ||
        die "the installed typography Settings specimen differs: run 'stand.sh install'"
}

cmd_install() {
    [[ -d $src/../../defaults/frame/settings ]] ||
        die 'missing defaults/frame/settings in staged source; add --path defaults/frame/settings to native-check'
    mkdir -p -- "$wslhome/scripts/scenarios" "$wslhome/runs" "$win/scripts/scenarios" "$win/runs" "$win/plugins"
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
    local fixture_settings="$win/scripts/typography-settings"
    # Owned stand path, replaced in full so removed modules cannot remain installed.
    rm -rf -- "$fixture_settings"
    cp -R -- "$src/../../defaults/frame/settings" "$fixture_settings"
    [[ -d ${HERDR_STAND_BUNDLES_DIR:-} ]] || die 'set HERDR_STAND_BUNDLES_DIR to the prepared Pi source bundles'
    for dest in "$wslhome/scripts" "$win/scripts"; do
        cp -r -- "$src/profile" "$src/provider" "$dest/"
        mkdir -p "$dest/bundles"
    done
    echo "installed ${#files[@]} scripts and ${#scenarios[@]} scenarios into $wslhome/scripts and $win/scripts"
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

claim_run() {
    mkdir -p -- "$wslhome/runs"
    exec {RUN_CLAIM_FD}>"$wslhome/runs/.$1.claim"
    /usr/bin/flock -n "$RUN_CLAIM_FD" || die "run ID already in progress"
}

write_teardown_receipt() {
    local phase=$1 code=$2 remaining=$3
    local stage="${PI_NATIVE_RESULT_DIR:?native result directory required}/stand" tmp
    mkdir -p -- "$stage" || return 1
    tmp=$(mktemp "$stage/.teardown.XXXXXXXX") || return 1
    if ! jq -n --arg id "$run" --arg nativeRunId "$PI_NATIVE_RUN_ID" \
        --arg nativeJobUnit "${RUN_CGROUP##*/}" --arg nativeDesktop "$PI_NATIVE_DESKTOP" --arg root "$wslhome/runs/run-$run" \
        --arg cgroup "$RUN_CGROUP" --argjson owner "$RUN_OWNER" \
        --arg pid "${RUN_FIXTURE_PID:-}" --arg start "${RUN_FIXTURE_START:-}" \
        --arg worker "${RUN_WORKER_IN_FLIGHT:-1}" --arg phase "$phase" --argjson code "$code" \
        --argjson remaining "$remaining" \
        '{runId:$id, nativeRunId:$nativeRunId, nativeJobUnit:$nativeJobUnit, nativeDesktop:$nativeDesktop, root:$root,
          cgroup:$cgroup, owner:$owner, fixturePid:$pid, fixtureStartTicks:$start,
          workerExitUnconfirmed:($worker == "1"), remaining:$remaining, phase:$phase, cleanupCode:$code}' > "$tmp"; then
        rm -f -- "$tmp"
        return 1
    fi
    mv -f -- "$tmp" "$stage/teardown.json"
}

start_fixture() {
    local scenario=$1 interrupted=0 identity='{}'
    # Do not let a signal arrive between fork and recording the child PID.
    trap 'interrupted=143' TERM
    trap 'interrupted=130' INT
    set +m
    started_core=1
    setsid bash "$wslhome/scripts/fixture-wsl.sh" "$run" serve "$scenario" >"$wslhome/runs/run-$run/core-wsl.log" 2>&1 &
    RUN_FIXTURE_PID=$!
    while [[ ! -f $wslhome/runs/run-$run/runtime/serve-ready ]]; do
        if ! kill -0 "$RUN_FIXTURE_PID" 2>/dev/null; then
            wait "$RUN_FIXTURE_PID" || true
            trap 'exit 143' TERM
            trap 'exit 130' INT
            return 98
        fi
        (( interrupted == 0 )) || break
        sleep .05
    done
    if [[ -f $wslhome/runs/run-$run/runtime/serve-ready ]] &&
       [[ $(<"$wslhome/runs/run-$run/runtime/serve-ready") == "$RUN_FIXTURE_PID" ]] &&
       identity=$(python3 "$src/profile/owned-process.py" identity "$RUN_FIXTURE_PID") &&
       [[ $(jq -r '.cgroup' <<<"$identity") == "$RUN_CGROUP" && $(jq -r '.pgid' <<<"$identity") == "$RUN_FIXTURE_PID" && $(jq -r '.ppid' <<<"$identity") == "$BASHPID" ]]; then
        RUN_FIXTURE_START=$(jq -er '.startTicks' <<<"$identity")
        write_teardown_receipt running 98 'null' || interrupted=98
        if (( interrupted == 0 )); then
            : > "$wslhome/runs/run-$run/runtime/serve-go"
        fi
    else
        interrupted=98
    fi
    trap 'exit 143' TERM
    trap 'exit 130' INT
    (( interrupted == 0 )) || return "$interrupted"
}

cmd_stop() {
    check_run_id "${1:?run ID required}"
    echo "stand: cannot safely stop $1 from its run ID alone" >&2
    echo 'stand: find the native-check launch receipt and its stand/teardown.json result; match their owner, job, desktop and cgroup' >&2
    echo 'stand: the job owner may cancel that exact pi-job-JOB_ID using the native runner procedure; do not infer JOB_ID from RUN_ID' >&2
    echo 'stand: after the job ends, inspect that exact desktop and fixture executable; absence of the desktop alone does not prove process exit' >&2
    echo 'stand: if identity, result archive or process absence is uncertain, retain the evidence and escalate; do not signal a guessed PID' >&2
    return 98
}

# private-desktop returns the canonical name, even when called with a bare name.
worker_join_confirmed() {
    local desktop=$1 response=$2 receipt=$3 run_id=$4 owner=$5
    [[ $desktop == pd-* ]] || desktop="pd-$desktop"
    jq -e --arg desktop "$desktop" --arg run "$run_id" --arg owner "$owner" --slurpfile worker "$receipt" '
        ($worker | length) == 1 and
        .ok == true and .desktop == $desktop and .owner == $owner and
        .timedOut == false and .exitCode == 0 and
        (.pid | type == "number" and . > 0 and floor == .) and
        .pid == $worker[0].pid and $worker[0].id == $run and $worker[0].desktop == $desktop and
        $worker[0].stage == "complete" and $worker[0].jobActiveProcesses == 1
    ' <<<"$response" >/dev/null
}

cmd_run() {
    run=${1:?run ID required}   # global: the EXIT trap reads it
    local scenario=${2:?scenario required} plugins=${3:?plugins name required}
    check_run_id "$run"
    [[ $scenario =~ ^[a-z0-9][a-z0-9-]{0,31}$ ]] || die "invalid scenario name"
    [[ " ${scenarios[*]} " == *" $scenario "* ]] || die "unknown scenario"
    [[ $(hostname) == ZinPC && $(id -un) == user ]] || die 'the stand is pinned to ZinPC'
    [[ -n ${PI_NATIVE_RUN_ID:-} && -n ${PI_NATIVE_RESULT_DIR:-} && -n ${PI_NATIVE_DESKTOP:-} && -n ${PI_NATIVE_WSL_TMP:-} && -n ${PI_SNAPSHOT_CACHE:-} && -n ${HERDR_STAND_APP_COMMIT:-} && -n ${HERDR_STAND_CORE_COMMIT:-} ]] || die 'run inside native-check with HERDR_STAND_APP_COMMIT and HERDR_STAND_CORE_COMMIT'
    [[ $PI_NATIVE_DESKTOP =~ ^[a-z0-9][a-z0-9-]{1,56}$ ]] || die 'invalid native desktop identity'
    [[ $plugins =~ ^[a-z0-9-]{1,32}$ ]] || die "invalid plugins name"
    local runs="$win/runs" root="$wslhome/runs/run-$run" owner_pid=$BASHPID
    claim_run "$run"
    RUN_OWNER=$(python3 "$src/profile/owned-process.py" identity "$owner_pid")
    RUN_CGROUP=$(jq -er '.cgroup' <<<"$RUN_OWNER")
    [[ $RUN_CGROUP =~ /pi-job-[a-z0-9-]+\.service$ ]] || die 'native job cgroup not identified'
    # Never overwrite an earlier run's result, even if a run ID is reused.
    local f
    for f in "$runs/$run.result.json" "$runs/$run.worker.json" "$runs/run-$run" "$root"; do
        [[ ! -e $f ]] || die "run ID already used"
    done
    mkdir -p -- "$runs"
    RUN_STARTED=$SECONDS
    RUN_SCENARIO=$scenario
    RUN_PLUGINS=$plugins
    RUN_RESULTS=$runs
    started_core=0
    trap 'cleanup "$run"' EXIT
    trap 'exit 143' TERM
    trap 'exit 130' INT
    [[ -x $pd ]] || die "no private-desktop.sh at $pd (set PRIVATE_DESKTOP_SH)"
    check_installed
    # Refresh the scripts used by this run, rather than silently retaining an older install.
    for dest in "$wslhome/scripts" "$win/scripts"; do
        cp -r -- "$src/profile/." "$dest/profile/"
        cp -r -- "$src/provider/." "$dest/provider/"
        cp -- "$src/scenarios/$scenario.provider.json" "$dest/scenarios/$scenario.provider.json"
    done
    [[ -f $win/plugins/$plugins.tar.gz && -f $win/plugins/$plugins.archive.json ]] || die "no plugins archive $plugins: run stand.sh plugins"
    printf '%s  %s\n' "$(jq -er '.sha256' "$win/plugins/$plugins.archive.json")" "$win/plugins/$plugins.tar.gz" | sha256sum --status -c - || die 'plugins archive does not match its pin'
    [[ -f '/mnt/c/Program Files/nodejs/node.exe' ]] || die 'Node.js is missing on Windows'
    printf 'stand run %s (%s) preparing %s\n' "$run" "$scenario" "$(date -u +%FT%TZ)"
    mkdir -p -- "$runs/run-$run" "$root/core"
    stage_fixture_marker
    local cache_started=$SECONDS app_snapshot core_snapshot app_revision app_build core_windows core_linux
    if [[ -n ${HERDR_STAND_APP_DIR:-}${HERDR_STAND_CORE_WINDOWS_DIR:-}${HERDR_STAND_CORE_LINUX_DIR:-} ]]; then
        [[ -n ${HERDR_STAND_APP_DIR:-} && -n ${HERDR_STAND_CORE_WINDOWS_DIR:-} && -n ${HERDR_STAND_CORE_LINUX_DIR:-} ]] || die 'supply all three staged build directories'
        [[ $(jq -er .commit "$HERDR_STAND_APP_DIR/manifest.json") == "$HERDR_STAND_APP_COMMIT" &&
           $(jq -er .commit "$HERDR_STAND_CORE_WINDOWS_DIR/manifest.json") == "$HERDR_STAND_CORE_COMMIT" &&
           $(jq -er .commit "$HERDR_STAND_CORE_LINUX_DIR/manifest.json") == "$HERDR_STAND_CORE_COMMIT" ]] || die 'staged build commit does not match the requested candidate'
        # The worker runs on Windows; put its builds on the job-owned Windows volume.
        app_build="$runs/run-$run/app-build"
        core_windows="$runs/run-$run/core-build"
        cp -R -- "$HERDR_STAND_APP_DIR" "$app_build"
        cp -R -- "$HERDR_STAND_CORE_WINDOWS_DIR" "$core_windows"
        core_linux=$HERDR_STAND_CORE_LINUX_DIR
    else
        app_snapshot=$(python3 "$PI_SNAPSHOT_CACHE" app "$HERDR_STAND_APP_COMMIT")
        core_snapshot=$(python3 "$PI_SNAPSHOT_CACHE" core "$HERDR_STAND_CORE_COMMIT")
        app_build="$app_snapshot/windows-build"
        core_windows="$core_snapshot/windows-build"
        core_linux="$core_snapshot/linux-build"
    fi
    local binary_cache_seconds=$((SECONDS-cache_started))
    # The Linux CI artifact loses its executable bit; repair a scratch copy, not the cache.
    cp -- "$core_linux/herdr-core" "$root/core/herdr-core"
    cp -- "$core_linux/manifest.json" "$root/core/manifest.json"
    chmod u+x "$root/core/herdr-core"
    app_revision=$HERDR_STAND_APP_COMMIT
    local snapshot_args=()
    if [[ -n ${HERDR_STAND_SNAPSHOT:-} ]]; then snapshot_args=(--snapshot "$HERDR_STAND_SNAPSHOT"); fi
    if [[ $scenario == smoke ]]; then snapshot_args+=(--skip-stereo-broker); fi
    python3 "$wslhome/scripts/profile/snapshot.py" create --bundles "$HERDR_STAND_BUNDLES_DIR" \
        --cache-tool "$PI_SNAPSHOT_CACHE" --windows-root "$runs/run-$run/profile" \
        --linux-root "$root/profile" --app-revision "$app_revision" \
        --session-size "${HERDR_STAND_SESSION_SIZE:-short}" --timing-file "$root/cache-timing.json" "${snapshot_args[@]}"
    RUN_CACHE_SECONDS=$(jq --argjson binary "$binary_cache_seconds" '.cacheSeconds + $binary' "$root/cache-timing.json")
    bash "$wslhome/scripts/fixture-wsl.sh" "$run" init
    RUN_WORKER_IN_FLIGHT=1
    write_teardown_receipt starting 98 'null' || die 'cannot write native ownership receipt'
    start_fixture "$scenario"
    for _ in {1..40}; do [[ -S "$root/runtime/core.sock" ]] && break; sleep .25; done
    local core_status core_pid core_observation stage
    core_status=$(bash "$wslhome/scripts/fixture-wsl.sh" "$run" status)
    core_pid=$(jq -er '.pid | select(type == "number" and . > 0 and floor == .)' <<<"$core_status")
    core_observation=$(python3 "$src/profile/owned-process.py" observe-core "$core_pid" "$RUN_FIXTURE_PID" "$RUN_CGROUP" \
        "$root/core/herdr-core" "$root/runtime/core.sock" "$root/runtime")
    jq -e '.guard | all(. == true)' <<<"$core_observation" >/dev/null || die 'WSL Core guard mismatch'
    stage="$PI_NATIVE_RESULT_DIR/stand"
    printf '%s\n' "$core_observation" > "$stage/wsl-core.json.tmp"
    mv -f -- "$stage/wsl-core.json.tmp" "$stage/wsl-core.json"
    local desktop=$PI_NATIVE_DESKTOP
    local pdexe worker status=0 out
    local worker_log_args=()
    if [[ -n ${HERDR_APP_LOG:-} ]]; then worker_log_args=(-AppLog "$HERDR_APP_LOG"); fi
    pdexe=$("$pd" exe)
    worker=$(wslpath -w "$win/scripts/worker.ps1")
    RUN_WORKER_IN_FLIGHT=1
    out=$("$pd" run --desktop "$desktop" --join --timeout 22m --propagate-exit \
        --stdout "$(wslpath -w "$runs/$run.stdout.txt")" --stderr "$(wslpath -w "$runs/$run.stderr.txt")" -- \
        "$(wslpath -w "$ps")" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$worker" \
        -Id "$run" -Desktop "$desktop" -Scenario "$scenario" -PluginsName "$plugins" -PdExe "$pdexe" -WslHome "$wslhome" \
        -AppBuild "$(wslpath -w "$app_build")" -CoreBuild "$(wslpath -w "$core_windows")" -PdHome "${PRIVATE_DESKTOP_HOME:-}" "${worker_log_args[@]}") || status=$?
    if (( status == 0 )) && worker_join_confirmed "$desktop" "$out" "$runs/$run.worker.json" "$run" "${PI_WORKER_OWNER:?native owner required}"; then
        RUN_WORKER_IN_FLIGHT=0
    fi
    printf '%s\n' "$out"
    local identity='{}'
    if [[ -f $runs/$run.worker.json ]]; then
        identity=$(jq '{core, app, pi, scenarioSeconds, agentStartups} | with_entries(select(.value != null))' "$runs/$run.worker.json")
    fi
    local screenshots
    screenshots=$(find "$runs/run-$run" -maxdepth 1 -name '*.png' -printf '%f\n' | sort | jq -Rsc 'split("\n") | map(select(length > 0))')
    local cache='[]' elapsed=$((SECONDS-RUN_STARTED)) start_seconds
    [[ ! -f ${PI_NATIVE_RESULT_DIR:-}/cache.json ]] || cache=$(cat "$PI_NATIVE_RESULT_DIR/cache.json")
    start_seconds=$(jq -n --argjson elapsed "$elapsed" --argjson cache "$RUN_CACHE_SECONDS" --argjson identity "$identity" '$elapsed - $cache - ($identity.scenarioSeconds // 0) | if . < 0 then 0 else . end')
    jq -n --arg id "$run" --argjson code "$status" --arg scenario "$scenario" --arg plugins "$plugins" --argjson identity "$identity" --argjson screenshots "$screenshots" --argjson cache "$cache" --argjson cacheSeconds "$RUN_CACHE_SECONDS" --argjson startSeconds "$start_seconds" --argjson totalSeconds "$elapsed" \
        '{id:$id, code:$code, scenario:$scenario, plugins:$plugins, totalSeconds:$totalSeconds, cacheSeconds:$cacheSeconds, startSeconds:$startSeconds, cache:$cache, screenshots:$screenshots} + $identity' > "$runs/$run.result.json"
    return "$status"
}

cleanup() {
    local status=$? run=$1 cleanup_failed=0 remaining='null' phase=complete code=0
    trap - EXIT
    trap '' TERM INT
    : > "$RUN_CONSOLE_DIR/cleanup-started"
    if [[ ${started_core:-0} == 1 ]]; then
        write_teardown_receipt draining 98 'null' || cleanup_failed=1
        [[ ${RUN_WORKER_IN_FLIGHT:-1} == 0 ]] || cleanup_failed=1
        if [[ -n ${RUN_FIXTURE_PID:-} && -n ${RUN_FIXTURE_START:-} ]]; then
            if python3 "$src/profile/owned-process.py" terminate "$RUN_FIXTURE_PID" "$RUN_FIXTURE_START" "$RUN_CGROUP" "$BASHPID" "$wslhome/scripts/fixture-wsl.sh"; then
                wait "$RUN_FIXTURE_PID" || true
            else
                cleanup_failed=1
            fi
            [[ ! -e $wslhome/runs/run-$run/runtime/core-stop-failed ]] || cleanup_failed=1
            remaining=$(python3 "$src/profile/owned-process.py" remaining "$RUN_FIXTURE_PID" "$RUN_CGROUP" "$wslhome/runs/run-$run/core/herdr-core") || { cleanup_failed=1; remaining=null; }
            [[ $remaining != null && $(jq 'length' <<<"$remaining") == 0 ]] || cleanup_failed=1
        else
            cleanup_failed=1
        fi
        if (( cleanup_failed )); then
            phase=uncertain code=98 status=98
        fi
        if ! write_teardown_receipt "$phase" "$code" "$remaining"; then
            echo 'stand: cannot update native ownership receipt' >&2
            cleanup_failed=1 status=98
        fi
    fi
    if [[ ! -f $RUN_RESULTS/$run.result.json ]]; then
        local cache='[]'
        [[ ! -f ${PI_NATIVE_RESULT_DIR:-}/cache.json ]] || cache=$(cat "$PI_NATIVE_RESULT_DIR/cache.json")
        jq -n --arg id "$run" --arg scenario "$RUN_SCENARIO" --arg plugins "$RUN_PLUGINS" --arg app "$HERDR_STAND_APP_COMMIT" --arg core "$HERDR_STAND_CORE_COMMIT" --argjson cache "$cache" --argjson code "$status" --argjson totalSeconds "$((SECONDS-RUN_STARTED))" \
            '{id:$id, code:$code, scenario:$scenario, plugins:$plugins, app:{commit:$app}, core:{commit:$core}, cache:$cache, totalSeconds:$totalSeconds, stage:"prepare"}' > "$RUN_RESULTS/$run.result.json"
    fi
    if (( cleanup_failed )); then
        local updated="$RUN_RESULTS/$run.result.json.tmp"
        jq '.code = 98' "$RUN_RESULTS/$run.result.json" > "$updated"
        mv -f -- "$updated" "$RUN_RESULTS/$run.result.json"
    fi
    python3 "$src/profile/result.py" "$RUN_RESULTS/$run.result.json" \
        "${HERDR_STAND_SNAPSHOT:-${HERDR_STAND_BUNDLES_DIR:-}/snapshot.json}" "$HERDR_STAND_APP_COMMIT" "$HERDR_STAND_CORE_COMMIT"
    if [[ -n ${PI_NATIVE_RESULT_DIR:-} ]]; then
        local stage="$PI_NATIVE_RESULT_DIR/stand" f
        local state_wsl="$wslhome/runs/run-$run/home/.local/state/herdr-core/$run"
        local state_win="$RUN_RESULTS/run-$run/profile/localappdata/herdr-core/$run"
        mkdir -p -- "$stage"
        [[ ! -f $wslhome/runs/run-$run/core-wsl.log ]] || cp -- "$wslhome/runs/run-$run/core-wsl.log" "$stage/core-wsl.log"
        for f in core-stop.json core-stop.log; do
            [[ ! -f $wslhome/runs/run-$run/$f ]] || cp -- "$wslhome/runs/run-$run/$f" "$stage/$f"
        done
        for f in core.log holder.log; do
            [[ ! -f $state_wsl/$f ]] || cp -- "$state_wsl/$f" "$stage/wsl-$f"
            [[ ! -f $state_win/$f ]] || cp -- "$state_win/$f" "$stage/windows-$f"
        done
        for f in "$RUN_RESULTS/run-$run"/*.stdout.log "$RUN_RESULTS/run-$run"/*.stderr.log "$RUN_RESULTS/run-$run"/*.json \
            "$RUN_RESULTS/$run.stdout.txt" "$RUN_RESULTS/$run.stderr.txt" "$RUN_RESULTS/$run.worker.json" \
            "$wslhome/runs/run-$run/provider.log"; do
            [[ ! -f $f ]] || cp -- "$f" "$stage/"
        done
        cp -- "$RUN_CONSOLE_DIR/stdout.log" "$stage/stand.stdout.log"
        cp -- "$RUN_CONSOLE_DIR/stderr.log" "$stage/stand.stderr.log"
        cp -- "$RUN_RESULTS/$run.result.json" "$stage/result.json"
        for f in "$RUN_RESULTS/run-$run"/*.png; do [[ ! -f $f ]] || cp -- "$f" "$stage/"; done
    fi
    printf 'stand run %s finished (%s), exit %s\n' "$run" "$(date -u +%FT%TZ)" "$status"
    exit "$status"
}

run_private() {
    local scratch status=0 child='' interrupted=0 monitor_was_set=0
    # Install handlers before starting the child so cancellation cannot orphan it.
    trap 'trap "" TERM INT; interrupted=143; [[ -z $child ]] || kill -TERM -- "-$child" 2>/dev/null || true' TERM
    trap 'trap "" TERM INT; interrupted=130; [[ -z $child ]] || kill -INT -- "-$child" 2>/dev/null || true' INT
    # The native worker sets TMPDIR to its job scratch outside the source tree.
    scratch=$(mktemp -d "${TMPDIR:-/tmp}/herdr-stand-console.XXXXXXXX") || return 98
    export RUN_CONSOLE_DIR=$scratch
    # A separate process group lets a timeout reach both Bash and its current
    # foreground command; cmd_run's EXIT trap then stops the fixture Core.
    [[ $- != *m* ]] || monitor_was_set=1
    set -m
    if (( interrupted )); then
        trap - TERM INT
        (( monitor_was_set )) || set +m
        rm -rf -- "$scratch"
        return "$interrupted"
    fi
    ( cmd_run "$@" ) >"$scratch/stdout.log" 2>"$scratch/stderr.log" &
    child=$!
    if (( interrupted )); then
        if (( interrupted == 143 )); then kill -TERM -- "-$child" 2>/dev/null || true
        else kill -INT -- "-$child" 2>/dev/null || true; fi
    fi
    wait "$child" || status=$?
    # A trapped signal interrupts wait before the child has finished cleanup.
    if (( interrupted )); then
        local child_status=0
        wait "$child" || child_status=$?
        if (( child_status == 98 )); then status=98; else status=$interrupted; fi
    fi
    trap - TERM INT
    (( monitor_was_set )) || set +m

    # Before cmd_run installs its cleanup trap, retain its streams here.
    if [[ ! -f $scratch/cleanup-started ]]; then
        if [[ -n ${PI_NATIVE_RESULT_DIR:-} ]]; then
            mkdir -p -- "$PI_NATIVE_RESULT_DIR/stand"
            cp -- "$scratch/stdout.log" "$PI_NATIVE_RESULT_DIR/stand/stand.stdout.log"
            cp -- "$scratch/stderr.log" "$PI_NATIVE_RESULT_DIR/stand/stand.stderr.log"
        fi
        cat -- "$scratch/stderr.log" >&2
    fi
    if (( status == 98 )); then
        printf 'stand: console evidence remains at %s until the enclosing job cleans its scratch\n' "$scratch" >&2
    else
        rm -rf -- "$scratch"
    fi
    printf 'stand run finished with exit %s\n' "$status"
    return "$status"
}

case ${1:-} in
    install) shift; cmd_install "$@" ;;
    plugins) shift; cmd_plugins "$@" ;;
    run) shift; run_private "$@" ;;
    stop) shift; cmd_stop "$@" ;;
    *) sed -n '2,19p' "$0" | sed 's/^# \{0,1\}//'; exit 64 ;;
esac
