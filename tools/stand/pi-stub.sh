#!/bin/bash
set -euo pipefail
umask 077
trap 'printf "Private Pi launch guard failed at line %s\n" "$LINENO" >&2' ERR
[[ ${PI_OFFLINE:-} == 1 && ${HC_SESSION:-} =~ ^[a-z0-9][a-z0-9-]{5,31}$ ]]
root=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
bash "$root/../../scripts/fixture-path.sh" "$root" "$HC_SESSION"
[[ ${PI_CODING_AGENT_DIR:?} == "$root/agent" && ${HOME:-} == "$root/home" && ${PATH%%:*} == "$root/bin" ]]
[[ $# == 0 ]]
printf '%s\n' fixture-pi-wsl-inert

