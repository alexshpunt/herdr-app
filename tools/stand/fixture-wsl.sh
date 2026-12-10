#!/bin/bash
# Private Linux Core. No login shell, user service environment or real Pi profile.
set -euo pipefail
umask 077
id=${1:?run ID required}
mode=${2:?mode required}
[[ $id =~ ^[a-z0-9][a-z0-9-]{5,31}$ ]] || { echo 'Invalid fixture run ID' >&2; exit 64; }
here=$(cd -- "$(dirname -- "$0")" && pwd -P)
base=${here%/scripts}
[[ $base =~ ^/home/user/\.tmp/herdr-stand(-[a-z0-9][a-z0-9-]{0,20})?$ || $base =~ ^/home/user/\.tmp/pi-worker/n/[a-f0-9]{8}/s$ ]]
root="$base/runs/run-$id"
session="$id"
core="$root/core/herdr-core"
[[ -d $root/core ]] || core="/home/user/herdr-fixture-core/herdr-core"
[[ $(hostname) == ZinPC && $(id -un) == user && $here == "$base/scripts" ]]
[[ $(realpath -- "$base") == "$base" && -f $core && ! -L $core && -x $core ]]
if [[ $mode == init ]]; then
    [[ $# == 2 ]]
    if [[ $core == /home/user/herdr-fixture-core/herdr-core ]]; then
        [[ ! -e $root ]]
        [[ $(sha256sum -- "$core" | cut -d' ' -f1) == 78f903ae15c01a0933134cf0fc11998db5f82942451a41694103c3895be843f2 ]]
        mkdir -m 700 -- "$root"
    else
        [[ -d $root/core && ! -L $root && ! -e $root/home ]]
    fi
    mkdir -m 700 -- "$root"/{home,agent,bin,config,state,data,appdata,app,runtime,tmp}
    mkdir -m 700 -- "$root/home/"{Workbench,Notes}
    install -m 700 -- "$here/pi-stub.sh" "$root/bin/pi"
    ln -s -- "$core" "$root/bin/hc"
    mkdir -p -- "$root/bin/node_modules/@earendil-works/pi-coding-agent/dist"
    install -m 600 -- "$here/inert-pi.cjs" "$root/bin/node_modules/@earendil-works/pi-coding-agent/dist/cli.js"
    exit
fi
[[ -d $root && ! -L $root && -d $root/home && -x $root/bin/pi ]]
clean=(/usr/bin/env -i "HOME=$root/home" "USERPROFILE=$root/home"
    "USER=$(id -un)" "LOGNAME=$(id -un)" "PATH=$root/bin:/usr/bin:/bin" SHELL=/bin/bash
    "XDG_CONFIG_HOME=$root/config" "XDG_STATE_HOME=$root/state" "XDG_DATA_HOME=$root/data"
    "APPDATA=$root/appdata" "HERDR_APP_HOME=$root/app" "XDG_RUNTIME_DIR=$root/runtime" "TMPDIR=$root/tmp"
    "PI_CODING_AGENT_DIR=$root/agent" "HC_BIN=$root/bin/hc" PI_OFFLINE=1 DISABLE_AUTOUPDATER=1
    PI_SKIP_VERSION_CHECK=1 PI_AGENT_IDE_TEST_SKIP_GUIDE_GATE=1
    "HC_SESSION=$session" "HC_SOCKET=$root/runtime/core.sock"
    DO_NOT_TRACK=1 LANG=C.UTF-8 TERM=xterm-256color)
cd -- "$root/home"
case $mode in
    serve) [[ $# == 2 ]]; exec "${clean[@]}" "$core" serve ;;
    identity)
        [[ $# == 2 ]]
        version=$("${clean[@]}" "$core" --version)
        if [[ -f $root/core/manifest.json ]]; then
            jq --arg version "$version" '{commit, run_id, sha256:.files["herdr-core"], version:$version}' "$root/core/manifest.json"
        else
            jq -n --arg version "$version" '{commit:null, run_id:null, sha256:"78f903ae15c01a0933134cf0fc11998db5f82942451a41694103c3895be843f2", version:$version}'
        fi ;;
    connect)
        # The Windows Core appends its normal `connect` shell line. Do not execute it.
        [[ $# == 3 && $3 == *"HC_SESSION=$session"* && $3 == *'connect'* ]]
        [[ -S $root/runtime/core.sock ]]
        exec "${clean[@]}" "$core" connect ;;
    set-state)
        [[ $# == 3 && $3 =~ ^[a-z0-9]{1,12}=(idle|working|blocked)$ && -S $root/runtime/core.sock ]]
        slot=${3%%=*}
        printf '%s\n' "${3#*=}" > "$root/home/.$slot-state.tmp"
        mv -T -- "$root/home/.$slot-state.tmp" "$root/home/.$slot-state"
        ;;
    status | list | stop)
        [[ $# == 2 && -S $root/runtime/core.sock ]]
        case $mode in
            status) exec "${clean[@]}" "$core" --json server status ;;
            list) exec "${clean[@]}" "$core" --json machine ls ;;
            stop) exec "${clean[@]}" "$core" --json server stop ;;
        esac ;;
    *) echo 'Unknown fixture command' >&2; exit 64 ;;
esac


