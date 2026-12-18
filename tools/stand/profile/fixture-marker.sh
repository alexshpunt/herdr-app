#!/bin/bash
# Stage the validated fixture marker into the run folder after claim checks pass.
stage_fixture_marker() {
    [[ -n ${HERDR_STAND_FIXTURE_MARKER:-} ]] || return 0
    [[ -f $HERDR_STAND_FIXTURE_MARKER ]] || die 'fixture marker input is missing'
    cp -- "$HERDR_STAND_FIXTURE_MARKER" "$runs/run-$run/$scenario-input.json"
}
