# Snapshot diagnostics preserve dialog state without exposing the question or routing credential.
param([Parameter(Mandatory=$true)][string]$FixtureScript, [Parameter(Mandatory=$true)][string]$SmokeScript)
$ErrorActionPreference = 'Stop'
. $FixtureScript
. $SmokeScript
$root = Join-Path ([IO.Path]::GetTempPath()) ("stand-snapshot-test-" + [Guid]::NewGuid().ToString('N'))
$null = [IO.Directory]::CreateDirectory($root)
try {
    $script:targets = @{smoke=@{address='fixture/t1'}}
    $script:smokePane = 'pane-1'
    function Smoke-Record {
        @{pid=42; state='live'; status=@{state='blocked'}; labels=@{'herdr.view'='tui';
            'herdr.pi'=(@{pid=42; rpcDialog=$true; token=('x' * 64)} | ConvertTo-Json -Compress)}}
    }
    function Invoke-AppDo([string]$name, $value) {
        if ($name -ne 'agent.inspect' -or $value.terminal -ne 't1') { throw 'Unexpected inspection' }
        @{status='blocked'; inspection=@{pendingQuestion='private question content'}}
    }
    function Invoke-App([string[]]$args) {
        @{spaces=@(@{tabs=@(@{terminals=@(@{pane='pane-1'; terminal='t1'; view='gui'})})})} | ConvertTo-Json -Depth 10
    }
    Save-SmokeSwitchSnapshot 'after-return'
    $raw = [IO.File]::ReadAllText((Join-Path $root 'after-return.json'))
    $saved = $raw | ConvertFrom-Json
    if ($saved.pid -ne 42 -or $saved.state -ne 'live' -or $saved.coreStatus -ne 'blocked' -or $saved.inspectStatus -ne 'blocked' -or $saved.appView -ne 'gui' -or !$saved.appViewAvailable -or
        $saved.view -ne 'tui' -or !$saved.rpcDialog -or !$saved.pendingQuestionPresent -or
        $saved.pendingQuestionType -ne 'String' -or !$saved.inspectionAvailable) { throw 'Snapshot lost state' }
    if ($raw.Contains('private question content') -or $raw.Contains(('x' * 64))) { throw 'Snapshot contains private content' }
    function Invoke-AppDo([string]$name, $value) { throw 'Pi unavailable: private routing data must not be saved' }
    function Invoke-App([string[]]$args) {
        @{spaces=@(@{tabs=@(@{terminals=@(@{pane='pane-1'; terminal='t1'})})})} | ConvertTo-Json -Depth 10
    }
    Save-SmokeSwitchSnapshot 'inspection-failed'
    $failureRaw = [IO.File]::ReadAllText((Join-Path $root 'inspection-failed.json'))
    $failure = $failureRaw | ConvertFrom-Json
    if ($failure.inspectionAvailable -or $failure.appViewAvailable -or $null -ne $failure.pendingQuestionPresent -or
        $failure.inspectionFailure -ne 'unavailable' -or $failureRaw.Contains('private routing data')) {
        throw 'An unavailable inspection was recorded as a negative result or leaked its error'
    }
    Write-Output 'stand switch snapshot: PASS'
} finally { Remove-Item -LiteralPath $root -Recurse -Force }
