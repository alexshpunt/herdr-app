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
        minimum_contrast=1; terminal_scroll_speed=1; future_settings=@{placeholder=$true}
    } -Force
    Save-Json 'app/settings.json' $settings
    $settingsPath = Join-Path $appHome 'settings.json'
    $raw = [IO.File]::ReadAllText($settingsPath)
    $raw = $raw -replace '("font_size"\s*:\s*)9(?=\s*[,}])', '${1}9e0'
    $raw = $raw -replace '("terminal_line_height"\s*:\s*)1(?=\s*[,}])', '${1}1.000000000001000000'
    $raw = $raw -replace '("minimum_contrast"\s*:\s*)1(?=\s*[,}])', '${1}1e0'
    $raw = $raw -replace '("future"\s*:\s*)1(?=\s*[,}])', '${1}1.000'
    $raw = $raw -replace '("future_settings"\s*:\s*)\{\s*"placeholder"\s*:\s*true\s*\}', '${1}{ "name": "\u0061", "list": [ 9007199254740993, -0 ] }'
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

function Save-TypographyJson([string]$name, $value) {
    [IO.File]::WriteAllText((Join-Path $script:EvidenceRoot $name), ($value | ConvertTo-Json -Depth 20), (New-Object Text.UTF8Encoding($false)))
}

function Save-TypographyShot([string]$name) {
    $status = Get-AppStatus
    if (@($status.errors).Count -ne 0) { throw "Stand App reported errors: $($status.errors -join '; ')" }
    $file = Join-Path $script:EvidenceRoot "$name.png"
    $null = Invoke-App @('shot', $file)
    $frame = [ordered]@{file="$name.png"; size=@(Get-PngSize $file); sha256=(Get-FileHash -LiteralPath $file).Hash.ToLowerInvariant()}
    Save-TypographyJson "$name.json" ([ordered]@{frame=$frame; status=$status; extra=@{}})
    $frame
}

function Install-ControlsFixture {
    # App startup extracts its frame; use its real Settings identity and exports.
    $frame = Join-Path $appHome 'frame/settings'
    $main = Join-Path $frame 'main.js'
    $shipped = Join-Path $workspace 'typography-settings/main.js'
    # The Windows build checkout may use CRLF while the WSL fixture uses LF.
    $actual = [IO.File]::ReadAllText($main).Replace("`r`n", "`n")
    $expected = [IO.File]::ReadAllText($shipped).Replace("`r`n", "`n")
    Save-TypographyJson 'settings-source.json' @{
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
        $null = Save-TypographyShot "$stamp-controls"
        Check "$stamp-controls-rendered" $true
    } catch {
        Check "$stamp-controls-rendered" $false
        Save-TypographyJson "$stamp-controls-error.json" @{error=$_.Exception.Message; status=(Get-AppStatus); window=(Get-StandWindow)}
    } finally {
        # The real Settings overlay has a stable ID even if its mod fails to load.
        if ($opened) { $null = Invoke-AppDo 'overlay.close' @{id='settings'} }
    }
}

function Sample-Typography([string]$action, [string]$stamp) {
    $prior = (Read-FixtureShared).'fixture.typography'
    $null = Invoke-UiClick @{id="typography-$action"}
    $record = Wait-For "the $action typography reply" {
        $now = (Read-FixtureShared).'fixture.typography'
        if (!$now -or $now.action -ne $action) { return }
        if ($now.error) { throw $now.error }
        if (!$prior -or $now.action -ne $prior.action -or $now.steps -gt $prior.steps) { $now }
    } 10
    $status = Get-AppStatus
    Save-TypographyJson "$stamp.probe.json" @{record=$record; status=$status; window=(Get-StandWindow)}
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
    $text -cmatch '"font_size"\s*:\s*9(?:e0)?(?=\s*[,}])' -and
    $text -cmatch '"terminal_line_height"\s*:\s*1\.000000000001000000(?=\s*[,}])' -and
    $text -cmatch '"minimum_contrast"\s*:\s*1e0(?=\s*[,}])' -and
    $text -cmatch '"terminal_scroll_speed"\s*:\s*1(?=\s*[,}])' -and
    $text -cmatch '"future"\s*:\s*1\.000(?=\s*[,}])' -and
    $text.Contains('{ "name": "\u0061", "list": [ 9007199254740993, -0 ] }')
}

function Invoke-Scenario {
    $script:EvidenceRoot = Join-Path (Join-Path $env:USERPROFILE '.tmp/lpt2417-evidence') $Id
    if (Test-Path -LiteralPath $script:EvidenceRoot) { throw 'Evidence directory already exists' }
    $null = [IO.Directory]::CreateDirectory($script:EvidenceRoot)
    Prepare-TypographyHome
    $null = Start-FixtureApp 'typography'
    Select-Fixture
    $null = Wait-UiElement @{id='typography-sample'} 'stable' 4000
    $initial = Sample-Typography 'sample' 'initial'
    $settingsPath = Join-Path $appHome 'settings.json'
    Check 'initial-settings-bytes-preserved' (Test-OriginalSettingsValues ([IO.File]::ReadAllText($settingsPath)))
    Install-ControlsFixture
    $namedAppearance = if ($appearance -eq 'light') { 'paper' } else { 'ink' }
    Check 'named-appearance' ($initial.legacy.theme -eq $namedAppearance)
    $scales = [ordered]@{'100'=1.0; '150'=1.5}
    foreach ($scale in $scales.Keys) {
        $stamp = "$namedAppearance-$scale"
        Set-StandScale $scales[$scale]
        Check "$stamp-window-scale" ((Get-StandWindow).scale -eq $scales[$scale])
        $before = Sample-Typography 'sample' "$stamp-before"
        Check "$stamp-scale-no-revision" ($before.applied.revision -eq $initial.applied.revision)
        $initial = $before
        Check-Size "$stamp-before" $before 10
        $grid = Get-GridMetrics
        $null = Save-TypographyShot "$stamp-before"
        $path = Join-Path $appHome 'settings.json'
        $hash = (Get-FileHash -LiteralPath $path).Hash
        $draft = Sample-Typography 'draft' "$stamp-draft"
        Check "$stamp-draft-isolated" ($null -eq $draft.draft.snapshot.revision -and
            $draft.applied.revision -eq $before.applied.revision -and (Get-FileHash -LiteralPath $path).Hash -eq $hash)
        Check "$stamp-draft-role" (Near $draft.draft.snapshot.roles.'chrome.tab'.sizeDip (9.5 * 96 / 72))
        $null = Wait-UiElement @{id='typography-preview'} 'stable' 4000
        $null = Save-TypographyShot "$stamp-draft"

        $applied = Sample-Typography 'apply' "$stamp-applied"
        Check "$stamp-applied-revision" ($applied.applied.revision -eq ($before.applied.revision + 1))
        Check "$stamp-applied-draft-parity" (Near $applied.applied.roles.'chrome.tab'.sizeDip $draft.draft.snapshot.roles.'chrome.tab'.sizeDip)
        Check "$stamp-interface-grid-unchanged" (Same-Grid $grid (Get-GridMetrics))
        Check-Size "$stamp-applied" $applied 9.5
        $null = Save-TypographyShot "$stamp-applied"

        $undo = Sample-Typography 'undo' "$stamp-undo"
        Check "$stamp-undo-revision" ($undo.applied.revision -eq ($applied.applied.revision + 1))
        Check "$stamp-renderer-retained" ($undo.steps -eq ($before.steps + 3))
        Check-Size "$stamp-undo" $undo 10
        Check "$stamp-interface-undo-settings-bytes-preserved" (Test-OriginalSettingsValues ([IO.File]::ReadAllText($settingsPath)))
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
            $null = Save-TypographyShot "$stamp-code-applied"
            Save-ControlsShot "$stamp-code-applied"
            $null = Sample-Typography 'undo' "$stamp-code-undo"
            Check "$stamp-code-undo-settings-bytes-preserved" (Test-OriginalSettingsValues ([IO.File]::ReadAllText($settingsPath)))
            $null = Sample-Typography 'terminal' "$stamp-terminal-draft"
            $terminal = Sample-Typography 'apply' "$stamp-terminal-applied"
            $bigger = Get-GridMetrics
            Check "$stamp-terminal-grid-follows" (
                (Near $bigger.font_dip 16) -and $bigger.cell_height_dip -gt $grid.cell_height_dip -and
                $bigger.cell_width_dip -gt $grid.cell_width_dip)
            Check "$stamp-terminal-code-inherits" (Near $terminal.applied.roles.'code.block'.sizeDip 16)
            $null = Save-TypographyShot "$stamp-terminal-applied"
            $initial = Sample-Typography 'undo' "$stamp-terminal-undo"
            Check "$stamp-terminal-grid-restored" (Same-Grid $grid (Get-GridMetrics))
            Check "$stamp-terminal-undo-settings-bytes-preserved" (Test-OriginalSettingsValues ([IO.File]::ReadAllText($settingsPath)))
            Assert-Identities
        }
    }

    # Restore the real frame, then reopen Settings after all independent undo paths.
    $frame = Join-Path $appHome 'frame/settings'
    Copy-Item -LiteralPath (Join-Path $frame 'shipped-main.js') -Destination (Join-Path $frame 'main.js') -Force
    $opened = $false
    try {
        $null = Invoke-AppDo 'app.settings' @{section='look'}
        $opened = $true
        $null = Wait-UiElement @{id='st-s-look'} 'stable' 4000
        Check 'reopened-settings-bytes-preserved' (Test-OriginalSettingsValues ([IO.File]::ReadAllText($settingsPath)))
        $reopened = Read-Json $settingsPath
        Check 'reopened-font-preferences-restored' ($reopened.ui_font_size -eq 10 -and $reopened.ui_font_size_unit -ceq 'pt' -and $reopened.font_size -eq 9)
        $null = Save-TypographyShot "$namedAppearance-settings-reopened"
    } finally {
        if ($opened) { $null = Invoke-AppDo 'overlay.close' @{id='settings'} }
    }
    Save-TypographyJson 'checks.json' $script:Checks
    $failed = @($script:Checks.GetEnumerator() | Where-Object { !$_.Value })
    if ($failed.Count -gt 0) { throw "Typography checks failed: $($failed.Name -join ', ')" }
}
