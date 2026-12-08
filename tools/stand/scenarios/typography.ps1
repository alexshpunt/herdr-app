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
        zoom=1; ui_font='Segoe UI'; ui_font_size=10; ui_font_size_unit='pt'; font_size=9
    } -Force
    Save-Json 'app/settings.json' $settings
    $mod = Join-Path $appHome 'mods/typography-probe'
    $null = [IO.Directory]::CreateDirectory($mod)
    Save-Json 'app/mods/typography-probe/mod.json' @{place='none'}
    Copy-Item -LiteralPath (Join-Path $workspace 'TypographyProbe.js') -Destination (Join-Path $mod 'main.js')
    $layout = Read-Json (Join-Path $appHome 'layouts/personal.json')
    $layout.children += @(@{id='typography-probe'; type='block'; content=@{mod='typography-probe'}; size=@{px=330}})
    Save-Json 'app/layouts/personal.json' $layout
    $layout | Add-Member -NotePropertyMembers @{ui_font='Arial'; font='Consolas'; font_size=12} -Force
    Save-Json 'app/layouts/font-legacy.json' $layout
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
    Save-Json "$stamp.probe.json" @{record=$record; status=$status; window=(Get-StandWindow)}
    $record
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

function Invoke-Scenario {
    Prepare-TypographyHome
    $null = Start-FixtureApp 'typography'
    Select-Fixture
    $null = Wait-UiElement @{id='typography-sample'} 'stable' 4000
    $initial = Sample-Typography 'sample' 'initial'
    $namedAppearance = if ($appearance -eq 'light') { 'paper' } else { 'ink' }
    Check 'named-appearance' ($initial.legacy.theme -eq $namedAppearance)
    $scales = [ordered]@{'100'=1.0; '125'=1.25; '150'=1.5; '175'=1.75}
    foreach ($scale in $scales.Keys) {
        $stamp = "$namedAppearance-$scale"
        Set-StandScale $scales[$scale]
        Check "$stamp-window-scale" ((Get-StandWindow).scale -eq $scales[$scale])
        $before = Sample-Typography 'sample' "$stamp-before"
        Check "$stamp-scale-no-revision" ($before.applied.revision -eq $initial.applied.revision)
        $initial = $before
        Check-Size "$stamp-before" $before 10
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
        Check "$stamp-terminal-unchanged" (Near $applied.applied.roles.'terminal.grid'.sizeDip $before.applied.roles.'terminal.grid'.sizeDip)
        Check-Size "$stamp-applied" $applied 9.5
        $null = Save-StandShot "$stamp-applied"

        $undo = Sample-Typography 'undo' "$stamp-undo"
        Check "$stamp-undo-revision" ($undo.applied.revision -eq ($applied.applied.revision + 1))
        Check "$stamp-renderer-retained" ($undo.steps -eq ($before.steps + 3))
        Check-Size "$stamp-undo" $undo 10
        $initial = $undo
    }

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

    Save-Json 'checks.json' $script:Checks
    $failed = @($script:Checks.GetEnumerator() | Where-Object { !$_.Value })
    if ($failed.Count -gt 0) { throw "Typography checks failed: $($failed.Name -join ', ')" }
}
