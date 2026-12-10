# Scenario `settings` (LPT-2278, ported in LPT-2304): the Sidebar page that project-spaces declares through
# modSettings(), driven only through the App's test surface. At every render scale: open the page, flip Color
# highlight through its three choices and the "Tint generated rows" switch by clicking the controls found by role and
# label while the sidebar is open behind the dialog, close it, and prove each change reached the shared state
# (shared.json `sidebar.color-settings`). After the scales the App restarts on the same home to prove persistence.
# Frames are named settings-<scale>-<step>.png; checks.json lists every assertion.

$script:SeedQuota = $false
$script:SettingsScales = [ordered]@{'100'=1.0; '125'=1.25; '150'=1.5; '175'=1.75}
$script:Checks = [ordered]@{}

# The three choices and the switch, as the Sidebar page labels them.
$script:Choice = @{
    icon = @{role='radio_button'; label='Icon only'}
    both = @{role='radio_button'; label='Fill + icon'}
    fill = @{role='radio_button'; label='Fill only'}
}
$script:TintSwitch = @{role='switch'; label='Tint generated rows'}

function Seed-Fixture {
    New-SeedAgent 'mango' 'Mango' 'Workbench' '' 'subagent' $peerName 'sp-icon-workbench' 'tb-icon-mango'
    New-SeedAgent 'cobalt' 'Cobalt' 'Workbench' '' 'subagent' $peerName 'sp-icon-workbench' 'tb-icon-cobalt'
}

function Get-SelectedTab { $script:targets.mango.tab }

function Get-HomeShared {
    # The seeded tree has colors on the project, the Workbench folder (fill the whole group) and the Mango agent;
    # Cobalt has none, so one frame shows own, group and uncolored rows.
    $folder = @{id='fixture-workbench'; name='Workbench'; agents=@(); machine=$peerName; path="$wslRoot/home/Workbench"; color='teal'; fillGroup=$true}
    $project = @{id='fixture-project'; name='Release workspace'; defaultFolder=$null; agents=@(); projects=@(); folders=@($folder); color='indigo'; fillGroup=$false}
    @{
        'sidebar.hierarchy' = @{version=1; safeDefault=@{machine=$null; path=$envMap.HOME}; projects=@($project); automaticFolders=@()}
        'sidebar.agent-colors' = @{'fixture-mango'='orange'}
        'sidebar.color-settings' = @{highlight='both'; generated=$true}
    }
}

function Settings-Value {
    $value = (Read-FixtureShared).'sidebar.color-settings'
    if (!$value) { return @{highlight='both'; generated=$true} }
    @{highlight=$(if ($value.highlight) { $value.highlight } else { 'both' }); generated=$(if ($null -eq $value.generated) { $true } else { [bool]$value.generated })}
}

function Check([string]$name, [bool]$ok) { $script:Checks[$name] = $ok }

function Open-SidebarSettings {
    $null = Invoke-AppDo 'app.settings' @{section='mod:project-spaces'}
    $null = Wait-UiElement $script:Choice.both 'stable' 4000
}

function Close-Settings {
    Send-StandKeys 'escape' 500
}

# Clicks a choice by role and label (it must be found exactly once), waits for the shared state, takes the frame.
function Choose([string]$stem, [string]$highlight) {
    $before = Get-UiElement $script:Choice[$highlight]
    Check "$stem-find-$highlight" ($null -ne $before)
    $null = Invoke-UiClick $script:Choice[$highlight]
    $null = Wait-For "highlight $highlight reached shared.json" { (Settings-Value).highlight -ceq $highlight } 6
    try {
        $null = Wait-For "the $highlight choice is selected" {
            $after = Get-UiElement $script:Choice[$highlight]
            $null -ne $after -and $after.selected -eq $true
        } 6
        Check "$stem-selected-$highlight" $true
    } catch { Check "$stem-selected-$highlight" $false }
    $null = Save-StandShot "$stem-$highlight"
}

function Flip-Tint([string]$stem, [bool]$expect) {
    $word = $expect.ToString().ToLowerInvariant()
    Check "$stem-find-tint-$word" ($null -ne (Get-UiElement $script:TintSwitch))
    $null = Invoke-UiClick $script:TintSwitch
    $null = Wait-For "generated=$expect reached shared.json" { (Settings-Value).generated -eq $expect } 6
    $now = Get-UiElement $script:TintSwitch
    Check "$stem-switch-$word" ($null -ne $now -and $now.selected -eq $expect)
    $null = Save-StandShot "$stem-tint-$word"
}

function Invoke-SettingsMatrix([string]$stage) {
    foreach ($scale in $script:SettingsScales.Keys) {
        $stem = "$stage-$scale"
        Set-StandScale $script:SettingsScales[$scale]
        Set-Mode 'collection'
        Set-AgentState 'mango' 'idle'
        Set-AgentState 'cobalt' 'idle'
        # Start state of every scale: the defaults (Fill + icon, tint on).
        $start = Settings-Value
        if ($start.highlight -cne 'both' -or !$start.generated) { throw "Unexpected start state at $scale : $($start | ConvertTo-Json -Compress)" }
        $null = Save-StandShot "$stem-sidebar-before"
        Open-SidebarSettings
        $null = Save-StandShot "$stem-open"
        Choose $stem 'icon'
        Choose $stem 'fill'
        Flip-Tint $stem $false
        Close-Settings
        $null = Save-StandShot "$stem-sidebar-fill-notint"
        # The dialog opens again with the saved values, then everything goes back to the defaults.
        Open-SidebarSettings
        Check "$stem-reopened-fill" ((Get-UiElement $script:Choice.fill).selected -eq $true)
        $null = Save-StandShot "$stem-reopened"
        Choose $stem 'both'
        Flip-Tint $stem $true
        Close-Settings
        $null = Save-StandShot "$stem-sidebar-after"
        Check "$stem-defaults-restored" ((Settings-Value).highlight -ceq 'both' -and (Settings-Value).generated)
        Assert-Identities
    }
    # Persistence across a restart: leave Icon only and tint off, restart the App on the same home, read it back.
    Set-StandScale 1.0
    Open-SidebarSettings
    Choose "$stage-restart" 'icon'
    Flip-Tint "$stage-restart" $false
    Close-Settings
    Save-Json "$stage.before-restart.json" @{value=(Settings-Value)}
    $null = Stop-StandApp
    $null = Start-FixtureApp "$stage-restart"
    Select-Fixture
    Set-StandScale 1.0
    $null = Wait-For 'the saved values after the restart' { $now = Settings-Value; $now.highlight -ceq 'icon' -and !$now.generated } 6
    Save-Json "$stage.after-restart.json" @{value=(Settings-Value)}
    $null = Save-StandShot "$stage-restart-sidebar"
    Open-SidebarSettings
    Check "$stage-restart-radio-icon" ((Get-UiElement $script:Choice.icon).selected -eq $true)
    Check "$stage-restart-switch-off" ((Get-UiElement $script:TintSwitch).selected -eq $false)
    $null = Save-StandShot "$stage-restart-open"
    Close-Settings
}

function Invoke-Scenario {
    $stage = 'settings'
    $script:appHome = Join-Path $root "app-$stage"
    $envMap.HERDR_APP_HOME = $script:appHome
    Prepare-Home $stage
    $null = Start-FixtureApp $stage
    Select-Fixture
    Invoke-SettingsMatrix $stage
    $null = Stop-StandApp
    Save-Json 'checks.json' $script:Checks
    Save-Json 'matrix-complete.json' @{ result='captured'; scenario='settings'; theme=$appearance; checks=$script:Checks }
    $failed = @($script:Checks.Keys | Where-Object { !$script:Checks[$_] })
    if ($failed.Count) { throw "Checks failed: $($failed -join ', ')" }
}
