# Real Pi round-trip on the private WSL Core. Prepare-RealPi reads the run's
# snapshot receipt; the configured local provider returns 'Lantern reply confirmed'.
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
    $wrapper = "#!/bin/sh`nexport HC_SESSION='$Id' HC_SOCKET='$wslRoot/runtime/core.sock'`nexec '$wslRoot/core/herdr-core' `"`$@`"`n"
    Write-WslFixtureFile "$wslRoot/core/app-core" $wrapper
    $null = Invoke-RealPiGuest @('/bin/chmod','u+x',"$wslRoot/core/app-core")
}

function Get-HomeShared { @{} }
function Get-SelectedTab { $script:targets.smoke.tab }

function Smoke-Record { Core-Rpc 'terminal.get' @{terminal=$script:targets.smoke.address} }

function Wait-SmokeView([string]$view) {
    Wait-For "real Pi in $view on the saved session" {
        $record = Smoke-Record
        if ($record.state -cne 'live' -or !$record.keep -or $record.pid -ne $script:smokeOwner) {
            throw 'The original kept Pi terminal changed or stopped'
        }
        if ($record.labels.'herdr.rpc.error') { throw "Pi view switch failed: $($record.labels.'herdr.rpc.error')" }
        if (!$record.labels.'herdr.pi' -or $record.labels.'herdr.rpc.transition') { return }
        $pi = $record.labels.'herdr.pi' | ConvertFrom-Json
        if ($pi.session -cne $script:realPi.session -or $pi.inspect -ne 1) { return }
        $reportedView = $record.labels.'herdr.view'
        if ($view -ceq 'gui-v2') {
            if ($reportedView -cne $view) { return }
            if (!$record.labels.'herdr.rpc') { return }
            $route = $record.labels.'herdr.rpc' | ConvertFrom-Json
            if ($route.owner -ne $script:smokeOwner -or $route.pid -ne $pi.pid -or
                $route.pid -eq $route.owner -or $route.session -cne $script:realPi.session) { throw 'Wrong GUI v2 writer' }
            return @{record=$record; writer=$route.pid}
        }
        if ((!$reportedView -or $reportedView -ceq 'tui') -and !$record.labels.'herdr.rpc' -and $pi.pid -eq $script:smokeOwner) { return @{record=$record; writer=$pi.pid} }
    } 45
}

# TUI and message text have no stable test-surface nodes. OCR asserts the text is
# actually rendered, while the saved PNG is retained as visual evidence.
function Wait-SmokeRendered([string]$name, [string]$marker) {
    $null = Wait-For "rendered $marker" {
        $null = Save-StandShot $name
        $png = (Invoke-RealPiGuest @('/usr/bin/wslpath','-u',(Join-Path $root "$name.png"))).Trim()
        $text = Invoke-RealPiGuest @('/usr/bin/tesseract',$png,'stdout','--psm','11')
        ($text -replace '\s+',' ') -ilike "*$marker*"
    } 30
}

function Invoke-SmokeVerifier([string]$expect) {
    $f = $script:realPi
    $null = Invoke-RealPiGuest @($f.node,$f.verifier,$f.sessionFile,$f.markerId,$expect)
}

function Send-SmokePrompt {
    # The GUI v2 handoff focuses its composer. A completed saved turn below verifies input landed there.
    $null = Invoke-AppDo 'ui.key' @{text='Send the lantern'; settle_ms=200}
    Send-StandKeys 'enter' 200
}

function Invoke-Scenario {
    $script:appHome = Join-Path $root 'app-smoke'
    $envMap.HERDR_APP_HOME = $script:appHome
    Prepare-Home 'smoke'
    $null = Start-FixtureApp 'smoke'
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
        $original = Wait-For 'real saved Pi ready' {
            $record = Smoke-Record
            if ($record.state -ceq 'live' -and $record.keep -and $record.labels.'herdr.pi') {
                $pi = $record.labels.'herdr.pi' | ConvertFrom-Json
                if ($pi.rpcCapable -eq 1 -and $pi.inspect -eq 1 -and $pi.session -ceq $realPi.session -and $pi.pid -eq $record.pid) { $record }
            }
        } 45
    } finally {
        Save-Json 'smoke-pi-record.json' (Smoke-Record)
        try { Save-Json 'smoke-pi-screen.json' (Core-Json @('read',$created.address,'--lines','100')) } catch { Save-Json 'smoke-read-error.json' @{error="$_"} }
    }
    $script:smokeOwner = $original.pid
    $started.Stop()
    $script:agentStartups = @(@{slot='smoke'; side='wsl'; seconds=$started.Elapsed.TotalSeconds})
    Save-Json 'agent-startup.json' $script:agentStartups
    Select-Fixture
    $placement = Wait-For 'real Pi pane' {
        $world = Invoke-App @('ls') | ConvertFrom-Json
        $terms = @($world.spaces | ForEach-Object { $_.tabs } | ForEach-Object { $_.terminals } |
            Where-Object { $_.terminal -ceq ($script:targets.smoke.address.Split('/')[-1]) })
        if ($terms.Count -eq 1) { $terms[0] }
    } 25
    $script:smokePane = $placement.pane
    $null = Wait-UiElement @{label='Stand smoke'; role='tree_item'} 'present' 15000
    Smoke-Assert 'sidebar-row' ($null -ne (Get-UiElement @{label='Stand smoke'; role='tree_item'}))
    $null = Wait-SmokeView 'tui'
    Wait-SmokeRendered 'smoke-tui-history' 'Saved history marker'
    Invoke-SmokeVerifier 'no'
    Smoke-Assert 'saved-history-before-turn' $true

    $null = Invoke-AppDo 'pane.view' @{pane=$script:smokePane; view='gui-v2'}
    $gui = Wait-SmokeView 'gui-v2'
    Smoke-Assert 'gui-writer-on-original-session' ($gui.writer -ne $script:smokeOwner)
    Wait-SmokeRendered 'smoke-gui-history' 'Saved history marker'
    $null = Stop-StandApp
    $null = Start-FixtureApp 'smoke-restart'
    Select-Fixture
    $null = Wait-SmokeView 'gui-v2'
    Wait-SmokeRendered 'smoke-gui-restart' 'Saved history marker'
    Smoke-Assert 'gui-history-after-app-restart' $true
    $null = Invoke-AppDo 'pane.view' @{pane=$script:smokePane; view='tui'}
    $null = Wait-SmokeView 'tui'
    Wait-SmokeRendered 'smoke-tui-reswitch' 'Saved history marker'
    Start-Sleep -Seconds 3
    $null = Invoke-AppDo 'pane.view' @{pane=$script:smokePane; view='gui-v2'}
    $null = Wait-SmokeView 'gui-v2'
    Wait-SmokeRendered 'smoke-gui-reswitch' 'Saved history marker'
    Smoke-Assert 'gui-history-after-reswitch' $true
    Send-SmokePrompt
    Wait-SmokeRendered 'smoke-gui-reply' 'reply confirmed'
    $null = Wait-For 'Pi idle after the turn' { (Smoke-Record).status.state -in @('idle','done') } 20
    Invoke-SmokeVerifier 'yes'
    Smoke-Assert 'one-complete-saved-turn' $true

    $null = Invoke-AppDo 'pane.view' @{pane=$script:smokePane; view='tui'}
    $back = Wait-SmokeView 'tui'
    $null = Invoke-AppDo 'pane.view' @{pane=$script:smokePane; view='gui-v2'}
    $again = Wait-SmokeView 'gui-v2'
    Smoke-Assert 'immediate-return-to-gui-writer' ($again.writer -ne $script:smokeOwner)
    Wait-SmokeRendered 'smoke-gui-reswitch' 'reply confirmed'
    $null = Invoke-AppDo 'pane.view' @{pane=$script:smokePane; view='tui'}
    $back = Wait-SmokeView 'tui'
    Wait-SmokeRendered 'smoke-tui-return' 'reply confirmed'
    Invoke-SmokeVerifier 'yes'
    Smoke-Assert 'returned-to-original-writer' ($back.writer -eq $script:smokeOwner)
    Save-Json 'smoke-result.json' @{result='pass'; terminal=$targets.smoke.address; pane=$script:smokePane;
        session=$realPi.session; ownerPid=$script:smokeOwner; rpcPid=$gui.writer; checks=$script:SmokeChecks}
}
