# Synthetic routing/instance fixture, NOT a real review or pending question.
# Before running, stage defaults/mods/peek from the candidate commit at
# <stand workspace>/candidate-peek and retain the commit/hash receipt.
. (Join-Path $workspace 'scenarios/gui-v2.ps1')
$script:Checks = [ordered]@{}
function Check([string]$name, [bool]$ok) {
    $script:Checks[$name] = $ok
    Save-Json 'checks.json' $script:Checks
    if (!$ok) { throw "mod-peek check failed: $name" }
}
function Get-HomeShared { @{} }
function Get-SelectedTab { $script:targets.smoke.tab }

function Invoke-Scenario {
    Prepare-Home 'smoke'
    # The normal fixture installs a pinned plugins archive; overwrite its peek
    # with the explicitly staged candidate, never accidentally test the archive.
    $candidate = Join-Path $workspace 'candidate-peek'
    if (!(Test-Path (Join-Path $candidate 'forms.js')) -or !(Test-Path (Join-Path $candidate 'main.js'))) {
        throw 'Stage defaults/mods/peek from the exact candidate commit at candidate-peek'
    }
    $peek = Join-Path $appHome 'mods/peek'
    if (Test-Path -LiteralPath $peek) { Remove-Item -LiteralPath $peek -Recurse -Force }
    Copy-Item -LiteralPath $candidate -Destination $peek -Recurse
    Save-Json 'candidate-peek-hashes.json' @{
        main=(Get-FileHash (Join-Path $peek 'main.js') -Algorithm SHA256).Hash;
        forms=(Get-FileHash (Join-Path $peek 'forms.js') -Algorithm SHA256).Hash
    }
    $probe = Join-Path $appHome 'mods/stand-review'
    $null = [IO.Directory]::CreateDirectory($probe)
    Save-Json 'profile/home/app-smoke/mods/stand-review/mod.json' @{place='none'}
    $source = @'
import { View, div } from "gpui-kit";
import { Input, InputState } from "gpui-base";
import { props } from "herdr";
export default class StandReview extends View {
  init() { this.count = 0; this.token = props()?.token ?? "missing"; this.input = InputState.new({ value: "test input" }); this.consumed = false; }
  render() {
    const label = `Synthetic review ${this.token} count ${this.count}`;
    const focusLabel = this.consumed ? "Input consumed Escape" : "Focus synthetic input";
    return div().size_full().flex().flex_col()
      .child(div().id("stand-review-counter").role("button").accessibility_label(label)
        .on_click((_e, cx) => { this.count++; cx.notify(); }).child(label))
      .child(div().id("stand-review-focus").role("button").accessibility_label(focusLabel)
        .on_click(() => this.input.focus()).child(focusLabel))
      .child(div().on_key_down((event, cx) => {
        if (event.key === "escape") { this.input.blur(); this.consumed = true; cx.stop_propagation(); cx.notify(); }
      }).child(Input.new(this.input)));
  }
}
'@
    [IO.File]::WriteAllText((Join-Path $probe 'main.js'), $source, $utf8)
    $null = Start-FixtureApp 'smoke'
    $null = Wait-For 'App-managed Pi integration' {
        $value = (Invoke-AppDo 'workflow.models' @{}).installation
        if ($value.state -eq 'error') { throw $value.error }
        if ($value.state -eq 'ready') { $value }
    } 45
    $labels = @{$fixtureTag=$Id; 'fixture.slot'='smoke'; 'herdr.seen'='0'; 'herdr.space'='sp-smoke'; 'herdr.tab'='tb-smoke'}
    $created = Core-Rpc 'terminal.run' @{on=$peerName; cwd=$realPi.work; name='smoke'; keep=$true;
        no_parent=$true; no_notify=$true; labels=$labels;
        argv=@($realPi.pi,$realPi.cli,'--offline','--session',$realPi.sessionFile,'--no-builtin-tools','--no-skills','--no-prompt-templates',
            '--provider','stand','--model',$realPi.model,'--thinking','off')}
    $script:targets.smoke = @{address=$created.address; tab='tb-smoke'}
    $original = Wait-For 'real Pi ready' {
        $r = Smoke-Record
        if ($r.state -ceq 'live' -and $r.keep -and $r.labels.'herdr.pi') {
            $pi = $r.labels.'herdr.pi' | ConvertFrom-Json
            if ($pi.rpcCapable -eq 1 -and $pi.inspect -eq 1 -and $pi.session -ceq $realPi.session -and $pi.pid -eq $r.pid) { $r }
        }
    } 45
    $script:smokeOwner = $original.pid
    Select-Fixture
    $placement = Wait-For 'Pi pane' {
        $world = Invoke-App @('ls') | ConvertFrom-Json
        $terms = @($world.spaces | ForEach-Object { $_.tabs } | ForEach-Object { $_.terminals } |
            Where-Object { $_.terminal -ceq ($created.address.Split('/')[-1]) })
        if ($terms.Count -eq 1) { $terms[0] }
    } 25
    $script:smokePane = $placement.pane
    $null = Invoke-AppDo 'pane.view' @{pane=$smokePane; view='gui-v2'}
    $null = Wait-SmokeView 'gui-v2'

    # Snapshot injection is deliberately synthetic. The fake ask flow tests
    # routing/header only; it is not evidence that an ask form is answerable.
    $null = Stop-StandApp
    $sharedState = Read-Json (Join-Path $appHome 'shared.json')
    $snapshot = @{version=1; forms=@(
        @{kind='review'; terminal=$placement.terminal; id='review-1'; title='Header specimen'; mod='stand-review'; props=@{token='alpha'}; name='Synthetic review'},
        @{kind='ask'; terminal=$placement.terminal; flowId='fixture-flow'; title='Synthetic question'}
    )}
    $sharedState | Add-Member -NotePropertyName 'project-spaces.waiting-forms' -NotePropertyValue $snapshot -Force
    Save-Json 'profile/home/app-smoke/shared.json' $sharedState
    # Prevent the real sidebar publisher from replacing the synthetic snapshot.
    $layout = Read-Json (Join-Path $appHome 'layouts/personal.json')
    function Remove-Publisher($node) {
        if (!$node -or !$node.children) { return }
        $before = @($node.children)
        $node.children = @($before | Where-Object { $_.content.mod -cne 'project-spaces' })
        $script:removedPublishers += $before.Count - @($node.children).Count
        foreach ($child in @($node.children)) { Remove-Publisher $child }
    }
    $script:removedPublishers = 0
    Remove-Publisher $layout
    if (!$script:removedPublishers) { throw 'Fixture could not remove the waiting snapshot publisher from layout' }
    Save-Json 'profile/home/app-smoke/layouts/personal.json' $layout
    $null = Start-FixtureApp 'smoke-restart'
    Select-Fixture
    $null = Wait-SmokeView 'gui-v2'
    # A restored pane can render before its live Core record reaches the App.
    try {
        $null = Wait-For 'App reconnects the live Pi terminal' {
            $world = Invoke-App @('ls') | ConvertFrom-Json
            $items = @($world.spaces | ForEach-Object { $_.tabs } | ForEach-Object { $_.terminals } |
                Where-Object { $_.terminal -ceq $placement.terminal -and $null -ne $_.name })
            $items.Count -eq 1
        } 30
    } catch {
        $failure = $_
        try { Save-Json 'reconnect-app-world.json' (Invoke-App @('ls') | ConvertFrom-Json) } catch { Save-Json 'reconnect-app-error.json' @{error="$($_.Exception.Message)"} }
        try { Save-Json 'reconnect-core-machines.json' (Core-Rpc 'machine.list' @{}) } catch { Save-Json 'reconnect-core-machines-error.json' @{error="$($_.Exception.Message)"} }
        try { Save-Json 'reconnect-core-terminals.json' (Core-Rpc 'terminal.list' @{all=$true}) } catch { Save-Json 'reconnect-core-terminals-error.json' @{error="$($_.Exception.Message)"} }
        throw $failure
    }
    $null = Invoke-AppDo 'mod.peek' @{mod='stand-review'; terminal=$placement.terminal; props=@{token='alpha'}; name='Synthetic review'; entry='review-1'}
    $null = Wait-UiElement @{label='Synthetic review alpha count 0'; role='button'} 'stable' 10000
    Check 'review-props' ($null -ne (Get-UiElement @{label='Synthetic review alpha count 0'; role='button'}))
    # The small header is not reliably recognized by full-screen OCR; inspect this
    # screenshot for the review entry title rather than reporting a false assertion.
    $null = Save-StandShot 'review-peek'
    Send-StandKeys 'escape'
    $null = Wait-For 'review dismissed by Escape' { !(Get-UiElement @{label='Synthetic review alpha count 0'; role='button'}) } 10
    Check 'escape-dismisses' $true
    $null = Save-StandShot 'review-dismissed'
    $null = Invoke-AppDo 'mod.peek' @{mod='stand-review'; terminal=$placement.terminal; props=@{token='alpha'}; name='Synthetic review'; entry='review-1'}
    $null = Wait-UiElement @{label='Synthetic review alpha count 0'; role='button'} 'stable' 10000
    $null = Invoke-UiClick @{label='Focus synthetic input'; role='button'}
    $null = Save-StandShot 'review-input-focused'
    Send-StandKeys 'escape'
    $null = Wait-UiElement @{label='Input consumed Escape'; role='button'} 'stable' 10000
    Check 'input-consumes-escape' ($null -ne (Get-UiElement @{label='Synthetic review alpha count 0'; role='button'}))
    $null = Save-StandShot 'review-input-consumed-escape'
    $null = Invoke-UiClick @{label='Next waiting item'; role='button'}
    $null = Wait-UiElement @{label='Open chat'; role='button'} 'stable' 10000
    Check 'review-to-synthetic-ask' ($null -ne (Get-UiElement @{label='Open chat'; role='button'}))
    $null = Save-StandShot 'synthetic-ask-peek'
    $null = Invoke-UiClick @{label='Previous waiting item'; role='button'}
    $null = Wait-UiElement @{label='Synthetic review alpha count 0'; role='button'} 'stable' 10000
    Check 'synthetic-ask-to-review' ($null -ne (Get-UiElement @{label='Synthetic review alpha count 0'; role='button'}))
    $null = Save-StandShot 'review-returned'
    $null = Invoke-UiClick @{label='Synthetic review alpha count 0'; role='button'}
    $null = Wait-UiElement @{label='Synthetic review alpha count 1'; role='button'} 'stable' 5000
    $null = Invoke-UiClick @{label='Open as tab'; role='button'}
    $null = Wait-For 'peek closed after keep' { !(Get-UiElement @{label='Open as tab'; role='button'}) } 10
    $null = Wait-UiElement @{label='Synthetic review alpha count 1'; role='button'} 'stable' 10000
    Check 'same-instance-after-keep' ($null -ne (Get-UiElement @{label='Synthetic review alpha count 1'; role='button'}))
    $null = Save-StandShot 'review-kept'
    Save-Json 'review-kept-world.json' (Invoke-App @('ls') | ConvertFrom-Json)
    Save-Json 'limitations.json' @{syntheticReview=$true; syntheticAsk=$true; source='candidate-peek copied separately'; checks='Escape, synthetic ask/review navigation, props and live instance preserved after Open as tab'; manualReview='review-peek.png: header title'; realQuestionAndReviewNotExercised=$true}
}
