# Scenario `states` (LPT-2273, ported in LPT-2304): the header interaction states of the sidebar's Collection /
# Hierarchy switch, driven only through the App's test surface. Per sidebar width and render scale, frames named
# candidate-w<width>-s<scale>-<state>.png:
#   base                  the Collection view, pointer away
#   hover-hierarchy       Collection is current; the pointer rests on Hierarchy for 250 ms
#   hover-collection      Hierarchy is current; the pointer rests on Collection for 250 ms
#   tooltip-collection    the pointer rests on Collection for 1.2 s
#   tooltip-hierarchy     the pointer rests on Hierarchy for 1.2 s
#   focus-right           click Collection, press Right: focus (and the view) moves to Hierarchy, ring visible
#   focus-left            then press Left: focus moves back to Collection
# After every state the pointer moves into the terminal area and the view returns to Collection. The switch is
# found by id (`sidebar-view-collection`, `sidebar-view-hierarchy`); no coordinates are measured from frames.
# checks.json lists what the run asserted besides the frames.

$script:SeedQuota = $true
$script:StatesWidths = @(300, 260, 200, 170)
$script:StatesScales = [ordered]@{'100'=1.0; '150'=1.5; '175'=1.75}
$script:Checks = [ordered]@{}

function Seed-Fixture {
    $null = [IO.Directory]::CreateDirectory((Join-Path $envMap.HOME 'Desk'))
    # fixture-wsl: a parent with a sub-agent (who has a sub-agent of its own) and a replica, plus leaves.
    New-SeedAgent 'rocket' 'Launch checklist'
    New-SeedAgent 'gate' 'Release gate'
    New-SeedAgent 'parent' 'Release notes'
    New-SeedAgent 'helper' 'Visual checks' 'Workbench' 'parent' 'subagent'
    New-SeedAgent 'trace' 'Trace inspector' 'Workbench' 'helper' 'subagent'
    New-SeedAgent 'replica' 'Replica run' 'Workbench' 'parent' 'replica'
    New-SeedAgent 'plain' 'Nightly check'
    New-SeedAgent 'notes' 'Notes review' 'Notes'
    # This computer: a second machine section. Best effort: without it both views still have the fixture-wsl tree.
    try {
        New-SeedAgent 'desk' 'Desktop review' 'Desk' '' 'subagent' ''
        New-SeedAgent 'deskhelper' 'Desktop helper' 'Desk' 'desk' 'subagent' ''
        $script:localAgents = $true
    } catch {
        $script:localAgents = $false
        Save-Json 'local-agents-error.json' @{error="$($_ | Out-String)"}
    }
}

function Get-SelectedTab { $script:targets.plain.tab }

function Get-HomeShared {
    function Folder-Node([string]$name) {
        @{id="fixture-$($name.ToLowerInvariant())"; name=$name; agents=@(); machine=$peerName; path="$wslRoot/home/$name"}
    }
    # A project with two folders (one on fixture-wsl, one on This computer) and a subproject with its own folder:
    # every kind of container row, and a section for each of the two machines.
    $desk = @{id='fixture-desk'; name='Desk'; agents=@(); machine=$null; path=(Join-Path $envMap.HOME 'Desk')}
    $subproject = @{id='fixture-platform'; name='Platform'; defaultFolder=$null; agents=@(); projects=@(); folders=@(Folder-Node 'Notes')}
    $project = @{id='fixture-project'; name='Release workspace'; defaultFolder=$null; agents=@(); projects=@($subproject); folders=@((Folder-Node 'Workbench'), $desk)}
    @{
        'sidebar.hierarchy' = @{version=1; safeDefault=@{machine=$null; path=$envMap.HOME}; projects=@($project); automaticFolders=@()}
        # The two custom-icon agents keep the saved Lucide rocket.
        'sidebar.agent-icons' = @{'fixture-rocket'='lucide:rocket'; 'fixture-gate'='lucide:rocket'}
    }
}

# The terminal area of the selected tab, away from the sidebar and the tab strip, as a point of the frame.
function Away-Point($frame) { @([int][Math]::Floor($frame.size[0] * 0.72), [int][Math]::Floor($frame.size[1] * 0.55)) }

function Move-Away($frame) {
    $p = Away-Point $frame
    Move-StandPointer $p[0] $p[1]
    Start-Sleep -Milliseconds 400
}

# Clicking the terminal area takes the keyboard focus (and its ring) off the switch; then Collection again.
function Reset-State($frame) {
    $p = Away-Point $frame
    $null = Invoke-AppDo 'ui.pointer' @{action='click'; x=$p[0]; y=$p[1]; settle_ms=450}
    Set-Mode 'collection'
    Start-Sleep -Milliseconds 500
}

# The pointer rests on the element for $Ms (a first move, then one pixel on, so a host that starts a hover only on a
# movement that follows the first still does), then the frame is taken and the pointer goes away.
function Hover-Shot($frame, $selector, [string]$name, [int]$ms) {
    $element = Get-UiElement $selector
    if (!$element) { throw "Cannot find exactly one $($selector | ConvertTo-Json -Compress)" }
    Move-StandPointer $element.center.x $element.center.y
    Start-Sleep -Milliseconds 90
    Move-StandPointer ($element.center.x + 1) $element.center.y
    Start-Sleep -Milliseconds $ms
    $null = Save-StandShot $name @{mode=(Current-Mode)}
    Move-Away $frame
}

function Check([string]$name, [bool]$ok) { $script:Checks[$name] = $ok }

# The view the App shows (status.sidebar_view). shared.json follows it later and can lag a keypress by seconds, so a
# check of what a key did reads the App, not the file.
function Mode-Becomes([string]$mode, [int]$seconds=3) {
    try { $null = Wait-For "sidebar $mode" { (Get-AppStatus).sidebar_view -ceq $mode } $seconds; $true } catch { $false }
}

function Invoke-StatesMatrix([string]$stage) {
    Set-AgentState 'rocket' 'working'
    Set-AgentState 'gate' 'blocked'
    Set-AgentState 'parent' 'working'
    Set-AgentState 'helper' 'working'
    # The USAGE collector answers from the seeded cache a moment after the App starts.
    Start-Sleep -Milliseconds 2500
    $collection = @{id='sidebar-view-collection'}
    $hierarchy = @{id='sidebar-view-hierarchy'}
    foreach ($width in $script:StatesWidths) {
        Set-StandScale 1.0
        Set-SidebarWidth $width
        foreach ($scale in $script:StatesScales.Keys) {
            Set-StandScale $script:StatesScales[$scale]
            Set-Mode 'collection'
            Start-Sleep -Milliseconds 800
            $prefix = "$stage-w$width-s$scale"
            $frame = Save-StandShot "$prefix-base" @{mode=(Current-Mode)}
            Move-Away $frame

            # (a) hover over the segment that is not current
            Hover-Shot $frame $hierarchy "$prefix-hover-hierarchy" 250
            Set-Mode 'hierarchy'
            Start-Sleep -Milliseconds 500
            Hover-Shot $frame $collection "$prefix-hover-collection" 250
            Reset-State $frame

            # (b) tooltips: rest on each segment for more than the tooltip delay
            Hover-Shot $frame $collection "$prefix-tooltip-collection" 1200
            Hover-Shot $frame $hierarchy "$prefix-tooltip-hierarchy" 1200
            Reset-State $frame

            # (c) keyboard focus ring: click Collection, then Right and Left
            $null = Invoke-UiClick $collection
            Send-StandKeys 'right'
            Check "$prefix-right-moves-to-hierarchy" (Mode-Becomes 'hierarchy')
            $null = Save-StandShot "$prefix-focus-right" @{mode=(Current-Mode)}
            Send-StandKeys 'left'
            Check "$prefix-left-moves-to-collection" (Mode-Becomes 'collection')
            $null = Save-StandShot "$prefix-focus-left" @{mode=(Current-Mode)}

            # (d) back to a clean Collection with the pointer away
            Reset-State $frame
            Move-Away $frame
            Check "$prefix-clean-collection" ((Current-Mode) -ceq 'collection')
        }
    }
    Set-StandScale 1.0
    Set-Mode 'collection'
}

function Invoke-Scenario {
    $stage = 'candidate'
    $script:appHome = Join-Path $root "app-$stage"
    $envMap.HERDR_APP_HOME = $script:appHome
    Prepare-Home $stage
    $window = Start-FixtureApp $stage
    Select-Fixture
    Invoke-StatesMatrix $stage
    $null = Stop-StandApp
    Save-Json 'checks.json' $script:Checks
    Save-Json 'matrix-complete.json' @{ result='captured'; scenario='states'; theme=$appearance; localAgents=$script:localAgents; checks=$script:Checks }
    $failed = @($script:Checks.Keys | Where-Object { !$script:Checks[$_] })
    if ($failed.Count) { throw "Checks failed: $($failed -join ', ')" }
}
