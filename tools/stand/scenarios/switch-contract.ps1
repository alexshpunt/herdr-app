# The run ID ends in -old for the refusal case; all other IDs test a capable pin.
# Both cases use the same synthetic Pi fixture and smoke helpers as the shared stand.
. (Join-Path $PSScriptRoot 'smoke.ps1')
$script:RunSwitchSmoke = ${function:Invoke-Scenario}
$script:OriginalAppDo = ${function:Invoke-AppDo}
$script:SwitchAttempt = 0

function Save-SwitchState([string]$name) {
    $record = Smoke-Record
    $pi = $record.labels.'herdr.pi' | ConvertFrom-Json
    $world = Invoke-App @('ls') | ConvertFrom-Json
    $panes = @($world.spaces | ForEach-Object { $_.tabs } | ForEach-Object { $_.terminals } |
        Where-Object { $_.pane -ceq $script:smokePane } | Select-Object pane,terminal,view,view_refusal)
    Save-Json "$name.json" @{rootPid=$record.pid; piPid=$pi.pid; session=$pi.session;
        rpcCapable=$pi.rpcCapable; view=$record.labels.'herdr.view';
        switchLabel=$record.labels.'herdr.stereo.switch'; panes=$panes}
}

function Invoke-AppDo([string]$Name, $Value=@{}, [int]$TimeoutMs=25000) {
    $track = $Name -ceq 'pane.view' -and $Value.view -ceq 'gui-v2' -and $script:smokeOwner
    if ($track) {
        $script:SwitchAttempt++
        Save-SwitchState "switch-$($script:SwitchAttempt)-before"
    }
    try { & $script:OriginalAppDo $Name $Value $TimeoutMs }
    catch {
        if ($track) { Save-SwitchState "switch-$($script:SwitchAttempt)-refused" }
        throw
    }
}

function Invoke-Scenario {
    if (!$Id.EndsWith('-old')) {
        & $script:RunSwitchSmoke
        $record = Get-Content -Raw (Join-Path $root 'smoke-pi-record.json') | ConvertFrom-Json
        $capability = $record.labels.'herdr.stereo.switch' | ConvertFrom-Json
        Smoke-Assert 'current-pi-published-switch-contract' ($capability.pid -eq $record.pid -and $capability.contract -eq 1)
        return
    }

    $script:appHome = Join-Path $root 'app-smoke'
    $envMap.HERDR_APP_HOME = $script:appHome
    Prepare-Home 'smoke'
    $null = Start-FixtureApp 'smoke'
    $null = Wait-For 'App-managed Pi integration' {
        $value = (Invoke-AppDo 'workflow.models' @{}).installation
        if ($value.state -eq 'error') { throw $value.error }
        if ($value.state -eq 'ready') { $value }
    } 45
    $labels = @{$fixtureTag=$Id; 'fixture.slot'='smoke'; 'herdr.seen'='0';
        'herdr.space'='sp-smoke'; 'herdr.tab'='tb-smoke'}
    $created = Core-Rpc 'terminal.run' @{on=$peerName; cwd=$realPi.work; name='smoke'; keep=$true;
        no_parent=$true; no_notify=$true; labels=$labels;
        argv=@($realPi.pi,$realPi.cli,'--offline','--session',$realPi.sessionFile,'--no-builtin-tools','--no-skills','--no-prompt-templates',
            '--provider','stand','--model',$realPi.model,'--thinking','off')}
    $script:targets.smoke = @{address=$created.address; tab='tb-smoke'}
    Save-Json 'targets.json' $script:targets
    $original = Wait-For 'real saved Pi ready' {
        $record = Smoke-Record
        if ($record.state -ceq 'live' -and $record.keep -and $record.labels.'herdr.pi') {
            $pi = $record.labels.'herdr.pi' | ConvertFrom-Json
            if ($pi.rpcCapable -eq 1 -and $pi.inspect -eq 1 -and $pi.session -ceq $realPi.session -and $pi.pid -eq $record.pid) { $record }
        }
    } 45
    $script:smokeOwner = $original.pid
    Smoke-Assert 'old-pin-has-no-switch-contract' (!$original.labels.'herdr.stereo.switch')
    Select-Fixture
    $placement = Wait-For 'real Pi pane' {
        $world = Invoke-App @('ls') | ConvertFrom-Json
        $terms = @($world.spaces | ForEach-Object { $_.tabs } | ForEach-Object { $_.terminals } |
            Where-Object { $_.terminal -ceq ($script:targets.smoke.address.Split('/')[-1]) })
        if ($terms.Count -eq 1) { $terms[0] }
    } 25
    $script:smokePane = $placement.pane
    $null = Wait-SmokeView 'tui'
    Wait-SmokeRendered 'switch-old-history' 'Saved history marker'
    $args = @{pane=$script:smokePane; view='gui-v2'} | ConvertTo-Json -Compress
    $proc = Start-StandProcess $script:Stand.Exe @('do','pane.view',$args) -Capture -InputPipe
    $stdout = $proc.StandardOutput.ReadToEndAsync()
    $stderr = $proc.StandardError.ReadToEndAsync()
    $proc.StandardInput.Close()
    if (!$proc.WaitForExit(25000)) { $proc.Kill(); throw 'Timeout requesting GUI v2' }
    $answer = $stdout.Result | ConvertFrom-Json
    Save-Json 'switch-refusal.json' $answer
    Smoke-Assert 'stale-switch-refused-with-reload-guidance' ($answer.outcome -ceq 'refused' -and $answer.code -ceq 'stereo-reload' -and $answer.reason -match '/reload')
    $null = Save-StandShot 'switch-old-refusal'
    $null = Wait-SmokeView 'tui'
    Wait-SmokeRendered 'switch-old-retained' 'Saved history marker'
    Invoke-SmokeVerifier 'no'
    Smoke-Assert 'old-pi-and-session-retained' $true
}
