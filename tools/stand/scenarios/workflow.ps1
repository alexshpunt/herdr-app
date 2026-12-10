# Workflow role editor: exercise real settings controls against an isolated workflow.json.
# Run once per theme (a run ID containing -light selects light); each run captures four scales.
$script:SeedQuota = $false
$script:Checks = [ordered]@{}
$script:Scales = [ordered]@{'100'=1.0; '125'=1.25; '150'=1.5; '175'=1.75}

function Seed-Fixture { New-SeedAgent 'mango' 'Mango' 'Workbench' '' 'subagent' $peerName 'sp-icon-workbench' 'tb-icon-mango' }
function Get-SelectedTab { $script:targets.mango.tab }
function Get-HomeShared { @{} }
function Check([string]$name, [bool]$ok) { $script:Checks[$name] = $ok }
function Workflow-File { Join-Path $script:appHome 'workflow.json' }
function Read-Workflow { Read-Json (Workflow-File) }
function Workflow-Click([string]$id) { $null = Invoke-UiClick @{id=$id} }
function Workflow-Scroll([int]$lines) {
    $state = Invoke-AppDo 'window.state' @{}
    $null = Invoke-AppDo 'ui.pointer' @{action='wheel'; x=($state.client.width * 0.65); y=($state.client.height * 0.65); dy=$lines; unit='lines'; settle_ms=500}
}
function Open-Workflow {
    $null = Invoke-AppDo 'app.settings' @{section='workflow'}
    Save-Json 'workflow-ui-tree.json' (Invoke-AppDo 'ui.tree' @{})
    $null = Save-StandShot 'workflow-open'
    $null = Wait-UiElement @{id='wf-role-feature'} 'stable' 3000
    Workflow-Click 'wf-role-feature'
    $null = Wait-UiElement @{id='wf-back'} 'stable' 5000
}
function Prompt-Mode([string]$mode) { Get-UiElement @{id="wf-prompt-mode-$mode"} }
function Assert-Mode([string]$name, [string]$mode) {
    $item = Prompt-Mode $mode
    Check $name ($null -ne $item -and $item.selected -eq $true)
}

function Invoke-Scenario {
    $stage = 'workflow'
    $script:appHome = Join-Path $root "app-$stage"
    $envMap.HERDR_APP_HOME = $script:appHome
    Prepare-Home $stage
    $seed = @{version=1; profiles=@(@{id='feature'; name='Custom features'; description='Custom description'; model='fixture/model'; thinking='medium'; systemPromptMode='append'; systemPrompt='Keep this custom instruction.'})}
    Save-Json "app-$stage/workflow.json" $seed
    $null = Start-FixtureApp $stage
    Select-Fixture

    foreach ($scale in $script:Scales.Keys) {
        Set-StandScale $script:Scales[$scale]
        Open-Workflow
        $null = Save-StandShot "workflow-$scale-editor"
        Workflow-Scroll -8
        $null = Wait-UiElement @{id='wf-prompt-mode-append'} 'stable' 5000
        Assert-Mode "$scale-initial-append" 'append'
        $null = Save-StandShot "workflow-$scale-prompt"
        Workflow-Click 'wf-prompt-mode-replace'
        Assert-Mode "$scale-replace" 'replace'
        $null = Save-StandShot "workflow-$scale-replace"
        Workflow-Scroll 12
        $null = Wait-UiElement @{id='wf-revert'} 'stable' 5000
        Workflow-Click 'wf-revert'
        Workflow-Scroll -8
        Assert-Mode "$scale-reverted-append" 'append'
        Workflow-Scroll 12
        Workflow-Click 'wf-back'
        Send-StandKeys 'escape' 300
        $saved = Read-Workflow
        Check "$scale-revert-not-saved" ($saved.profiles[0].systemPromptMode -ceq 'append' -and $saved.profiles[0].systemPrompt -ceq 'Keep this custom instruction.')
    }

    Set-StandScale 1.0
    Open-Workflow
    Workflow-Scroll -20
    $null = Wait-UiElement @{id='wf-restore'} 'stable' 5000
    Workflow-Click 'wf-restore'
    $null = Wait-UiElement @{id='wf-restore-confirm'} 'stable' 5000
    $null = Save-StandShot 'workflow-restore-confirm'
    Workflow-Click 'wf-restore-confirm'
    $saved = Read-Workflow
    Check 'restore-only-draft' ($saved.profiles[0].name -ceq 'Custom features' -and $saved.profiles[0].systemPromptMode -ceq 'append')
    Workflow-Scroll 20
    $null = Wait-UiElement @{id='wf-save'} 'stable' 5000
    Workflow-Click 'wf-save'
    $null = Wait-For 'shipped role saved' { (Read-Workflow).profiles[0].name -ceq 'Features' } 8
    $saved = Read-Workflow
    Check 'restore-saved' ($saved.profiles[0].name -ceq 'Features' -and !$saved.profiles[0].systemPrompt -and !$saved.profiles[0].systemPromptMode)
    Send-StandKeys 'escape' 300
    $null = Stop-StandApp

    # An empty file is distinct from a missing file: the latter implicitly loads defaults.
    Save-Json "app-$stage/workflow.json" @{version=1; profiles=@()}
    $null = Start-FixtureApp "$stage-empty"
    Select-Fixture
    $null = Invoke-AppDo 'app.settings' @{section='workflow'}
    $null = Wait-UiElement @{id='wf-restore-all'} 'stable' 10000
    $null = Save-StandShot 'workflow-empty'
    Workflow-Click 'wf-restore-all'
    $null = Wait-For 'shipped roles restored' { @((Read-Workflow).profiles).Count -ge 2 } 8
    $saved = Read-Workflow
    Check 'empty-restored' (@($saved.profiles | Where-Object { $_.id -ceq 'feature' -or $_.id -ceq 'bug' }).Count -eq 2)
    $null = Save-StandShot 'workflow-restored'
    $null = Stop-StandApp
    Save-Json 'checks.json' $script:Checks
    Save-Json 'matrix-complete.json' @{result='captured'; scenario=$stage; theme=$appearance; checks=$script:Checks}
    $failed = @($script:Checks.Keys | Where-Object { !$script:Checks[$_] })
    if ($failed.Count) { throw "Checks failed: $($failed -join ', ')" }
}
