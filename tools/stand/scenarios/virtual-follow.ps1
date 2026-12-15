# Synthetic follow-while-streaming specimen. Native prepaint traces record the offset
# used for every prepaint after user input, independently of the timer samples.
$script:SeedQuota = $false
$script:Checks = [ordered]@{}
$script:OriginalPrepareHome = ${function:Prepare-Home}
function Seed-Fixture { New-SeedAgent 'follow' 'Follow fixture' 'Workbench' '' 'subagent' $peerName 'sp-icon-workbench' 'tb-icon-follow' }
function Get-SelectedTab { $script:targets.follow.tab }
function Get-HomeShared { @{} }
function Prepare-Home([string]$phase) {
    & $script:OriginalPrepareHome $phase
    $mod = Join-Path $appHome 'mods/virtual-follow-probe'
    $null = [IO.Directory]::CreateDirectory($mod)
    Save-Json "profile/home/app-$phase/mods/virtual-follow-probe/mod.json" @{place='none'}
    Copy-Item -LiteralPath (Join-Path $workspace 'VirtualFollowProbe.js') -Destination (Join-Path $mod 'main.js')
    $layout = Read-Json (Join-Path $appHome 'layouts/personal.json')
    $layout.children += @(@{id='virtual-follow-probe'; type='block'; content=@{mod='virtual-follow-probe'}; size=@{px=440}})
    Save-Json "profile/home/app-$phase/layouts/personal.json" $layout
}
function Follow-State {
    $node = Get-UiElement @{id='follow-probe-status'}
    if (!$node -or $node.label -cnotmatch '^follow=(true|false);events=(\d+);samples=(\d+);bottom=(\d+);offset=(\d+);nested=(\d+);count=(\d+)$') {
        throw 'Follow probe status missing or malformed'
    }
    @{following=($Matches[1] -ceq 'true'); events=[int]$Matches[2]; samples=[int]$Matches[3]; bottom=[int]$Matches[4]; offset=[int]$Matches[5]; nested=[int]$Matches[6]; count=[int]$Matches[7]}
}
function Reset-Follow {
    $before = Follow-State
    $null = Invoke-UiClick @{id='follow-probe-reset'}
    Start-Sleep -Milliseconds 500
    $after = Follow-State
    $script:Checks["reset-$($before.events)"] = ($after.following -and $after.events -eq $before.events)
    $after
}
function Check-Stopped([string]$name, $before) {
    Start-Sleep -Milliseconds 1000
    $after = Follow-State
    Save-Json "$name.json" @{before=$before; after=$after; observation='16ms timer samples; not every rendered frame'}
    $script:Checks["$name-sampled"] = (!$after.following -and $after.events -gt $before.events -and $after.samples -ge 5 -and $after.bottom -eq 0 -and $after.count -gt $before.count)
    $null = Save-StandShot "follow-$name"
}
function Check-PrepaintTrace {
    # Stop flushes both logging pipes before parsing their ordered records.
    $null = Stop-StandApp
    $log = Join-Path $script:Stand.Root 'app-001.stdout.log'
    $segments = @(); $current = $null; $records = @(); $lastFrame = -1
    foreach ($rawLine in [IO.File]::ReadLines($log)) {
        $line = $rawLine -replace '\x1b\[[0-9;]*m', ''
        if ($line -match 'FOLLOW_PROBE_RESUME') {
            if ($current) { $segments += $current; $current = $null }
        } elseif ($line -match 'herdr_virtual_follow.*kind="user"') {
            if (!$current) { $current = @{ events=0; frames=0; bottom=0 } }
            $current.events++
            $records += $line
        } elseif ($current -and $line -match 'herdr_virtual_follow.*kind="prepaint"' -and $line.Contains('follow-probe-rows')) {
            $records += $line
            if ($line -notmatch 'frame=(\d+).*offset=([-0-9.eE]+).*max=([-0-9.eE]+)') { throw 'Malformed virtual-list prepaint trace' }
            $frame = [long]$Matches[1]
            if ($frame -le $lastFrame) { throw 'Prepaint trace frame counter is not increasing' }
            $lastFrame = $frame
            $offset = [double]::Parse($Matches[2], [Globalization.CultureInfo]::InvariantCulture)
            $max = [double]::Parse($Matches[3], [Globalization.CultureInfo]::InvariantCulture)
            $current.frames++
            if ($max -gt 0 -and $offset -ge $max) { $current.bottom++ }
        }
    }
    if ($current) { $segments += $current }
    Save-Json 'prepaint-trace.json' @{segments=$segments; records=$records}
    $script:Checks['prepaint-never-bottom-after-user-input'] = ($segments.Count -eq 3 -and @($segments | Where-Object { $_.events -lt 1 -or $_.frames -lt 1 -or $_.bottom -ne 0 }).Count -eq 0)
}
function Invoke-Scenario {
    Prepare-Home 'follow'
    $null = Start-FixtureApp 'follow'
    Select-Fixture
    $null = Wait-UiElement @{id='follow-probe-list'} 'stable' 5000
    Start-Sleep -Milliseconds 500
    $initial = Follow-State
    $script:Checks['programmatic-bottom-does-not-fire'] = ($initial.following -and $initial.events -eq 0)
    $nested = Get-UiElement @{id='follow-nested'}
    if (!$nested) { throw 'No visible nested scroll area' }
    $null = Invoke-AppDo 'ui.pointer' @{action='wheel'; x=$nested.center.x; y=$nested.center.y; dy=-3; unit='lines'; settle_ms=300}
    $afterNested = Follow-State
    $script:Checks['nested-scroll-does-not-fire'] = ($afterNested.following -and $afterNested.events -eq $initial.events -and $afterNested.nested -gt $initial.nested)
    Save-Json 'nested.json' @{before=$initial; after=$afterNested}
    $null = Invoke-UiClick @{id='follow-probe-start'}
    Start-Sleep -Milliseconds 500
    $stream = Follow-State
    $script:Checks['stream-appends-without-user-callback'] = ($stream.count -gt $afterNested.count -and $stream.following -and $stream.events -eq $afterNested.events)
    $list = Get-UiElement @{id='follow-probe-list'}
    $x = $list.bounds.x + $list.bounds.width * 0.3
    $y = $list.center.y
    Save-Json 'wheel-target.json' @{list=$list; x=$x; y=$y}
    $before = Follow-State
    $null = Invoke-AppDo 'ui.pointer' @{action='wheel'; x=$x; y=$y; dy=6; unit='lines'; settle_ms=200}
    Check-Stopped 'wheel' $before
    $before = Reset-Follow
    $null = Invoke-AppDo 'ui.pointer' @{action='click'; x=$x; y=$y; settle_ms=100}
    Send-StandKeys 'pageup' 200
    Check-Stopped 'keyboard' $before
    $before = Reset-Follow
    # The paired scrollbar overlays the list at its right edge. Start at its bottom thumb.
    $list = Get-UiElement @{id='follow-probe-list'}
    $barX = $list.bounds.x + $list.bounds.width - 8
    $barBottom = $list.bounds.y + $list.bounds.height - 15
    Save-Json 'scrollbar-target.json' @{list=$list; x=$barX; y=$barBottom}
    # The scrollbar hitbox is updated on paint after the pointer enters it.
    Move-StandPointer $barX $barBottom 150
    $null = Invoke-AppDo 'ui.pointer' @{action='drag'; x=$barX; y=$barBottom; to=@{x=$barX; y=($list.bounds.y + $list.bounds.height * 0.4)}; steps=8; settle_ms=200}
    Check-Stopped 'scrollbar' $before
    Check-PrepaintTrace
    Save-Json 'coverage.json' @{prepaintTrace=$true; screenshots='Requested still frames; prepaint offset trace is the per-frame evidence.'}
    Save-Json 'checks.json' $script:Checks
    $failed = @($script:Checks.Keys | Where-Object { !$script:Checks[$_] })
    if ($failed.Count) { throw "Checks failed: $($failed -join ', ')" }
}
