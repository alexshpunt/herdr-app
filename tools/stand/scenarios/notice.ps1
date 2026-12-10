# Real Pi notifications in Stereo GUI v2, using the stand's synthetic session.
# Run IDs contain -w280 or -w520; -light selects Paper, otherwise Ink.
. (Join-Path $workspace 'scenarios/smoke.ps1')

function Get-NoticeSwitchDiagnostic {
    $record = Smoke-Record
    $pi = if ($record.labels.'herdr.pi') { $record.labels.'herdr.pi' | ConvertFrom-Json } else { $null }
    @{state=$record.state; pid=$record.pid; view=$record.labels.'herdr.view';
        rpcPresent=[bool]$record.labels.'herdr.rpc'; transition=[bool]$record.labels.'herdr.rpc.transition';
        rpcError=[bool]$record.labels.'herdr.rpc.error'; piPid=$pi.pid;
        targetPresent=[bool]$record.labels.'pierdr.target'; bridgePresent=[bool]$record.labels.'herdr.stereo.bridge';
        sessionMatches=($null -ne $pi -and $pi.session -ceq $realPi.session)}
}

function Invoke-Scenario {
    if ($Id -notmatch '-w(280|520)(-|$)') { throw 'Run ID must include -w280 or -w520' }
    $activityWidth = [int]$Matches[1]
    $script:appHome = Join-Path $root 'app-smoke'
    $envMap.HERDR_APP_HOME = $script:appHome
    Prepare-Home 'smoke'
    $null = Start-FixtureApp 'notice'
    $null = Invoke-AppDo 'app.test_scale' @{factor=1.5}
    # Leave room for the pane chrome as well as the minimum Chat and requested Activity widths.
    $clientWidth = if ($activityWidth -eq 280) { 1370 } else { 1730 }
    $null = Invoke-AppDo 'window.resize' @{width=$clientWidth; height=1100}

    $install = Wait-For 'App-managed Pi integration' {
        $value = (Invoke-AppDo 'workflow.models' @{}).installation
        if ($value.state -eq 'error') { throw $value.error }
        if ($value.state -eq 'ready') { $value }
    } 45
    Smoke-Assert 'integration-in-private-agent' ($install.path -ceq "$wslRoot/profile/agent/extensions/herdr-orchestration")
    $profile = Get-WslReceipt
    $revision = $profile.curated.'pi-stereo-view'.revision
    if ($revision -cnotmatch '^[a-f0-9]{40}$') { throw 'Invalid Stereo revision in profile receipt' }
    $extension = "$wslRoot/profile/notice-fixture.ts"
    $fixture = @'
export default function(pi) {
  pi.registerCommand('fixture-notices', {
    description: 'Emit the notice samples',
    async handler(_args, ctx) {
      ctx.ui.notify('Compacted session trimmed: 36.5 MB \u2192 10.3 MB', 'info');
      ctx.ui.notify('.env is world-readable', 'warning');
      ctx.ui.notify('Linear token expired', 'error');
    },
  });
}
'@
    Write-WslFixtureFile $extension $fixture

    $labels = @{$fixtureTag=$Id; 'fixture.slot'='smoke'; 'herdr.seen'='0';
        'herdr.space'='sp-smoke'; 'herdr.tab'='tb-smoke'}
    $started = [Diagnostics.Stopwatch]::StartNew()
    $created = Core-Rpc 'terminal.run' @{on=$peerName; cwd=$realPi.work; name='notice'; keep=$true;
        no_parent=$true; no_notify=$true; labels=$labels;
        argv=@($realPi.pi,$realPi.cli,'--offline','--session',$realPi.sessionFile,'--no-builtin-tools',
            '--no-skills','--no-prompt-templates','--provider','stand','--model',$realPi.model,
            '--thinking','off','--extension',$extension)}
    $script:targets.smoke = @{address=$created.address; tab='tb-smoke'}
    Save-Json 'targets.json' $script:targets
    $original = Wait-For 'real Pi on synthetic session' {
        $record = Smoke-Record
        if ($record.state -ceq 'live' -and $record.keep -and $record.labels.'herdr.pi') {
            $pi = $record.labels.'herdr.pi' | ConvertFrom-Json
            if ($pi.rpcCapable -eq 1 -and $pi.inspect -eq 1 -and $pi.session -ceq $realPi.session -and $pi.pid -eq $record.pid) { $record }
        }
    } 60
    $script:smokeOwner = $original.pid
    $started.Stop()
    Save-Json 'notice-pi-startup.json' @{seconds=$started.Elapsed.TotalSeconds; terminal=(Get-NoticeSwitchDiagnostic)}
    Select-Fixture
    $placement = Wait-For 'synthetic Pi pane' {
        $world = Invoke-App @('ls') | ConvertFrom-Json
        $terms = @($world.spaces | ForEach-Object { $_.tabs } | ForEach-Object { $_.terminals } |
            Where-Object { $_.terminal -ceq ($created.address.Split('/')[-1]) })
        if ($terms.Count -eq 1) { $terms[0] }
    } 25
    $script:smokePane = $placement.pane
    $null = Wait-SmokeView 'tui'

    # The split is keyed by pane and is read when the App starts.
    $null = Stop-StandApp
    $sharedPath = Join-Path $appHome 'shared.json'
    $shared = Read-Json $sharedPath
    $splitKey = "stereo-view.rpc-split.v1:$($placement.pane)"
    $split = @{open=$true; lastActivityWidth=$activityWidth} | ConvertTo-Json -Compress
    $shared | Add-Member -NotePropertyName $splitKey -NotePropertyValue $split -Force
    [IO.File]::WriteAllText($sharedPath, ($shared | ConvertTo-Json -Depth 50), $utf8)
    $null = Start-FixtureApp 'notice-restart'
    $null = Invoke-AppDo 'app.test_scale' @{factor=1.5}
    $null = Invoke-AppDo 'window.resize' @{width=$clientWidth; height=1100}
    Set-SidebarWidth 240
    Select-Fixture
    # The App can report an unknown outcome while a long-history switch is still in flight.
    # Inspect the original terminal before continuing; never issue the switch again blindly.
    Save-SmokeSwitchSnapshot 'notice-before-gui'
    try {
        $null = Invoke-AppDo 'pane.view' @{pane=$smokePane; view='gui-v2'} 120000
    } catch {
        $switchError = "$_"
        Save-SmokeSwitchSnapshot 'notice-gui-failed'
        Save-Json 'notice-switch-error.json' @{error=$switchError; terminal=(Get-NoticeSwitchDiagnostic)}
        try { Save-Json 'notice-pi-screen.json' (Core-Json @('read',$created.address,'--lines','100')) } catch { }
        try { $null = Save-StandShot 'notice-switch-unknown' } catch { }
        if ($switchError -notmatch '"outcome"\s*:\s*"unknown"') { throw }
    }
    try {
        $null = Wait-SmokeView 'gui-v2' 120
    } catch {
        Save-SmokeSwitchSnapshot 'notice-gui-final'
        Save-Json 'notice-switch-final.json' @{error="$_"; terminal=(Get-NoticeSwitchDiagnostic)}
        try { $null = Save-StandShot 'notice-switch-final-frame' } catch { }
        throw
    }
    $activity = Wait-For 'Activity viewport' {
        $matches = @((Invoke-AppDo 'ui.find' @{role='list'; label='Activity history'}).matches)
        if ($matches.Count -eq 1) { $matches[0] }
    } 20
    $window = Invoke-AppDo 'window.state' @{}
    $actualActivity = $activity.bounds.width / $window.scale
    Save-Json 'notice-activity-geometry.json' @{requested=$activityWidth; measured=$actualActivity; bounds=$activity.bounds; scale=$window.scale}
    $null = Save-StandShot 'notice-activity-geometry-frame'
    Smoke-Assert 'activity-width' ([Math]::Abs($actualActivity - $activityWidth) -lt 2)
    Wait-SmokeRendered 'notice-saved-history' 'Saved history marker'
    $null = Invoke-AppDo 'ui.key' @{text='/fixture-notices'; settle_ms=200}
    Send-StandKeys 'enter' 200

    $info = 'Compacted session trimmed: 36.5 MB ' + [char]0x2192 + ' 10.3 MB'
    $samples = @(
        @{severity='info'; label="Information: $info"},
        @{severity='warning'; label='Warning: .env is world-readable'},
        @{severity='error'; label='Error: Linear token expired'}
    )
    $rows = foreach ($sample in $samples) {
        Wait-For "notice $($sample.severity)" {
            $matches = @((Invoke-AppDo 'ui.find' @{role='group'; label=$sample.label}).matches)
            if ($matches.Count -eq 1) { $matches[0] }
        } 20
    }
    Smoke-Assert 'three-notice-rows' (@($rows).Count -eq 3)
    $first = $rows[0]
    $peer = @((Invoke-AppDo 'ui.find' @{role='button'; label='Copy Pi reply'}).matches |
        Where-Object { $_.center.y -lt $first.bounds.y } |
        Sort-Object { [Math]::Abs($_.center.y - $first.bounds.y) } | Select-Object -First 1)
    Smoke-Assert 'peer-copy-above-notice' ($peer.Count -eq 1)
    Save-Json 'notice-geometry.json' @{activityWidth=$activityWidth; peerCopy=$peer[0].bounds;
        notices=@($rows | ForEach-Object { $_.bounds }); window=(Invoke-AppDo 'window.state' @{}); revision=$revision}

    $null = Invoke-AppDo 'ui.pointer' @{action='move'; x=12; y=70; settle_ms=800}
    $null = Save-StandShot 'notice-rest'
    $null = Invoke-AppDo 'ui.pointer' @{action='move'; x=$peer[0].center.x; y=$peer[0].center.y; settle_ms=1200}
    $null = Save-StandShot 'notice-peer-hover'
    foreach ($index in 0..2) {
        $row = $rows[$index]
        $null = Invoke-AppDo 'ui.pointer' @{action='move'; x=$row.center.x; y=$row.center.y; settle_ms=800}
        $copy = @((Invoke-AppDo 'ui.find' @{role='button'; label='Copy notice'}).matches | Where-Object {
            $_.center.x -ge $row.bounds.x -and $_.center.x -le ($row.bounds.x + $row.bounds.width) -and
            $_.center.y -ge $row.bounds.y -and $_.center.y -le ($row.bounds.y + $row.bounds.height)
        })
        if ($copy.Count -ne 1) { throw "Expected one Copy control for $($samples[$index].severity)" }
        $null = Invoke-AppDo 'ui.pointer' @{action='move'; x=$copy[0].center.x; y=$copy[0].center.y; settle_ms=1200}
        $null = Save-StandShot "notice-$($samples[$index].severity)-hover"
    }
    $null = Stop-StandApp
    $null = Start-FixtureApp 'notice-replay'
    Select-Fixture
    $null = Wait-SmokeView 'gui-v2'
    foreach ($sample in $samples) {
        $null = Wait-For "replayed $($sample.severity)" {
            $match = @((Invoke-AppDo 'ui.find' @{role='group'; label=$sample.label}).matches)
            if ($match.Count -eq 1) { $true }
        } 20
    }
    Smoke-Assert 'notices-survive-app-remount' $true
    Save-Json 'notice-result.json' @{result='pass'; revision=$revision; activityWidth=$activityWidth; checks=$script:SmokeChecks}
}
