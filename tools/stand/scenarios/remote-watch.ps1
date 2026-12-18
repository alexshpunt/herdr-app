# A real WSL Core subscribes to its parent's document while the Windows App watches
# the mirrored helper. The subscriber has no polling or timer; only the test driver waits.
$script:SeedQuota = $false
$script:Checks = [ordered]@{}

function Seed-Fixture {
    # Gate only this stand's peer connector, not either Core or the host network.
    $script:connectScript = "$wslRoot/home/gated-connect.sh"
    $wrapper = @'
#!/bin/bash
set -eu
root='__ROOT__'
if [[ ${1:-} == down ]]; then
    touch "$root/home/link-down"
    kill "$(cat "$root/home/connect.pid")"
    exit
fi
while [[ -e "$root/home/link-down" ]]; do sleep .2; done
printf '%s\n' "$$" > "$root/home/connect.pid"
exec /bin/bash '__SCRIPT__' '__ID__' connect
'@
    $wrapper = $wrapper.Replace('__ROOT__',$wslRoot).Replace('__SCRIPT__',"$WslWorkspace/fixture-wsl.sh").Replace('__ID__',$Id)
    Write-WslFixtureFile $connectScript $wrapper
    $null = Core-Json @('machine','rm',$peerName)
    $via = "$wsl -d $WslDistro --user user --exec /bin/bash $connectScript"
    $null = Core-Json @('machine','add','--via',$via,'--name',$peerName,'--session',$session)
    New-SeedAgent 'parent' 'Remote watch parent'
    New-SeedAgent 'helper' 'Remote watch helper'
    New-SeedAgent 'gaphelper' 'Remote watch gap helper'
}
function Get-HomeShared { @{} }
function Get-SelectedTab { $script:targets.parent.tab }

function Watch-Check([string]$name) {
    $script:Checks[$name] = $true
    Save-Json 'checks.json' $script:Checks
}

function Start-DocumentSubscriber([string]$name) {
    $script:watchLog = "$wslRoot/home/watch-events.jsonl"
    $source = @'
const net = require('node:net');
const fs = require('node:fs');
const [socketPath, name, log] = process.argv.slice(2);
fs.writeFileSync(log, '');
const socket = net.createConnection(socketPath);
let buffer = '';
socket.on('connect', () => socket.write(JSON.stringify({jsonrpc:'2.0', id:1, method:'events.subscribe', params:{}}) + '\n'));
socket.on('data', chunk => {
  buffer += chunk.toString();
  let end;
  while ((end = buffer.indexOf('\n')) >= 0) {
    const message = JSON.parse(buffer.slice(0, end));
    buffer = buffer.slice(end + 1);
    if (message.id === 1 && message.result) fs.appendFileSync(log, JSON.stringify({ready:true}) + '\n');
    if (message.method === 'event' && message.params?.type === 'doc' && message.params.data?.name === name)
      fs.appendFileSync(log, JSON.stringify(message.params.data) + '\n');
  }
});
socket.on('error', error => { console.error(error); process.exit(1); });
'@
    $scriptFile = "$wslRoot/home/watch-subscriber.cjs"
    Write-WslFixtureFile $scriptFile $source
    $readSource = @'
const net = require('node:net');
const [socketPath, name] = process.argv.slice(2);
const socket = net.createConnection(socketPath);
let buffer = '';
socket.on('connect', () => socket.write(JSON.stringify({jsonrpc:'2.0', id:1, method:'doc.get', params:{name}}) + '\n'));
socket.on('data', chunk => {
  buffer += chunk.toString();
  const end = buffer.indexOf('\n');
  if (end < 0) return;
  const message = JSON.parse(buffer.slice(0, end));
  if (message.error || !message.result || !Number.isInteger(message.result.version)) {
    console.error(JSON.stringify(message)); process.exit(1);
  }
  console.log(message.result.version); socket.end();
});
socket.on('error', error => { console.error(error); process.exit(1); });
'@
    $script:localReadScript = "$wslRoot/home/read-document.cjs"
    Write-WslFixtureFile $script:localReadScript $readSource
    $args = @('-d',$WslDistro,'--user','user','--exec','/usr/bin/node',$scriptFile,"$wslRoot/runtime/core.sock",$name,$script:watchLog)
    $script:subscriber = Start-StandProcess $wsl $args -Capture
    $script:subscriberErrors = $script:subscriber.StandardError.ReadToEndAsync()
    $null = Wait-For 'parent Core document subscription' {
        if ($script:subscriber.HasExited) { throw "Subscriber exited: $($script:subscriberErrors.Result)" }
        try {
            $lines = @(Invoke-RealPiGuest @('/bin/cat',$script:watchLog))
            if ($lines -match '"ready":true') { $true }
        } catch { $false }
    } 20
}

function Wait-DocumentEvent([string]$description, [long]$after) {
    Wait-For $description {
        if ($script:subscriber.HasExited) { throw "Subscriber exited: $($script:subscriberErrors.Result)" }
        $text = Invoke-RealPiGuest @('/bin/cat',$script:watchLog)
        $events = @($text -split "`n" | Where-Object { $_ } | ForEach-Object { $_ | ConvertFrom-Json })
        $versions = @($events | Where-Object { $_.version -gt $after } | ForEach-Object { [long]$_.version })
        if ($versions.Count) { ($versions | Measure-Object -Maximum).Maximum }
    } 30
}

function Watch-Document {
    Core-Rpc 'doc.get' @{on=$peerName; name=$script:docName}
}

function Invoke-Scenario {
    Prepare-Home 'remote-watch'
    $null = Start-FixtureApp 'remote-watch'
    Select-Fixture
    $parent = $targets.parent.address.Split('/')[-1]
    $script:docName = "rw.$parent"
    Start-DocumentSubscriber $script:docName
    try {
        $value = @{version=1; terminal=$parent; watches=@{stand=@($targets.helper.address,$targets.gaphelper.address)}; event='initial'}
        $null = Core-Rpc 'doc.set' @{on=$peerName; name=$script:docName; version=0; value=$value}
        $null = Wait-DocumentEvent 'App acknowledged registration on parent Core' 1
        $current = Watch-Document
        if ($current.value.event -ceq 'initial') { throw 'Registration was not acknowledged' }
        Watch-Check 'registration-reaches-parent-subscription'

        Set-AgentState 'helper' 'working'
        $null = Wait-DocumentEvent 'mirrored helper status wakes parent' $current.version
        $current = Watch-Document
        Watch-Check 'mirrored-status-wakes-parent'

        $null = Core-Rpc 'terminal.kill' @{terminal=$targets.helper.address}
        $null = Wait-For 'helper stopped' {
            (Core-Rpc 'terminal.get' @{terminal=$targets.helper.address}).state -notin @('live','waking','asleep')
        } 20
        $null = Wait-DocumentEvent 'stopped helper wakes parent' $current.version
        $current = Watch-Document
        Watch-Check 'stopped-helper-wakes-parent'

        $null = Core-Rpc 'terminal.rm' @{terminal=$targets.helper.address}
        $null = Wait-DocumentEvent 'removed helper wakes parent' $current.version
        $current = Watch-Document
        Watch-Check 'removed-helper-wakes-parent'

        # Interrupt the private connector while leaving the WSL Core and subscriber running.
        # Stop another helper through that Core during the gap, then allow reconnection.
        $null = Invoke-RealPiGuest @('/bin/bash',$script:connectScript,'down')
        try {
            $null = Wait-For 'peer disconnected' {
                $machine = @((Core-Rpc 'machine.list' @{}).machines | Where-Object { $_.name -eq $peerName })[0]
                $machine -and $machine.state -ne 'connected'
            } 20
            $localHelper = $targets.gaphelper.address.Split('/')[-1]
            # Read from the parent Core after disconnection. A document event queued
            # before the gap must not satisfy the reconnect assertion.
            $gapBaseline = [long](Invoke-RealPiGuest @('/usr/bin/node',$script:localReadScript,"$wslRoot/runtime/core.sock",$script:docName))
            $localCore = "$wslRoot/core/herdr-core"
            $envSocket = "HC_SOCKET=$wslRoot/runtime/core.sock"
            $envSession = "HC_SESSION=$session"
            $envNoAutostart = 'HC_NO_AUTOSTART=1'
            $envRuntime = "XDG_RUNTIME_DIR=$wslRoot/runtime"
            $null = Invoke-RealPiGuest @('/usr/bin/env',$envSocket,$envSession,$envNoAutostart,$envRuntime,$localCore,'kill','--json',$localHelper)
            $null = Wait-For 'helper stopped during disconnect' {
                $record = Invoke-RealPiGuest @('/usr/bin/env',$envSocket,$envSession,$envNoAutostart,$envRuntime,$localCore,'get','--json',$localHelper) | ConvertFrom-Json
                $record.state -notin @('live','waking','asleep')
            } 20
        } finally {
            $null = Invoke-RealPiGuest @('/bin/rm','-f',"$wslRoot/home/link-down")
        }
        $null = Core-Rpc 'machine.connect' @{machine=$peerName}
        $null = Wait-For 'peer reconnected' {
            $machine = @((Core-Rpc 'machine.list' @{}).machines | Where-Object { $_.name -eq $peerName })[0]
            $machine -and $machine.state -eq 'connected'
        } 40
        $null = Wait-DocumentEvent 'missed stop wakes parent after reconnect' $gapBaseline
        $current = Watch-Document
        $mirrored = Core-Rpc 'terminal.get' @{terminal=$targets.gaphelper.address}
        if ($mirrored.state -in @('live','waking','asleep')) { throw 'Stopped helper was not refreshed on reconnect' }
        Watch-Check 'reconnect-delivers-missed-stop'

        $null = Stop-StandApp
        $null = Start-FixtureApp 'remote-watch-restarted'
        $null = Wait-DocumentEvent 'App restart resynchronizes parent registration' $current.version
        Watch-Check 'restart-resynchronizes-registration'
    } finally {
        if ($script:subscriber -and !$script:subscriber.HasExited) {
            $script:subscriber.Kill()
            $script:subscriber.WaitForExit()
        }
        try { Save-Json 'subscriber-events.json' @{lines=(Invoke-RealPiGuest @('/bin/cat',$script:watchLog))} } catch { }
    }
}
