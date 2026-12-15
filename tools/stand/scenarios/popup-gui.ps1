# Verify a paneless helper launched by a real GUI v2 owner uses GUI v2 in peek.
. "$PSScriptRoot/popup-helpers.ps1"

function Invoke-Scenario {
    Prepare-Home 'popup-gui'
    Save-Json 'profile/home/app-popup-gui/workflow.json' @{version=1; profiles=@(@{
        id='fixture'; name='Fixture'; description='Synthetic helper'; model='stand/stand-model'; thinking='off'
    })}
    $null = Start-FixtureApp 'popup-gui'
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
    $ownerPane = Wait-For 'owner pane' {
        $panes = @(Placement $created.address)
        if ($panes.Count -eq 1) { $panes[0].pane }
    } 25
    $null = Invoke-AppDo 'pane.view' @{pane=$ownerPane; view='gui-v2'}
    $null = Wait-For 'owner GUI v2 route' {
        $record = Record $created.address
        if ($record.labels.'herdr.rpc.error') { throw $record.labels.'herdr.rpc.error' }
        if ($record.labels.'herdr.view' -ceq 'gui-v2' -and $record.labels.'herdr.rpc' -and !$record.labels.'herdr.rpc.transition') { $record }
    } 180
    $null = Save-StandShot 'owner-gui-v2'
    $popup = Invoke-BridgeCase 'popup-gui' 'agent.subagent' @{
        folder=$realPi.work; profile='fixture'; task='Complete the synthetic fixture task.'; fallbackModel=$null;
        requestId='stand-popup-gui'; name='GUI popup subagent'
    }
    Check 'gui-popup-started' ($popup.outcome -ceq 'started')
    Assert-Paneless 'gui-popup' $popup
    $null = Wait-For 'helper GUI v2 route' {
        $record = Record $popup.terminal
        if ($record.labels.'herdr.view' -ceq 'gui-v2' -and $record.labels.'herdr.rpc' -and !$record.labels.'herdr.rpc.transition') { $record }
    } 120
    $null = Invoke-AppDo 'terminal.peek' @{terminal=$popup.terminal}
    $null = Wait-For 'GUI peek open' { @((Get-AppStatus).overlays) -contains 'layout' } 10
    Start-Sleep -Seconds 3
    $tree = Invoke-AppDo 'ui.tree' @{}
    Save-Json 'popup-gui-ui.json' $tree
    $null = Save-StandShot 'popup-gui-peek'
    # Both owner and peek have composers. Select the input inside the 80% peek,
    # rather than typing into whichever view retained focus when it opened.
    $inputs = @($tree.nodes | Where-Object { $_.role -ceq 'text_input' -and $_.center.y -lt $tree.client.height * 0.9 })
    Check 'gui-peek-has-input' ($inputs.Count -eq 1)
    $null = Invoke-AppDo 'ui.pointer' @{action='click'; x=$inputs[0].center.x; y=$inputs[0].center.y; settle_ms=300}
    $null = Invoke-AppDo 'ui.key' @{text='GUI popup input marker'; settle_ms=300}
    $null = Save-StandShot 'popup-gui-input'
    Save-Json 'popup-gui-result.json' @{result='pass'; checks=$script:Checks}
}
