# Synthetic follow-while-streaming specimen. Timer sampling checks persistence after input;
# it does not prove that no intervening rendered frame ever touched the bottom. The test
# surface captures individual requested frames only; it cannot capture every intervening frame.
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
    $null = Invoke-AppDo 'ui.pointer' @{action='wheel'; x=$nested.center.x; y=$nested.center.y; dy=3; unit='lines'; settle_ms=300}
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
    $before = Follow-State
    $null = Invoke-AppDo 'ui.pointer' @{action='wheel'; x=$x; y=$y; dy=-6; unit='lines'; settle_ms=200}
    Check-Stopped 'wheel' $before
    $before = Reset-Follow
    $null = Invoke-AppDo 'ui.pointer' @{action='click'; x=$x; y=$y; settle_ms=100}
    Send-StandKeys 'pageup' 200
    Check-Stopped 'keyboard' $before
    $before = Reset-Follow
    # The paired scrollbar overlays the list at its right edge. Start at its bottom thumb.
    $list = Get-UiElement @{id='follow-probe-list'}
    $barX = $list.bounds.x + $list.bounds.width - 5
    $barBottom = $list.bounds.y + $list.bounds.height - 8
    $null = Invoke-AppDo 'ui.pointer' @{action='drag'; x=$barX; y=$barBottom; to=@{x=$barX; y=($list.bounds.y + $list.bounds.height * 0.4)}; steps=8; settle_ms=200}
    Check-Stopped 'scrollbar' $before
    Save-Json 'coverage.json' @{perFrameProof=$false; reason='Stand exposes requested snapshots, not a capture of every rendered frame. Timer samples cannot rule out a transient bottom frame.'}
    Save-Json 'checks.json' $script:Checks
    $failed = @($script:Checks.Keys | Where-Object { !$script:Checks[$_] })
    if ($failed.Count) { throw "Checks failed: $($failed -join ', ')" }
}
