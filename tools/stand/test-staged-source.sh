#!/bin/bash
# Run inside native-check with only --path tools/stand staged.
set -euo pipefail

src=$(cd -- "$(dirname -- "$0")" && pwd -P)
[[ ! -e $src/../../defaults/frame/settings ]]
[[ -n ${PI_NATIVE_WINDOWS_TMP:-} && -n ${PI_NATIVE_WSL_TMP:-} ]]

status=0
output=$(bash "$src/stand.sh" install 2>&1) || status=$?
[[ $status == 64 ]]
[[ $output == *'defaults/frame/settings'* && $output == *'--path defaults/frame/settings'* ]]
[[ ! -e $PI_NATIVE_WINDOWS_TMP/s && ! -e $PI_NATIVE_WSL_TMP/s ]]
printf '%s\n' "$output"
