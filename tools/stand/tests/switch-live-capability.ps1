# The switch contract is published asynchronously, after the startup diagnostic snapshot.
param([Parameter(Mandatory=$true)][string]$StandScript,
    [Parameter(Mandatory=$true)][string]$FixtureScript,
    [Parameter(Mandatory=$true)][string]$ScenarioScript)
$ErrorActionPreference = 'Stop'
. $StandScript
. $FixtureScript
function Invoke-AppDo {}
function Prepare-Home {}
. $ScenarioScript
$root = Join-Path ([IO.Path]::GetTempPath()) ("stand-live-capability-" + [Guid]::NewGuid().ToString('N'))
$null = [IO.Directory]::CreateDirectory($root)
try {
    $Id = 'switch-current'
    # This file is deliberately stale, as in the actual startup race.
    [IO.File]::WriteAllText((Join-Path $root 'smoke-pi-record.json'), '{"pid":42,"labels":{}}')
    $script:RunSwitchSmoke = { $script:smokeOwner = 42 }
    function Save-Json($name, $value) { $script:saved[$name] = $value }
    $script:saved = @{}
    function Wait-For([string]$description, [scriptblock]$check, [int]$seconds=10) {
        Wait-StandFor $description $check 1
    }
    function Smoke-Record {
        $script:reads++
        $label = $script:labels[[Math]::Min($script:reads - 1, $script:labels.Count - 1)]
        @{pid=$script:recordPid; state=$script:recordState; labels=@{'herdr.stereo.switch'=$label}}
    }
    $script:recordPid = 42
    $script:recordState = 'live'
    $script:reads = 0
    $script:labels = @('', '{"pid":99,"contract":1}', '{"pid":42,"contract":1}')
    Invoke-Scenario
    $evidence = $script:saved['switch-contract-live-record.json']
    if ($script:reads -ne 3 -or !$script:SmokeChecks['current-pi-published-switch-contract'] -or
        $evidence.pid -ne 42 -or ($evidence.labels.'herdr.stereo.switch' | ConvertFrom-Json).contract -ne 1) {
        throw 'Scenario did not wait for the live matching contract'
    }
    foreach ($invalid in @('', '{"pid":99,"contract":1}', '{"pid":42,"contract":2}')) {
        $script:reads = 0
        $script:labels = @($invalid)
        $failed = $false
        try { Invoke-Scenario } catch { $failed = $true }
        if (!$failed -or $script:reads -lt 2 -or $script:saved['checks.json']['current-pi-published-switch-contract'] -ne $false) {
            throw 'Scenario accepted a missing or mismatched contract or failed to record it'
        }
    }
    foreach ($case in @(@{pid=99; state='live'}, @{pid=42; state='exited'})) {
        $script:recordPid = $case.pid
        $script:recordState = $case.state
        $script:labels = @('{"pid":42,"contract":1}')
        $script:reads = 0
        $failed = $false
        try { Invoke-Scenario } catch { $failed = $true }
        if (!$failed -or $script:reads -ne 1) { throw 'Scenario did not reject a changed or stopped Pi' }
    }
    Write-Output 'stand live switch capability: PASS'
} finally { Remove-Item -LiteralPath $root -Recurse -Force }
