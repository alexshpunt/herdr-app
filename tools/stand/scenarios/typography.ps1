# LPT-2416 A1: one applied renderer and one draft resolve through the same App host.
$script:SeedQuota = $false
$script:Checks = [ordered]@{}

function Seed-Fixture {
    New-SeedAgent 'typeprobe' 'Typography specimen' 'Workbench' '' 'subagent' $peerName 'sp-typeprobe' 'tb-typeprobe'
}
function Get-SelectedTab { $script:targets.typeprobe.tab }
function Get-HomeShared { @{} }
function Check([string]$name, [bool]$ok) { $script:Checks[$name] = $ok }
function Near([double]$a, [double]$b) { [Math]::Abs($a - $b) -lt 0.0001 }

function Prepare-TypographyHome {
    Prepare-Home 'typography'
    $settings = Read-Json (Join-Path $appHome 'settings.json')
    $settings | Add-Member -NotePropertyMembers @{
        theme=$(if ($appearance -eq 'light') { 'paper' } else { 'ink' });
        zoom=1; ui_font='Segoe UI'; ui_font_size=10; ui_font_size_unit='pt'; font_size=9;
        sounds=@{enabled=$true; future=1}; terminal_line_height=1
        minimum_contrast=1; terminal_scroll_speed=1; future_settings=@{placeholder=$true}; typography=@{placeholder=$true}
    } -Force
    Save-Json 'app/settings.json' $settings
    $settingsPath = Join-Path $appHome 'settings.json'
    $raw = [IO.File]::ReadAllText($settingsPath)
    $raw = $raw -replace '("font_size"\s*:\s*)9(?=\s*[,}])', '${1}9e0'
    $raw = $raw -replace '("terminal_line_height"\s*:\s*)1(?=\s*[,}])', '${1}1.000000000001000000'
    $raw = $raw -replace '("minimum_contrast"\s*:\s*)1(?=\s*[,}])', '${1}1e0'
    $raw = $raw -replace '("future"\s*:\s*)1(?=\s*[,}])', '${1}1.000'
    $raw = $raw -replace '("future_settings"\s*:\s*)\{\s*"placeholder"\s*:\s*true\s*\}', '${1}{ "name": "\u0061", "list": [ 9007199254740993, -0 ] }'
    $raw = $raw -replace '("typography"\s*:\s*)\{\s*"placeholder"\s*:\s*true\s*\}', '${1}{ "chat": { "line_height": 1.5500, "family": null }, "activity": { "family": "S\u0065goe UI", "size": 1.2e1 }, "code": { } }'
    [IO.File]::WriteAllText($settingsPath, $raw)
    $mod = Join-Path $appHome 'mods/typography-probe'
    $null = [IO.Directory]::CreateDirectory($mod)
    Save-Json 'app/mods/typography-probe/mod.json' @{place='none'}
    Copy-Item -LiteralPath (Join-Path $workspace 'TypographyProbe.js') -Destination (Join-Path $mod 'main.js')
    $observer = Join-Path $appHome 'mods/typography-observer'
    $null = [IO.Directory]::CreateDirectory($observer)
    Save-Json 'app/mods/typography-observer/mod.json' @{place='none'}
    Copy-Item -LiteralPath (Join-Path $workspace 'TypographyObserver.js') -Destination (Join-Path $observer 'main.js')
    $layout = Read-Json (Join-Path $appHome 'layouts/personal.json')
    $layout.children += @(@{id='typography-probe'; type='block'; content=@{mod='typography-probe'}; size=@{px=330}})
    $layout.children += @(@{id='typography-observer'; type='block'; content=@{mod='typography-observer'}; size=@{px=250}})
    Save-Json 'app/layouts/personal.json' $layout
    $layout | Add-Member -NotePropertyMembers @{ui_font='Arial'; font='Consolas'; font_size=12} -Force
    Save-Json 'app/layouts/font-legacy.json' $layout
}

function Install-ControlsFixture {
    # App startup extracts its frame; use its real Settings identity and exports.
    $frame = Join-Path $appHome 'frame/settings'
    $main = Join-Path $frame 'main.js'
    $shipped = Join-Path $workspace 'typography-settings/main.js'
    # The Windows build checkout may use CRLF while the WSL fixture uses LF.
    $actual = [IO.File]::ReadAllText($main).Replace("`r`n", "`n")
    $expected = [IO.File]::ReadAllText($shipped).Replace("`r`n", "`n")
    Save-Json 'settings-source.json' @{
        extractedSha256=(Get-FileHash -LiteralPath $main).Hash.ToLowerInvariant()
        fixtureSha256=(Get-FileHash -LiteralPath $shipped).Hash.ToLowerInvariant()
        matchesAfterNewlineNormalization=($actual -ceq $expected)
    }
    if ($actual -cne $expected) { throw 'Extracted Settings does not match the candidate checkout after newline normalization' }
    Copy-Item -LiteralPath $main -Destination (Join-Path $frame 'shipped-main.js')
    Copy-Item -LiteralPath (Join-Path $workspace 'TypographyFrameControls.js') -Destination $main -Force
}

function Save-ControlsShot([string]$stamp) {
    $opened = $false
    try {
        $null = Invoke-AppDo 'app.settings' @{}
        $opened = $true
        $null = Wait-UiElement @{id='typography-controls-specimen'} 'stable' 4000
        $resetLabel = "Reset Test Extension to defaults $([char]0xB7) 2"
        $controls = @(Find-UiElements @{id='pi-reset-page'; label=$resetLabel})
        Check "$stamp-reset-wide-and-compact" ($controls.Count -eq 2)
        $null = Save-StandShot "$stamp-controls"
        Check "$stamp-controls-rendered" $true
    } catch {
        Check "$stamp-controls-rendered" $false
        Save-Json "$stamp-controls-error.json" @{error=$_.Exception.Message; status=(Get-AppStatus); window=(Get-StandWindow)}
    } finally {
        # The real Settings overlay has a stable ID even if its mod fails to load.
        if ($opened) { $null = Invoke-AppDo 'overlay.close' @{id='settings'} }
    }
}

function Sample-Typography([string]$action, [string]$stamp) {
    $prior = (Read-FixtureSharedValue 'fixture.typography')
    $null = Invoke-UiClick @{id="typography-$action"}
    $record = Wait-For "the $action typography reply" {
        $now = (Read-FixtureSharedValue 'fixture.typography')
        if (!$now -or $now.action -ne $action) { return }
        if ($now.error) { throw $now.error }
        if (!$prior -or $now.action -ne $prior.action -or $now.steps -gt $prior.steps) { $now }
    } 10
    $status = Get-AppStatus
    Save-Json "$stamp.probe.json" @{record=$record; status=$status; window=(Get-StandWindow)}
    $record
}

function Get-GridMetrics {
    $grid = (Get-AppStatus).terminal_grid
    if (!$grid -or $grid.cell_height_dip -le 0 -or $grid.cell_width_dip -le 0) { throw 'Terminal metrics were not reported' }
    $grid
}

function Same-Grid($before, $after) {
    ($before | ConvertTo-Json -Compress) -ceq ($after | ConvertTo-Json -Compress)
}

function Check-Size([string]$stamp, $record, [double]$pt) {
    $dip = $pt * 96 / 72
    $status = Get-AppStatus
    $saved = Read-Json (Join-Path $appHome 'settings.json')
    $role = $record.applied.roles.'chrome.tab'
    Check "$stamp-saved" ($saved.ui_font_size -eq $pt -and $saved.ui_font_size_unit -ceq 'pt')
    Check "$stamp-mod-role" ((Near $record.legacy.ui_font_size $dip) -and (Near $role.sizeDip $dip))
    Check "$stamp-status-role" (Near $status.ui_font_size ([Math]::Round($dip * [double]$record.applied.zoom, 2)))
}

function Test-OriginalSettingsValues([string]$text) {
    $text -cmatch '"font_size"\s*:\s*9e0(?=\s*[,}])' -and
    $text -cmatch '"terminal_line_height"\s*:\s*1\.000000000001000000(?=\s*[,}])' -and
    $text -cmatch '"minimum_contrast"\s*:\s*1e0(?=\s*[,}])' -and
    $text -cmatch '"terminal_scroll_speed"\s*:\s*1(?=\s*[,}])' -and
    $text -cmatch '"future"\s*:\s*1\.000(?=\s*[,}])' -and
    $text.Contains('{ "name": "\u0061", "list": [ 9007199254740993, -0 ] }')
}

function Test-OriginalTypographyNeighbors([string]$text) {
    $text -cmatch '"line_height"\s*:\s*1\.5500(?=\s*[,}])' -and
    $text -cmatch '"family"\s*:\s*null(?=\s*[,}])' -and
    $text -cmatch '"code"\s*:\s*\{ \}' -and
    $text.Contains('{ "family": "S\u0065goe UI", "size": 1.2e1 }')
}

function Invoke-Scenario {
    Prepare-TypographyHome
    $null = Start-FixtureApp 'typography'
    Check 'default-host-policy-starts' ($null -ne (Get-AppStatus))
    Select-Fixture
    $null = Wait-UiElement @{id='typography-sample'} 'stable' 4000
    $initial = Sample-Typography 'sample' 'initial'
    $mounted = $initial.applied.revision
    $initialChat = ([double]$initial.applied.roles.'chat.body'.sizeDip).ToString('F2', [Globalization.CultureInfo]::InvariantCulture)
    $null = Wait-UiElement @{label="Observer r$mounted (mounted r$mounted) $initialChat DIP"} 'stable' 4000

    $path = Join-Path $appHome 'settings.json'
    $hash = (Get-FileHash -LiteralPath $path).Hash
    $bad = Sample-Typography 'invalid' 'invalid-js'
    Check 'host-invalid-values-rejected' ($bad.rejected.Count -eq 10 -and
        @($bad.rejected[0..2] -notmatch 'must be finite').Count -eq 0 -and
        $bad.rejected[3] -match 'cannot be null' -and
        $bad.rejected[4] -match 'Unknown font preference' -and $bad.rejected[5] -match 'unknown field' -and
        $bad.rejected[6] -match 'cannot be an array' -and
        @($bad.rejected[7..9] -notmatch 'must be plain objects').Count -eq 0)
    Check 'host-invalid-values-no-write' ((Get-FileHash -LiteralPath $path).Hash -eq $hash -and
        $bad.applied.revision -eq $mounted)

    $chatDraft = Sample-Typography 'chat' 'chat-draft'
    Check 'chat-only-draft-isolated' ($chatDraft.applied.revision -eq $mounted -and
        (Get-FileHash -LiteralPath $path).Hash -eq $hash)
    $role = $chatDraft.draft.snapshot.roles.'chat.body'
    $chatDip = ([double]$role.sizeDip).ToString('F2', [Globalization.CultureInfo]::InvariantCulture)
    $observerLabel = "Observer r$($mounted + 1) (mounted r$mounted) $chatDip DIP"
    $null = Invoke-UiClick @{id='typography-apply-silent'}
    $null = Wait-UiElement @{id='typography-observer'; label=$observerLabel} 'stable' 4000
    Check 'read-only-observer-updates' ($chatDip -ne $initialChat)
    # Only now read the usual specimen record, which asks all mods to refresh.
    $applied = Sample-Typography 'sample' 'chat-applied'
    Check-Size 'chat-applied-interface-unchanged' $applied 10
    Check 'typography-apply-preserves-unedited-leaves' (Test-OriginalTypographyNeighbors ([IO.File]::ReadAllText($path)))

    $null = Invoke-AppDo 'app.zoom_in' @{}
    Check 'zoom-preserves-unedited-settings-values' (Test-OriginalSettingsValues ([IO.File]::ReadAllText($path)))
    $undo = Sample-Typography 'undo' 'chat-undo-after-zoom'
    Check 'undo-after-real-zoom' ((Near $undo.applied.roles.'chat.body'.sizeDip $initial.applied.roles.'chat.body'.sizeDip) -and
        $undo.applied.zoom -gt 1 -and [IO.File]::ReadAllText($path) -match '"font_size"\s*:\s*9e0(?=\s*[,}])')
    $null = Invoke-AppDo 'app.zoom_reset' @{}
    $initial = Sample-Typography 'sample' 'chat-after-zoom-reset'

    $null = Sample-Typography 'chat' 'chat-draft-before-alerts'
    $applied = Sample-Typography 'apply' 'chat-applied-before-alerts'
    $beforeAlerts = [IO.File]::ReadAllText($path)
    Check 'alerts-before-toggle-original-settings-values' (Test-OriginalSettingsValues $beforeAlerts)
    $null = Invoke-AppDo 'app.settings' @{section='alerts'}
    # The shipped toggle has no accessibility role. At the fixture's 100% scale,
    # click its visible center relative to the dialog's accessible close button.
    $null = Wait-UiElement @{id='st-s-alerts'} 'stable' 4000
    $close = (Wait-UiElement @{id='st-close'} 'stable' 4000).element.center
    if ((Get-StandWindow).scale -ne 1.0) { throw 'The Alerts click requires 100% render scale' }
    $null = Save-StandShot 'alerts-before-toggle'
    $null = Invoke-AppDo 'ui.pointer' @{action='click'; x=($close.x - 32); y=($close.y + 111); settle_ms=450}
    $null = Wait-For 'Alerts saved Play sounds off' {
        $saved = Read-Json $path
        $null -ne $saved.sounds.enabled -and $saved.sounds.enabled -eq $false
    } 8
    $duringAlerts = [IO.File]::ReadAllText($path)
    Check 'alerts-preserves-unedited-settings-values' (Test-OriginalSettingsValues $duringAlerts)
    $null = Save-StandShot 'alerts-after-toggle'
    $null = Invoke-AppDo 'overlay.close' @{id='settings'}
    $undo = Sample-Typography 'undo' 'chat-undo-after-alerts'
    $afterUndo = [IO.File]::ReadAllText($path)
    Check 'undo-after-play-sounds-toggle' (
        (Near $undo.applied.roles.'chat.body'.sizeDip $initial.applied.roles.'chat.body'.sizeDip) -and
        $undo.applied.revision -eq ($applied.applied.revision + 1) -and
        (Read-Json $path).sounds.enabled -eq $false -and
        (Test-OriginalSettingsValues $afterUndo))
    $initial = $undo
    $namedAppearance = if ($appearance -eq 'light') { 'paper' } else { 'ink' }
    Check 'named-appearance' ($initial.legacy.theme -eq $namedAppearance)
    Install-ControlsFixture
    $scales = [ordered]@{'100'=1.0; '125'=1.25; '150'=1.5; '175'=1.75}
    foreach ($scale in $scales.Keys) {
        $stamp = "$namedAppearance-$scale"
        Set-StandScale $scales[$scale]
        Check "$stamp-window-scale" ((Get-StandWindow).scale -eq $scales[$scale])
        $before = Sample-Typography 'sample' "$stamp-before"
        Check "$stamp-scale-no-revision" ($before.applied.revision -eq $initial.applied.revision)
        $initial = $before
        Check-Size "$stamp-before" $before 10
        $grid = Get-GridMetrics
        $null = Save-StandShot "$stamp-before"
        $path = Join-Path $appHome 'settings.json'
        $hash = (Get-FileHash -LiteralPath $path).Hash
        $draft = Sample-Typography 'draft' "$stamp-draft"
        Check "$stamp-draft-isolated" ($null -eq $draft.draft.snapshot.revision -and
            $draft.applied.revision -eq $before.applied.revision -and (Get-FileHash -LiteralPath $path).Hash -eq $hash)
        Check "$stamp-draft-role" (Near $draft.draft.snapshot.roles.'chrome.tab'.sizeDip (9.5 * 96 / 72))
        $null = Wait-UiElement @{id='typography-preview'} 'stable' 4000
        $null = Save-StandShot "$stamp-draft"

        $applied = Sample-Typography 'apply' "$stamp-applied"
        Check "$stamp-applied-revision" ($applied.applied.revision -eq ($before.applied.revision + 1))
        Check "$stamp-applied-draft-parity" (Near $applied.applied.roles.'chrome.tab'.sizeDip $draft.draft.snapshot.roles.'chrome.tab'.sizeDip)
        Check "$stamp-interface-grid-unchanged" (Same-Grid $grid (Get-GridMetrics))
        Check-Size "$stamp-applied" $applied 9.5
        $null = Save-StandShot "$stamp-applied"

        $undo = Sample-Typography 'undo' "$stamp-undo"
        Check "$stamp-undo-revision" ($undo.applied.revision -eq ($applied.applied.revision + 1))
        Check "$stamp-renderer-retained" ($undo.steps -eq ($before.steps + 3))
        Check-Size "$stamp-undo" $undo 10
        $initial = $undo

        if ($scale -in '100','150') {
            $grid = Get-GridMetrics
            Save-ControlsShot "$stamp-before"
            $null = Sample-Typography 'code' "$stamp-code-draft"
            $code = Sample-Typography 'apply' "$stamp-code-applied"
            Check "$stamp-code-grid-unchanged" (Same-Grid $grid (Get-GridMetrics))
            Check "$stamp-code-role-applied" (
                $code.applied.roles.'code.block'.family -ceq 'Consolas' -and
                (Near $code.applied.roles.'code.block'.sizeDip 16) -and
                (Near $code.applied.roles.'code.block'.lineHeight 1.65) -and
                (Near $code.applied.roles.'chat.body'.sizeDip $undo.applied.roles.'chat.body'.sizeDip))
            $null = Save-StandShot "$stamp-code-applied"
            Save-ControlsShot "$stamp-code-applied"
            $null = Sample-Typography 'undo' "$stamp-code-undo"
            $null = Sample-Typography 'terminal' "$stamp-terminal-draft"
            $terminal = Sample-Typography 'apply' "$stamp-terminal-applied"
            $bigger = Get-GridMetrics
            Check "$stamp-terminal-grid-follows" (
                (Near $bigger.font_dip 16) -and $bigger.cell_height_dip -gt $grid.cell_height_dip -and
                $bigger.cell_width_dip -gt $grid.cell_width_dip)
            Check "$stamp-terminal-code-inherits" (Near $terminal.applied.roles.'code.block'.sizeDip 16)
            $null = Save-StandShot "$stamp-terminal-applied"
            $initial = Sample-Typography 'undo' "$stamp-terminal-undo"
            Check "$stamp-terminal-grid-restored" (Same-Grid $grid (Get-GridMetrics))
            Assert-Identities
        }
    }

    $frame = Join-Path $appHome 'frame/settings'
    Copy-Item -LiteralPath (Join-Path $frame 'shipped-main.js') -Destination (Join-Path $frame 'main.js') -Force
    Set-StandScale 1.0
    $null = Invoke-AppDo 'app.zoom_in' @{}
    $zoom = Sample-Typography 'sample' 'zoom'
    Check 'zoom-advances-revision' ($zoom.applied.revision -gt $initial.applied.revision -and $zoom.applied.zoom -gt 1)
    Check-Size 'zoom' $zoom 10
    $null = Invoke-AppDo 'app.zoom_reset' @{}
    $null = Invoke-AppDo 'layout.switch' @{name='font-legacy'}
    $null = Wait-For 'legacy layout is active' { (Get-AppStatus).layout -eq 'font-legacy' } 8
    # Selecting a different layout may create a new mod copy; clear the prior sample's step counter comparison.
    $legacy = Sample-Typography 'draft' 'layout'
    Check 'layout-precedence-provenance' ($legacy.applied.categories.interface.family -eq 'Arial' -and
        $legacy.applied.categories.chat.provenance.family.layout -eq 'font-legacy' -and
        $legacy.applied.categories.chat.provenance.family.inheritedFrom -eq 'interface' -and
        $legacy.applied.categories.code.size -eq 12 -and $legacy.applied.categories.code.provenance.size.source -eq 'layout')
    Check-Size 'layout' $legacy 10
    $null = Save-StandShot "$namedAppearance-layout"
    # A rejected settings file can show 10 pt on disk while the last good revision is still 9.5 pt.
    # This is a positive control for the two values in the audit, not a claim about the live home.
    $path = Join-Path $appHome 'settings.json'
    $lastGood = [IO.File]::ReadAllBytes($path)
    try {
        $applied = Sample-Typography 'apply' 'mismatch-last-good'
        $invalid = Read-Json $path
        $invalid.ui_font_size = 10
        $invalid.appearance = 'fixture-invalid'
        Save-Json 'app/settings.json' $invalid
        $null = Wait-For 'App rejected invalid settings' { (Get-AppStatus).errors -like 'settings.json was not applied:*' }
        $mismatch = Sample-Typography 'sample' 'mismatch-rejected-file'
        $disk = Read-Json $path
        Check 'mismatch-disk-vs-last-good' ($disk.ui_font_size -eq 10 -and $disk.ui_font_size_unit -eq 'pt' -and
            $mismatch.applied.revision -eq $applied.applied.revision -and (Get-AppStatus).ui_font_size -eq 12.67)
    } finally {
        [IO.File]::WriteAllBytes($path, $lastGood)
    }
    $null = Wait-For 'App restored valid settings' { (Get-AppStatus).ui_font_size -eq 13.33 -and
        !( (Get-AppStatus).errors -like 'settings.json was not applied:*' ) }

    $requested = if ($appearance -eq 'light') { 'Dark' } else { 'Light' }
    $null = Invoke-AppDo 'app.welcome' @{}
    $null = Wait-UiElement @{id="w-seg-$requested"} 'stable' 4000
    $null = Invoke-UiClick @{id="w-seg-$requested"}
    $null = Wait-For 'Welcome saved Appearance' { (Read-Json $path).appearance -ceq $requested.ToLowerInvariant() } 8
    $welcome = [IO.File]::ReadAllText($path)
    Check 'welcome-preserves-unedited-settings-values' (
        (Test-OriginalSettingsValues $welcome) -and (Test-OriginalTypographyNeighbors $welcome))
    $null = Save-StandShot 'welcome-after-appearance'
    $null = Wait-UiElement @{id='w-seg-System'} 'stable' 4000
    $null = Invoke-UiClick @{id='w-seg-System'}
    $null = Wait-For 'Welcome removed Appearance' {
        $null -eq (Read-Json $path).PSObject.Properties['appearance']
    } 8
    $welcome = [IO.File]::ReadAllText($path)
    Check 'welcome-reset-preserves-unedited-settings-values' (
        (Test-OriginalSettingsValues $welcome) -and (Test-OriginalTypographyNeighbors $welcome))

    Save-Json 'checks.json' $script:Checks
    $failed = @($script:Checks.GetEnumerator() | Where-Object { !$_.Value })
    if ($failed.Count -gt 0) { throw "Typography checks failed: $($failed.Name -join ', ')" }
}
