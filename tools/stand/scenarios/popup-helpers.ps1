# LPT-2843: exercise the real orchestration bridge and App on an isolated
# Windows Core with a WSL peer. The provider gives each helper one local reply.
$script:SeedQuota = $false
$script:Checks = [ordered]@{}

function Check([string]$name, [bool]$condition) {
    $script:Checks[$name] = $condition
    Save-Json 'checks.json' $script:Checks
    if (!$condition) { throw "Popup helper check failed: $name" }
}

function Seed-Fixture {
    $script:realPi = Prepare-RealPi
    $script:fixtureExtension = "$wslRoot/profile/popup-helper-driver.ts"
    $directory = ("$wslRoot/profile/popup-helper-cases" | ConvertTo-Json -Compress)
    # The driver only invokes the same bridge exposed to pi-agent-herdr. Files
    # contain synthetic arguments and receipts, not user sessions or credentials.
    $source = @"
import { readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
const dir = $directory;
export default function(pi) {
  pi.registerCommand('fixture-bridge', {
    description: 'Run one scripted Herdr bridge request',
    async handler(id) {
      if (!/^[a-z0-9-]+$/.test(id)) throw new Error('Bad fixture case');
      try {
        const request = JSON.parse(await readFile(path.join(dir, id + '.json'), 'utf8'));
        let bridge;
        pi.events.emit('herdr:bridge', { provide(value) { bridge = value; } });
        if (!bridge) throw new Error('Herdr bridge not ready');
        const value = await bridge.command(request.name, request.args);
        await writeFile(path.join(dir, id + '.result.json'), JSON.stringify({ value }));
      } catch (error) {
        await writeFile(path.join(dir, id + '.result.json'), JSON.stringify({ error: String(error) }));
      }
    },
  });
}
"@
    Write-WslFixtureFile $fixtureExtension $source
}

function Get-HomeShared { @{} }
function Get-SelectedTab { $script:targets.owner.tab }
function World { Invoke-App @('ls') | ConvertFrom-Json }
function Record([string]$terminal) { Core-Rpc 'terminal.get' @{terminal=$terminal} }

function Invoke-BridgeRaw([string]$caseId, [string]$name, $arguments) {
    $dir = "$wslRoot/profile/popup-helper-cases"
    Write-WslFixtureFile "$dir/$caseId.json" (@{name=$name; args=$arguments} | ConvertTo-Json -Depth 30 -Compress)
    $null = Invoke-AppDo 'ui.key' @{text="/fixture-bridge $caseId"; settle_ms=100}
    Send-StandKeys 'enter' 200
    $result = Wait-For "bridge case $caseId" {
        try { (Invoke-RealPiGuest @('/bin/cat',"$dir/$caseId.result.json")) | ConvertFrom-Json } catch { $null }
    } 150
    Save-Json "$caseId-receipt.json" $result
    if ($result.error) { throw "Bridge case $caseId failed: $($result.error)" }
    $result.value
}

function Invoke-BridgeCase([string]$caseId, [string]$name, $arguments) {
    $value = Invoke-BridgeRaw $caseId $name $arguments
    if (!$value.terminal) { throw "Bridge case $caseId did not return a terminal" }
    # Fixture cleanup refuses untagged terminals. Tag only the terminal returned
    # by this run's request, including a failed startup retained by the App.
    $null = Core-Rpc 'terminal.label' @{terminal=$value.terminal; labels=@{$fixtureTag=$Id}}
    $value
}

function Placement([string]$terminal) {
    $found = @()
    foreach ($space in @((World).spaces)) {
        foreach ($tab in @($space.tabs)) {
            foreach ($pane in @($tab.terminals)) {
                if ($pane.terminal -ceq $terminal) { $found += @{space=$space.id; tab=$tab.id; pane=$pane.pane} }
            }
        }
    }
    $found
}

function Assert-Paneless([string]$name, $receipt) {
    Check "$name-terminal-only-receipt" (!$receipt.space -and !$receipt.tab)
    $record = Record $receipt.terminal
    Save-Json "$name-record.json" $record
    $ownerId = $script:targets.owner.address.Split('/')[-1]
    $parentId = ([string]$record.parent).Split('/')[-1]
    Check "$name-parent" ($parentId -ceq $ownerId)
    Check "$name-no-placement-labels" (!$record.labels.'herdr.space' -and !$record.labels.'herdr.tab')
    Check "$name-no-pane" (@(Placement $receipt.terminal).Count -eq 0)
    $null = Wait-For "$name listed as paneless" { @((World).paneless | Where-Object { $_.terminal -ceq $receipt.terminal }).Count -eq 1 } 20
    Check "$name-live" ($record.state -ceq 'live')
}

function Assert-Space([string]$name, $receipt) {
    Check "$name-has-placement-receipt" ([bool]$receipt.space -and [bool]$receipt.tab)
    $placement = Wait-For "$name has a pane" {
        $panes = @(Placement $receipt.terminal)
        if ($panes.Count -eq 1) { $panes[0] }
    } 25
    Check "$name-space-matches-receipt" ($placement.space -ceq $receipt.space -and $placement.tab -ceq $receipt.tab)
}

function Invoke-Scenario {
    Prepare-Home 'popup'
    Save-Json 'profile/home/app-popup/workflow.json' @{version=1; profiles=@(@{
        id='fixture'; name='Fixture'; description='Synthetic helper'; model='stand/stand-model'; thinking='off'
    })}
    $null = Start-FixtureApp 'popup'
    $null = Wait-For 'WSL orchestration installation' {
        $value = (Invoke-AppDo 'workflow.models' @{machine=$peerName}).installation
        if ($value.state -eq 'error') { throw $value.error }
        if ($value.state -eq 'ready') { $value }
    } 60

    $labels = @{$fixtureTag=$Id; 'fixture.slot'='owner'; 'herdr.seen'='0';
        'herdr.space'='sp-popup-owner'; 'herdr.tab'='tb-popup-owner'; 'herdr.helper-name'='Popup owner'}
    $created = Core-Rpc 'terminal.run' @{on=$peerName; cwd=$realPi.work; name='popup-owner'; keep=$true;
        no_parent=$true; no_notify=$true; labels=$labels;
        argv=@($realPi.pi,$realPi.cli,'--offline','--session',$realPi.sessionFile,'--no-builtin-tools',
            '--no-skills','--no-prompt-templates','--provider','stand','--model',$realPi.model,
            '--thinking','off','--extension',$fixtureExtension)}
    $script:targets.owner = @{address=$created.address; tab="$peerName/tb-popup-owner"}
    Save-Json 'targets.json' $script:targets
    $null = Wait-For 'owner bridge ready' {
        $record = Record $created.address
        if ($record.state -ceq 'live' -and $record.labels.'herdr.pi') {
            $pi = $record.labels.'herdr.pi' | ConvertFrom-Json
            if ($pi.session -ceq $realPi.session -and $pi.inspect -eq 1) { $record }
        }
    } 60
    Select-Fixture
    $initial = Get-AppStatus
    $initialSpaceCount = @((World).spaces).Count
    $replicaSession = New-FixtureSession 'popup-replica' 'Popup replica' $realPi.work $false
    $base = @{folder=$realPi.work; profile='fixture'; task='Complete the synthetic fixture task.'; fallbackModel=$null}

    $popup = Invoke-BridgeCase 'popup' 'agent.subagent' ($base + @{requestId='stand-popup'; name='Popup subagent'})
    Check 'popup-started' ($popup.outcome -ceq 'started')
    Assert-Paneless 'popup' $popup
    $replica = Invoke-BridgeCase 'replica' 'agent.replicate' @{name='Popup replica'; session=$replicaSession.path;
        folder=$realPi.work; model='stand/stand-model'; thinking='off'; task='Complete the synthetic replica task.'}
    Assert-Paneless 'replica' $replica
    $afterPopup = Get-AppStatus
    Check 'popup-keeps-selected-tab' ($afterPopup.tab -ceq $initial.tab -and $afterPopup.space -ceq $initial.space)
    Check 'popup-creates-no-space' (@((World).spaces).Count -eq $initialSpaceCount)

    $ask = Invoke-BridgeCase 'ask-user' 'agent.subagent' ($base + @{requestId='stand-ask'; name='Ask user helper'; askUser=$true})
    Check 'ask-user-started' ($ask.outcome -ceq 'started')
    Assert-Space 'ask-user' $ask
    Check 'ask-user-does-not-focus' ((Get-AppStatus).tab -ceq $initial.tab)

    # Opening another helper replaces the first peek instead of stacking it.
    $null = Invoke-AppDo 'terminal.peek' @{terminal=$popup.terminal}
    $null = Wait-For 'first helper peek' { @((Get-AppStatus).overlays) -contains 'layout' } 10
    $null = Invoke-AppDo 'terminal.peek' @{terminal=$replica.terminal}
    $null = Wait-For 'replacement helper peek' { @((Get-AppStatus).overlays | Where-Object { $_ -ceq 'layout' }).Count -eq 1 } 10
    $null = Save-StandShot 'popup-replacement-peek'
    $client = (Invoke-AppDo 'ui.tree' @{}).client
    $null = Invoke-AppDo 'ui.pointer' @{action='click'; x=($client.width * 0.9 - 24); y=($client.height * 0.1 + 17); settle_ms=450}
    $null = Wait-For 'replacement peek closed' { @((Get-AppStatus).overlays) -notcontains 'layout' } 10

    # Park an idle paneless replica and restore it under the same owner without
    # allocating a space. The initial launch ownership revision is zero.
    $replicaRecord = Wait-For 'replica idle before park' {
        $record = Record $replica.terminal
        if ($record.status.state -ceq 'done' -and $record.labels.'herdr.pi') { $record }
    } 60
    $replicaPi = $replicaRecord.labels.'herdr.pi' | ConvertFrom-Json
    $parked = Invoke-BridgeRaw 'park-replica' 'agent.park' @{
        terminal=$replica.terminal; pid=$replicaPi.pid; session=$replicaPi.session; revision=0
    }
    Check 'popup-replica-parked' ($parked.outcome -ceq 'parked' -and [bool]$parked.bookmark)
    $null = Save-StandShot 'popup-replica-parked'
    # Core normally sends a child-exit message to its parent. The owner's Pi
    # session must not receive it when a paneless helper is parked.
    Start-Sleep -Seconds 3
    $ownerSession = (Invoke-RealPiGuest @('/bin/cat', $realPi.sessionFile)) -join "`n"
    $replicaId = $replica.terminal.Split('/')[-1]
    Check 'popup-exit-does-not-notify-owner' (!$ownerSession.Contains("<hc>$replicaId "))
    $null = Save-StandShot 'popup-owner-after-replica-exit'
    $replica = Invoke-BridgeCase 'restore-replica' 'agent.restore' @{
        id=$parked.bookmark; requestId='stand-restore-replica'
    }
    Assert-Paneless 'restored-replica' $replica
    $null = Save-StandShot 'popup-replica-restored'

    # Inspect the existing peek directly: sidebar row behavior belongs to the
    # separate plugins change. Capture the GUI rather than assuming a text tree
    # can prove what the embedded chat rendered.
    $null = Invoke-AppDo 'terminal.peek' @{terminal=$popup.terminal}
    Start-Sleep -Seconds 2
    Save-Json 'peek-ui.json' (Invoke-AppDo 'ui.tree' @{})
    $null = Save-StandShot 'peek-diagnostic'
    $null = Wait-For 'peek open' { @((Get-AppStatus).overlays) -contains 'layout' } 10
    $null = Save-StandShot 'peek-popup'
    Send-StandKeys 'escape' 300
    Check 'escape-stays-with-terminal' (@((Get-AppStatus).overlays) -contains 'layout')
    # The existing peek bar has no accessibility nodes; close is at the right
    # edge of the 80%-wide dialog header.
    $client = (Invoke-AppDo 'ui.tree' @{}).client
    $null = Invoke-AppDo 'ui.pointer' @{action='click'; x=($client.width * 0.9 - 24); y=($client.height * 0.1 + 17); settle_ms=450}
    $null = Wait-For 'peek closed by close button' { @((Get-AppStatus).overlays) -notcontains 'layout' } 10
    Check 'popup-survives-peek-close' ((Record $popup.terminal).state -ceq 'live')

    $null = Stop-StandApp
    $null = Start-FixtureApp 'popup-restart'
    Select-Fixture
    Assert-Paneless 'popup-after-restart' $popup
    Check 'restart-does-not-open-peek' (@((Get-AppStatus).overlays) -notcontains 'layout')
    $null = Save-StandShot 'popup-after-restart'

    # Switch the real Workflow setting, then launch another helper. Existing
    # popup helpers must remain paneless after the change.
    $null = Invoke-AppDo 'app.settings' @{section='workflow'}
    $null = Save-StandShot 'workflow-popup-setting'
    Save-Json 'workflow-ui.json' (Invoke-AppDo 'ui.tree' @{})
    $popupOption = @{role='radio_button'; label='In a popup'}
    $spaceOption = @{role='radio_button'; label='In their own space'}
    $null = Wait-UiElement $popupOption 'present' 3000
    Check 'popup-selected-by-default' ((Get-UiElement $popupOption).selected -eq $true)
    $null = Invoke-UiClick $spaceOption
    $null = Wait-For 'space setting persisted' { (Read-Json (Join-Path $appHome 'settings.json')).agents.helpers -ceq 'space' } 10
    $null = Save-StandShot 'workflow-space-setting'
    Send-StandKeys 'escape' 300
    Assert-Paneless 'popup-after-setting-switch' $popup
    $space = Invoke-BridgeCase 'space' 'agent.subagent' ($base + @{requestId='stand-space'; name='Space subagent'})
    Check 'space-started' ($space.outcome -ceq 'started')
    Assert-Space 'space' $space
    Check 'space-does-not-focus' ((Get-AppStatus).tab -ceq $initial.tab)

    # The peek's Keep control should create a pane in the owner's machine and
    # space. It is tested after the persistence checks so it does not place the
    # original popup prematurely.
    $null = Invoke-AppDo 'terminal.peek' @{terminal=$popup.terminal}
    $null = Wait-For 'peek open for keep' { @((Get-AppStatus).overlays) -contains 'layout' } 10
    # The existing peek bar does not expose accessibility nodes. Its dialog is
    # 80% of the client; keep sits just left of the close button in its header.
    $client = (Invoke-AppDo 'ui.tree' @{}).client
    $null = Invoke-AppDo 'ui.pointer' @{action='click'; x=($client.width * 0.9 - 60); y=($client.height * 0.1 + 17); settle_ms=450}
    $kept = Wait-For 'kept popup has a pane' {
        $panes = @(Placement $popup.terminal)
        if ($panes.Count -eq 1) { $panes[0] }
    } 25
    Check 'keep-in-owner-space' ($kept.space -ceq $initial.space)
    Check 'keep-focuses-tab' ((Get-AppStatus).tab -ceq $kept.tab)
    $null = Save-StandShot 'popup-kept'

    # Send back through the kept pane's context menu. The menu entries do not
    # expose accessibility nodes; Send back is the sixth entry for this pane.
    $client = (Invoke-AppDo 'ui.tree' @{}).client
    $null = Invoke-AppDo 'ui.pointer' @{action='click'; button='right'; x=($client.width * 0.65); y=($client.height * 0.5); settle_ms=450}
    $null = Save-StandShot 'popup-send-back-menu'
    foreach ($step in 1..5) { Send-StandKeys 'down' 100 }
    Send-StandKeys 'enter' 300
    $null = Wait-For 'sent back popup has no pane' { @(Placement $popup.terminal).Count -eq 0 } 15
    Check 'send-back-keeps-helper-live' ((Record $popup.terminal).state -ceq 'live')
    $null = Save-StandShot 'popup-sent-back'

    # Closing the owner terminal is stronger than merely exiting its Pi: both
    # paneless children must survive the Core parent process ending.
    $null = Core-Rpc 'terminal.kill' @{terminal=$created.address}
    $null = Wait-For 'owner stopped' { (Record $created.address).state -cne 'live' } 20
    Check 'replica-outlives-owner' ((Record $replica.terminal).state -ceq 'live')
    Check 'kept-helper-outlives-owner' ((Record $popup.terminal).state -ceq 'live')
    Save-Json 'popup-result.json' @{result='pass'; checks=$script:Checks}
}
