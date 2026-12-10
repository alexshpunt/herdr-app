#!/bin/bash
# Run inside native-check with the stand commit and bundle environment set.
set -euo pipefail

main() {
    local src
    src=$(cd -- "$(dirname -- "$0")" && pwd -P)
    bash "$src/stand.sh" install
    if bash "$src/stand.sh" run preflight-missing smoke missing; then
        echo 'A missing plugins archive must fail' >&2
        exit 1
    fi
    jq -e --arg app "$HERDR_STAND_APP_COMMIT" --arg core "$HERDR_STAND_CORE_COMMIT" \
        '.code != 0 and .stage == "prepare" and .app.commit == $app and .core.commit == $core and has("requestedSnapshot")' \
        "$PI_NATIVE_RESULT_DIR/stand/result.json" >/dev/null
}

main "$@"
