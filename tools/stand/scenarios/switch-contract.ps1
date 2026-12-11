# The run ID ends in -old for the refusal case; all other IDs test a capable pin.
# Both cases use the same synthetic Pi fixture and smoke helpers as the shared stand.
. (Join-Path $PSScriptRoot 'smoke.ps1')
$script:RunSwitchSmoke = ${function:Invoke-Scenario}
$script:OriginalAppDo = ${function:Invoke-AppDo}
$script:OriginalPrepareHome = ${function:Prepare-Home}

# The LPT-2464 launcher stages mods/pierdr-pane from the selected Pierdr commit under
# $standHome/pierdr-source and writes its full commit ID to pierdr-source.revision.
# The stamp must match the stand profile receipt before this scenario uses the pane.
function Prepare-Home([string]$phase) {
    $source = Join-Path $standHome 'pierdr-source/mods/pierdr-pane'
    $stamp = Join-Path $standHome 'pierdr-source.revision'
    $profile = Read-Json (Join-Path $root 'profile/receipt.json')
    if (!(Test-Path -LiteralPath (Join-Path $source 'reload-notice.js') -PathType Leaf) -or
        !(Test-Path -LiteralPath $stamp -PathType Leaf)) {
        throw 'Missing Pierdr pane or revision stamp; stage them with the LPT-2464 launcher'
    }
    if ((Get-Content -Raw -LiteralPath $stamp).Trim() -cne $profile.pierdrRevision) {
        throw 'Pierdr source revision does not match the stand profile receipt; rerun the LPT-2464 launcher'
    }
    & $script:OriginalPrepareHome $phase
    # The GUI v1 mod grants this data directory; it must exist before its capabilities resolve.
    $null = [IO.Directory]::CreateDirectory((Join-Path $appHome 'data/stereo-view'))
    $dest = Join-Path $appHome 'mods/pierdr-pane'
    if (Test-Path -LiteralPath $dest) { throw 'Fixture unexpectedly already contains pierdr-pane' }
    Copy-Item -LiteralPath $source -Destination $dest -Recurse
    $layout = Read-Json (Join-Path $appHome 'layouts/personal.json')
    $workArea = @($layout.children | Where-Object id -ceq 'work-area')
    $workTop = @($workArea.children | Where-Object id -ceq 'work-top')
    $work = @($workTop.children | Where-Object id -ceq 'work')
    $body = @($work.children | Where-Object id -ceq 'work-body')
    $main = @($body.children | Where-Object id -ceq 'main')
    if ($workArea.Count -ne 1 -or $workTop.Count -ne 1 -or $work.Count -ne 1 -or $body.Count -ne 1 -or $main.Count -ne 1) {
        throw 'Personal layout has an unexpected pane structure'
    }
    $main[0].content.pane.header.content.mod = 'pierdr-pane'
    Save-Json "profile/home/app-$phase/layouts/personal.json" $layout
    $profile = Read-Json (Join-Path $root 'profile/receipt.json')
    Save-Json "$phase-pierdr-pane.json" @{revision=$profile.pierdrRevision;
        mainSha256=(Get-FileHash -LiteralPath (Join-Path $dest 'main.js')).Hash.ToLowerInvariant();
        noticeSha256=(Get-FileHash -LiteralPath (Join-Path $dest 'reload-notice.js')).Hash.ToLowerInvariant()}
}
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

# `working` below is the shared fixture's deterministic status extension, not a held model turn.
# Full frames and notice/button bounds let the reviewer crop the real mod without changing its rendering.
function Capture-NoticeMatrix {
    $notice = @{id="pierdr-reload-notice-$script:smokePane"}
    $action = @{id="pierdr-reload-action-$script:smokePane"}
    $dismiss = @{id="pierdr-reload-dismiss-$script:smokePane"}
    $mode = @{id="pierdr-gui-v2-$script:smokePane"}
    # A synthetic unsent draft must survive Focus Pi; the action must not submit or replace it.
    $null = Invoke-AppDo 'pane.focus' @{pane=$script:smokePane}
    $null = Invoke-AppDo 'ui.key' @{text='Unsent lantern draft'; settle_ms=250}
    Wait-SmokeRendered 'notice-draft-before' 'Unsent lantern draft'
    foreach ($width in @(1860, 980)) {
        $tag = if ($width -eq 1860) { 'wide' } else { 'narrow' }
        $null = Invoke-AppDo 'window.resize' @{width=$width; height=1020}
        $null = Wait-UiElement $notice 'stable' 15000
        $noticeElement = Get-UiElement $notice
        $expandedRows = (Smoke-Record).rows
        $null = Save-StandShot "notice-$tag-idle" @{notice=$noticeElement; rows=$expandedRows}

        $null = Invoke-UiHover $action 250
        $null = Save-StandShot "notice-$tag-action-hover" @{notice=(Get-UiElement $notice)}
        $null = Invoke-UiHover $dismiss 250
        $null = Save-StandShot "notice-$tag-dismiss-hover" @{notice=(Get-UiElement $notice)}
        $null = Invoke-UiClick $dismiss
        $null = Wait-UiElement $notice 'absent' 10000
        $restored = Wait-For 'terminal rows restored after notice dismissal' {
            $rows = (Smoke-Record).rows
            if ($rows -gt $expandedRows) { $rows }
        } 15
        $null = Save-StandShot "notice-$tag-dismissed" @{mode=(Get-UiElement $mode); rows=$restored}
        $null = Invoke-UiClick $mode
        $null = Wait-UiElement $notice 'stable' 10000
        $null = Wait-For 'terminal rows reduced when notice returns' { (Smoke-Record).rows -eq $expandedRows } 15
        Smoke-Assert "notice-$tag-terminal-rows-recover" ($restored -gt $expandedRows)

        Set-AgentState 'smoke' 'working'
        $null = Wait-For 'busy notice rendered' {
            $element = Get-UiElement $notice
            if ($element -and $element.label -like '*finishes*') { $element }
        } 15
        $null = Save-StandShot "notice-$tag-busy-synthetic-status" @{notice=(Get-UiElement $notice)}
        Set-AgentState 'smoke' 'idle'
        $null = Wait-For 'idle notice rendered' {
            $element = Get-UiElement $notice
            if ($element -and $element.label -notlike '*finishes*') { $element }
        } 15

        # GUI v1 is a real view of the same synthetic Pi. The notice action must bring it to TUI.
        $response = Invoke-AppDo 'pane.view' @{pane=$script:smokePane; view='gui'}
        Save-Json "notice-$tag-gui-v1-request.json" $response
        $null = Wait-For 'GUI v1 pane' {
            $element = Get-UiElement @{id="pierdr-gui-$script:smokePane"}
            if ($element -and $element.label -like '*current mode*') { $element }
        } 20
        $null = Wait-UiElement $notice 'stable' 15000
        $null = Save-StandShot "notice-$tag-gui-v1" @{notice=(Get-UiElement $notice)}
        $null = Invoke-UiClick $action
        $null = Wait-SmokeView 'tui'
        $null = Wait-For 'TUI selected by notice' {
            $element = Get-UiElement @{id="pierdr-tui-$script:smokePane"}
            if ($element -and $element.label -like '*current mode*') { $element }
        } 20
        Wait-SmokeRendered "notice-$tag-draft-after-focus" 'Unsent lantern draft'
        $null = Invoke-AppDo 'ui.key' @{text=' focusprobe'; settle_ms=250}
        Wait-SmokeRendered "notice-$tag-focus-input" 'Unsent lantern draft focusprobe'
        foreach ($i in 1..11) { Send-StandKeys 'backspace' 50 }
        Invoke-SmokeVerifier 'no'
        Smoke-Assert "notice-$tag-focus-opens-tui-without-sending" $true
    }
}

function Invoke-Scenario {
    if (!$Id.EndsWith('-old')) {
        & $script:RunSwitchSmoke
        # The startup record is diagnostic evidence, not a live view: the label may arrive later.
        try {
            $record = Wait-For 'current Pi switch contract' {
                $current = Smoke-Record
                if ($current.state -cne 'live' -or $current.pid -ne $script:smokeOwner) {
                    throw 'The original Pi terminal changed or stopped'
                }
                $label = $current.labels.'herdr.stereo.switch'
                if (!$label) { return }
                $capability = $label | ConvertFrom-Json
                if ($capability.pid -eq $current.pid -and $capability.contract -eq 1) { return $current }
            } 15
        } catch {
            $failure = $_
            try { Smoke-Assert 'current-pi-published-switch-contract' $false } catch {}
            throw $failure
        }
        Save-Json 'switch-contract-live-record.json' $record
        Smoke-Assert 'current-pi-published-switch-contract' $true
        return
    }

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
            '--provider','stand','--model',$realPi.model,'--thinking','off','--extension',(New-FixtureStateExtension 'smoke'))}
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
    Capture-NoticeMatrix
}
