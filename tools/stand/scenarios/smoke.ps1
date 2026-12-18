# The release smoke uses a real Pi and the stand's local scripted model.
$script:SeedQuota = $false
$script:SmokeChecks = [ordered]@{}

function Smoke-Assert([string]$name, [bool]$condition) {
    $script:SmokeChecks[$name] = $condition
    Save-Json 'checks.json' $script:SmokeChecks
    if (!$condition) { throw "Smoke check failed: $name" }
}

function Seed-Fixture {
    $script:realPi = Prepare-RealPi
    # The Windows App sees the run's WSL Core as This computer, not as an SSH peer.
    $wrapper = "#!/bin/sh`nexport HC_SESSION='$Id' HC_SOCKET='$wslRoot/runtime/core.sock' HC_NO_AUTOSTART=1 XDG_RUNTIME_DIR='$wslRoot/runtime'`nexec '$wslRoot/core/herdr-core' `"`$@`"`n"
    Write-WslFixtureFile "$wslRoot/core/app-core" $wrapper
    $null = Invoke-RealPiGuest @('/bin/chmod','u+x',"$wslRoot/core/app-core")
}

function Get-HomeShared { @{} }
function Get-SelectedTab { $script:targets.smoke.tab }
function Smoke-Record { Core-Rpc 'terminal.get' @{terminal=$script:targets.smoke.address} }

function Assert-SmokeRenderLog {
    foreach ($name in @('render-errors.log.1', 'render-errors.log')) {
        $path = Join-Path $appHome $name
        if (!(Test-Path -LiteralPath $path)) { continue }
        foreach ($line in [IO.File]::ReadAllLines($path)) {
            if (!$line.Trim()) { continue }
            $failure = $line | ConvertFrom-Json
            if ($failure.app_uptime_ms -le 60000) {
                throw "Mod $($failure.mod_id) render error: $($failure.message_text)"
            }
        }
    }
}

function Watch-SmokeMods {
    # Status exposes load/manifest/link notices; render failures are persisted even
    # when their in-app banner disappears before the next status query.
    $deadline = $script:Stand.Process.StartTime.ToUniversalTime().AddSeconds(60)
    do {
        $status = Get-AppStatus
        if ($status.layout -cne 'personal') { throw "Expected personal layout, got $($status.layout)" }
        if (@($status.errors).Count -ne 0) { throw "App notices: $($status.errors -join '; ')" }
        Assert-SmokeRenderLog
        if ([DateTime]::UtcNow -lt $deadline) { Start-Sleep -Milliseconds 500 }
    } while ([DateTime]::UtcNow -lt $deadline)
    Assert-SmokeRenderLog
    Smoke-Assert 'personal-layout-without-mod-errors-first-60s' $true
}

function Invoke-Scenario {
    Prepare-Home 'smoke'
    try { $null = Start-FixtureApp 'smoke' }
    catch {
        Assert-SmokeRenderLog
        $path = Join-Path $root 'app-startup-error.json'
        if (Test-Path -LiteralPath $path) {
            $startup = Read-Json $path
            if (@($startup.status.errors).Count -gt 0) { throw "App startup notices: $($startup.status.errors -join '; ')" }
        }
        throw
    }
    Watch-SmokeMods

    $install = Wait-For 'App-managed Pi integration' {
        $value = (Invoke-AppDo 'workflow.models' @{}).installation
        if ($value.state -eq 'error') { throw $value.error }
        if ($value.state -eq 'ready') { $value }
    } 45
    Smoke-Assert 'integration-in-private-agent' ($install.path -ceq "$wslRoot/profile/agent/extensions/herdr-orchestration")

    $labels = @{$fixtureTag=$Id; 'fixture.slot'='smoke'; 'herdr.seen'='0';
        'herdr.space'='sp-smoke'; 'herdr.tab'='tb-smoke'}
    $started = [Diagnostics.Stopwatch]::StartNew()
    $created = Core-Rpc 'terminal.run' @{on=$peerName; cwd=$realPi.work; name='smoke'; keep=$true;
        no_parent=$true; no_notify=$true; labels=$labels;
        argv=@($realPi.pi,$realPi.cli,'--offline','--session',$realPi.sessionFile,'--no-builtin-tools','--no-skills','--no-prompt-templates',
            '--provider','stand','--model',$realPi.model,'--thinking','off')}
    $script:targets.smoke = @{address=$created.address; tab='tb-smoke'}
    Save-Json 'targets.json' $script:targets
    try {
        $null = Wait-For 'real saved Pi ready' {
            $record = Smoke-Record
            if ($record.state -ceq 'live' -and $record.keep -and $record.labels.'herdr.pi') {
                $pi = $record.labels.'herdr.pi' | ConvertFrom-Json
                if ($pi.session -ceq $realPi.session -and $pi.pid -eq $record.pid -and $record.status.state -eq 'idle') { $record }
            }
        } 60
    } finally {
        Save-Json 'smoke-pi-record.json' (Smoke-Record)
        try { Save-Json 'smoke-pi-screen.json' (Core-Json @('read',$created.address,'--lines','100')) } catch { Save-Json 'smoke-read-error.json' @{error="$_"} }
    }
    $started.Stop()
    $script:agentStartups = @(@{slot='smoke'; side='wsl'; seconds=$started.Elapsed.TotalSeconds})
    Save-Json 'agent-startup.json' $script:agentStartups
    Select-Fixture
    $null = Wait-UiElement @{label='Stand smoke'; role='tree_item'} 'present' 15000
    Smoke-Assert 'sidebar-row' ($null -ne (Get-UiElement @{label='Stand smoke'; role='tree_item'}))

    $f = $script:realPi
    $null = Invoke-RealPiGuest @($f.node,$f.verifier,$f.sessionFile,$f.markerId,'no')
    $null = Invoke-AppDo 'ui.key' @{text='Send the lantern'; settle_ms=200}
    Send-StandKeys 'enter' 200
    $null = Wait-For 'one complete scripted Pi turn' {
        if ((Smoke-Record).state -cne 'live') { throw 'Pi stopped during the scripted turn' }
        try {
            $null = Invoke-RealPiGuest @($f.node,$f.verifier,$f.sessionFile,$f.markerId,'yes')
            (Smoke-Record).status.state -in @('idle','done')
        } catch { $false }
    } 90
    Smoke-Assert 'one-complete-saved-turn' $true
    Save-Json 'smoke-result.json' @{result='pass'; terminal=$targets.smoke.address; session=$realPi.session; checks=$script:SmokeChecks}
}
