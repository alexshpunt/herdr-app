# Windows side of the stand fixture, dot-sourced by worker.ps1 inside a private desktop (LPT-2304).
# It builds one isolated world per run: a private Windows Core, a private WSL Core on the same machine registered as
# `fixture-wsl`, inert Pi agents, a throwaway App home seeded from a plugins archive, and the App itself. Everything
# lives under runs\run-<id>; nothing touches the user's profile, live App or live Cores.
#
# The caller sets $Id, $workspace (this folder), $Scenario, $PluginsName, $AppSha256 and calls Initialize-Fixture.
# A scenario file (scenarios\<name>.ps1) defines Seed-Fixture, Get-HomeShared, Get-SelectedTab and Invoke-Scenario.

$utf8 = New-Object Text.UTF8Encoding($false)

function Read-Json([string]$path) { [IO.File]::ReadAllText($path) | ConvertFrom-Json }
function Save-Json([string]$path, $value) {
    [IO.File]::WriteAllText((Join-Path $root $path), ($value | ConvertTo-Json -Depth 50), $utf8)
}

function Initialize-Fixture {
    $script:standHome = Split-Path -Parent $workspace
    $script:root = Join-Path $standHome "runs\run-$Id"
    $standName = Split-Path -Leaf $standHome
    if ($standName -cnotmatch '^herdr-stand(-[a-z0-9][a-z0-9-]{0,20})?$') { throw 'Unexpected stand home' }
    $script:wslRoot = "/home/user/.tmp/$standName/runs/run-$Id"
    $script:WslWorkspace = "/home/user/.tmp/$standName/scripts"
    $script:WslDistro = 'Ubuntu'
    $script:session = $Id
    $script:core = 'C:\Users\user\herdr-fixture-core\herdr-core.exe'
    $script:system = Join-Path $env:SystemRoot 'System32'
    $script:windows = $env:SystemRoot
    $script:ps = Join-Path $system 'WindowsPowerShell/v1.0/powershell.exe'
    $script:wsl = Join-Path $system 'wsl.exe'
    $script:peerName = 'fixture-wsl'
    $script:appearance = if ($Id -match '-light') { 'light' } else { 'dark' }
    $script:fixtureTag = 'fixture.stand'
    $script:targets = [ordered]@{}
    foreach ($parent in $standHome, (Split-Path -Parent $standHome), 'C:\Users\user\.tmp') {
        if ((Get-Item -LiteralPath $parent).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Stand home may not redirect' }
    }
    if ($env:COMPUTERNAME -ine 'ZinPC') { throw 'The stand fixture is pinned to ZinPC' }
    $script:envMap = @{
        HERDR_APP_ID=$Id; HERDR_RELEASES_URL='http://127.0.0.1:1'
        SystemRoot=$windows; windir=$windows; SystemDrive=$env:SystemDrive; ComSpec=(Join-Path $system 'cmd.exe')
        USERNAME=$env:USERNAME; OS='Windows_NT'; PATHEXT='.COM;.EXE;.BAT;.CMD'
        HOME=(Join-Path $root 'home'); USERPROFILE=(Join-Path $root 'home')
        HOMEDRIVE=[IO.Path]::GetPathRoot($root).TrimEnd('\'); HOMEPATH=(Join-Path $root 'home').Substring(2)
        APPDATA=(Join-Path $root 'appdata'); LOCALAPPDATA=(Join-Path $root 'localappdata')
        XDG_CONFIG_HOME=(Join-Path $root 'config'); XDG_STATE_HOME=(Join-Path $root 'state')
        XDG_DATA_HOME=(Join-Path $root 'data'); XDG_RUNTIME_DIR=(Join-Path $root 'runtime')
        TEMP=(Join-Path $root 'tmp'); TMP=(Join-Path $root 'tmp')
        PI_CODING_AGENT_DIR=(Join-Path $root 'agent'); HERDR_APP_HOME=(Join-Path $root 'app')
        HC_SESSION=$session; HERDR_CORE_DIRS=(Split-Path -Parent $core)
        # Node.js is last on the PATH: the USAGE panel's collector (quota-service.mjs) runs through `node` and reads only the seeded cache.
        PATH=((Join-Path $root 'fake-bin'), $system, $windows, (Split-Path -Parent $ps), 'C:\Program Files\nodejs' -join ';')
        PI_OFFLINE='1'; DISABLE_AUTOUPDATER='1'; DO_NOT_TRACK='1'; HERDR_TELEMETRY='0'; HERDR_USAGE_SOURCE='windows'
    }
    $script:exe = (Resolve-Path -LiteralPath (Join-Path $standHome 'release/herdr-app.exe')).ProviderPath
    $script:appHome = $envMap.HERDR_APP_HOME
    Initialize-Stand -Id $Id -Root $root -Exe $exe -PdExe $PdExe -EnvMap $envMap
}

# The run's private desktop must exist, be live and be this process's: the runner lists it under this run ID.
function Assert-StandDesktop {
    $list = Invoke-StandPd @('list')
    $mine = @($list.desktops | Where-Object { $_.desktop -ceq "pd-$Id" })
    if ($mine.Count -ne 1 -or $mine[0].state -cne 'live') { throw "No live private desktop pd-$Id" }
    $mine[0]
}

function Invoke-Private([string]$image, [string[]]$argv, [string]$inputLine = '') {
    $proc = Start-StandProcess $image $argv -Capture -InputPipe
    $stdout = $proc.StandardOutput.ReadToEndAsync()
    $stderr = $proc.StandardError.ReadToEndAsync()
    if ($inputLine) { $proc.StandardInput.WriteLine($inputLine) }
    $proc.StandardInput.Close()
    if (!$proc.WaitForExit(25000)) { $proc.Kill(); throw "Timeout: $($argv[0])" }
    if ($proc.ExitCode -ne 0) { throw "Command $($argv -join ' ') failed: $($stderr.Result) $($stdout.Result)" }
    $stdout.Result
}
function Core-Json([string[]]$argv) {
    $proc = Start-StandProcess $core (@('--json') + $argv) -Capture
    $stdout = $proc.StandardOutput.ReadToEndAsync()
    $stderr = $proc.StandardError.ReadToEndAsync()
    if (-not $proc.WaitForExit(25000)) { $proc.Kill(); throw 'Fixture Core CLI timed out' }
    if ($proc.ExitCode -ne 0) { throw "Fixture Core CLI $($argv[0]) refused: $($stdout.Result) $($stderr.Result)" }
    $stdout.Result | ConvertFrom-Json
}
function Core-Rpc([string]$method, $argsObject) {
    $request = @{jsonrpc='2.0'; id=1; method=$method; params=$argsObject} | ConvertTo-Json -Depth 50 -Compress
    $reply = Invoke-Private $core @('connect') $request | ConvertFrom-Json
    if ($reply.error -or $reply.id -ne 1) { throw "Core $method refused: $($reply.error | ConvertTo-Json -Compress)" }
    $reply.result
}
function Wsl-Fixture([string]$op, [string]$arg = '') {
    $argv = @('-d', $WslDistro, '--user', 'user', '--exec', '/bin/bash', "$WslWorkspace/fixture-wsl.sh", $Id, $op)
    if ($arg) { $argv += $arg }
    $output = & $wsl @argv
    if ($LASTEXITCODE -ne 0) { throw "WSL fixture $op failed" }
    $output
}
function Wait-For([string]$description, [scriptblock]$check, [int]$seconds=10) { Wait-StandFor $description $check $seconds }

function Checked-Probe($exec, [string]$platform, [switch]$AllowEmptyAgentAuth) {
    if ($exec.code -ne 0 -or $exec.timed_out -or $exec.truncated) {
        $err = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($exec.stderr))
        throw "$platform preflight failed: $err"
    }
    $probe = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($exec.stdout)) | ConvertFrom-Json
    if ($probe.session -ne $session -or -not $probe.offline -or ($probe.authFilePresent -and -not ($AllowEmptyAgentAuth -and $probe.emptyAgentAuth)) -or $probe.credentialsPresent) {
        throw "$platform preflight did not prove isolation"
    }
    $probe
}

# Builds the run folder, starts the private Windows Core, registers the WSL Core as `fixture-wsl` and proves the
# isolation of both (private paths, offline, no credentials, inert Pi). Writes preflight.json.
function Invoke-Preflight {
    if (Test-Path $root) { throw 'Run ID already used; inspect or stop the existing fixture' }
    $null = New-Item -ItemType Directory -Path $root
    foreach ($dir in 'home','config','state','data','runtime','fake-bin','appdata','localappdata','app','agent','tmp') {
        $null = [IO.Directory]::CreateDirectory((Join-Path $root $dir))
    }
    Copy-Item -LiteralPath (Join-Path $workspace 'pi-stub.cmd') -Destination (Join-Path $root 'fake-bin/pi.cmd')
    $peerMachines = Wsl-Fixture list | ConvertFrom-Json
    if (@($peerMachines.machines).Count -ne 0) { throw 'WSL Core registry is not empty' }
    $peerStatus = Wsl-Fixture status | ConvertFrom-Json
    $pinned = [IO.File]::ReadAllLines((Join-Path (Split-Path -Parent $core) 'SHA256SUMS'))
    foreach ($pin in $pinned) {
        if ($pin -notmatch '^([a-f0-9]{64})  (herdr-core\.exe|hc\.exe|conpty/conpty\.dll|conpty/x64/OpenConsole\.exe)$') { throw 'Unexpected shared fixture binary manifest' }
        $hash, $relative = $Matches[1], $Matches[2]
        if ((Get-FileHash -LiteralPath (Join-Path (Split-Path -Parent $core) $relative)).Hash -ne $hash) { throw "Binary manifest mismatch for $relative" }
    }
    if (@($pinned).Count -ne 4 -or (Get-FileHash -LiteralPath $core).Hash -ne '20EF5DE5267DD799D9D236AEF98C184B5E8C35E662CE37D617534820F00A84F3') { throw 'Unexpected fixture Core pin' }
    $proc = Start-StandProcess $core @('serve') -Capture
    $null = $proc.StandardOutput.ReadToEndAsync()
    $null = $proc.StandardError.ReadToEndAsync()
    $procInfo = [ordered]@{ session=$session; pid=$proc.Id; executable=$core; started=$proc.StartTime.ToUniversalTime().ToString('o') }
    $procInfo | ConvertTo-Json | Set-Content -Encoding UTF8 (Join-Path $root 'core-pid.json')
    Start-Sleep -Milliseconds 750
    if ($proc.HasExited) { throw 'Private Windows Core exited before preflight' }
    $winMachines = Core-Json @('machine','ls')
    if (@($winMachines.machines).Count -ne 0) { throw 'Windows Core registry is not empty' }
    $win = Checked-Probe (Core-Json @('exec','--timeout','8','--',$ps,'-NoProfile','-NonInteractive','-ExecutionPolicy','Bypass','-File',(Join-Path $workspace 'probe-windows.ps1'),$root)) 'Windows'
    $nodeExe = 'C:\Program Files\nodejs\node.exe'
    if (-not (Test-Path -LiteralPath $nodeExe -PathType Leaf)) { throw 'Node.js is missing: the seeded USAGE panel needs it' }
    $nodeProc = Start-StandProcess $nodeExe @('--version') -Capture
    $nodeText = $nodeProc.StandardOutput.ReadToEnd().Trim()
    if (-not $nodeProc.WaitForExit(15000) -or $nodeProc.ExitCode -ne 0 -or $nodeText -notmatch '^v(\d+)\.(\d+)\.') { throw 'Node.js did not report a version' }
    if ([int]$Matches[1] -lt 22 -or ([int]$Matches[1] -eq 22 -and [int]$Matches[2] -lt 19)) { throw "Node.js $nodeText is older than 22.19" }
    $via = "$wsl -d $WslDistro --user user --exec /bin/bash $WslWorkspace/fixture-wsl.sh $Id connect"
    $peer = Core-Json @('machine','add','--via',$via,'--name',$peerName,'--session',$session)
    if ($peer.name -ne $peerName -or $peer.session -ne $session) { throw 'Unexpected peer registration' }
    $peerProbe = Checked-Probe (Core-Json @('exec','--on',$peerName,'--timeout','8','--','/usr/bin/python3',"$WslWorkspace/probe-wsl.py",$wslRoot)) 'Windows-to-WSL'
    $receipt = [ordered]@{
        session=$session; windowsCore=$procInfo; wslCore=$peerStatus
        windowsMachinesBefore=@($winMachines.machines); wslMachinesBefore=@($peerMachines.machines)
        windows=$win; peer=$peerProbe; peerName=$peer.name; nodeVersion=$nodeText
    }
    $receipt | ConvertTo-Json -Depth 9 | Set-Content -Encoding UTF8 (Join-Path $root 'preflight.json')
}

# Every stage re-proves that the Core, the peer and the isolation are still the ones the preflight saw.
function Assert-Route {
    $null = Assert-StandDesktop
    $prior = Read-Json (Join-Path $root 'preflight.json')
    $p = Get-Process -Id $prior.windowsCore.pid -ErrorAction Stop
    if ($prior.session -ne $session -or $p.Path -ne $core -or $p.StartTime.ToUniversalTime() -ne ([datetime]$prior.windowsCore.started).ToUniversalTime()) { throw 'Wrong Core or session' }
    if ((Get-FileHash -LiteralPath $core).Hash -ne '20EF5DE5267DD799D9D236AEF98C184B5E8C35E662CE37D617534820F00A84F3') { throw 'Wrong Windows Core hash' }
    $peerResult = Wsl-Fixture status | ConvertFrom-Json
    $registry = @((Core-Rpc 'machine.list' @{}).machines)
    $via = "$wsl -d $WslDistro --user user --exec /bin/bash $WslWorkspace/fixture-wsl.sh $Id connect"
    if ($peerResult.pid -ne $prior.wslCore.pid -or $registry.Count -ne 1 -or $registry[0].name -ne $peerName -or $registry[0].session -ne $session -or $registry[0].target -ne $via -or $registry[0].temporary) { throw 'Wrong fixture peer identity' }
    $win = Checked-Probe (Core-Json @('exec','--timeout','8','--',$ps,'-NoProfile','-NonInteractive','-ExecutionPolicy','Bypass','-File',(Join-Path $workspace 'probe-windows.ps1'),$root)) 'Windows'
    $peer = Checked-Probe (Core-Json @('exec','--on',$peerName,'--timeout','8','--','/usr/bin/python3',"$WslWorkspace/probe-wsl.py",$wslRoot,'--allow-empty-auth')) 'Windows-to-WSL' -AllowEmptyAgentAuth
    @{windows=$win; peer=$peer; registry=$registry}
}

# ---- agents ----------------------------------------------------------------------------------------------------

function Terminals { @((Core-Rpc 'terminal.list' @{all=$true}).terminals) }

# A leaf agent has its own tab. A helper (sub-agent or replica) names its owner and appears under it.
# $machine is the peer's name, or empty for an agent on "This computer" (the private Windows Core, inert PowerShell).
# $space and $tab override the generated space and tab ids of a leaf.
function New-SeedAgent([string]$slot, [string]$title, [string]$folder='Workbench', [string]$owner='', [string]$relation='subagent',
        [string]$machine=$peerName, [string]$space='', [string]$tab='') {
    $labels = @{$fixtureTag=$Id; 'fixture.slot'=$slot; 'herdr.seen'='0'}
    $local = !$machine
    $cwd = if ($local) { Join-Path $envMap.HOME $folder } else { "$wslRoot/home/$folder" }
    $argv = if ($local) {
        @($ps,'-NoProfile','-NonInteractive','-ExecutionPolicy','Bypass','-File',(Join-Path $workspace 'inert-windows.ps1'),'idle',$title)
    } else {
        @('/usr/bin/node',"$wslRoot/bin/node_modules/@earendil-works/pi-coding-agent/dist/cli.js",$slot,$title)
    }
    $params = @{cwd=$cwd; name=$slot; keep=$true; no_parent=$true; no_notify=$true; labels=$labels; argv=$argv}
    if (!$local) { $params.on = $machine }
    if ($owner) {
        $parent = $script:targets[$owner]
        if ($parent.machine -ne $machine) { throw 'Cross-machine edges are not part of this fixture' }
        $labels['herdr.helper-owner'] = @{terminal=$parent.address; session=$parent.session} | ConvertTo-Json -Compress
        $labels['herdr.relation'] = $relation
        $labels['herdr.helper-name'] = $title
        $params.no_parent = $false
        $params.parent = $parent.address.Split('/')[-1]
    } else {
        $labels['herdr.space'] = if ($space) { $space } else { "sp-compact-$($folder.ToLowerInvariant())" }
        $labels['herdr.tab'] = if ($tab) { $tab } else { "tb-compact-$slot" }
        $labels['herdr.helper-name'] = $title
    }
    $created = Core-Rpc 'terminal.run' $params
    if ($created.address -notmatch '^(fixture-wsl/)?t[a-z0-9]+$' -or ($local -and $created.address -match '/') -or (!$local -and $created.address -notmatch '^fixture-wsl/')) {
        throw "Unexpected address $($created.address)"
    }
    $terminal = Wait-For "$slot reported Pi/idle" {
        $record = Core-Rpc 'terminal.get' @{terminal=$created.address}
        if ($record.labels.$fixtureTag -ne $Id -or $record.state -ne 'live' -or !$record.pid) { return }
        if ($record.status.app -ne 'pi' -or $record.status.state -ne 'idle') { return }
        $record
    } $(if ($local) { 20 } else { 12 })
    $identity = @{version=1; pid=$terminal.pid; session="fixture-$slot"; sessionName=$title;
        rename=1; models=@(); startup='ready'}
    if ($owner) { $identity.helperSession = $identity.session }
    $identityJson = $identity | ConvertTo-Json -Compress
    $null = Core-Rpc 'terminal.label' @{terminal=$terminal.address; labels=@{'herdr.pi'=$identityJson}}
    $tabId = if ($local) { $labels.'herdr.tab' } else { "$peerName/$($labels.'herdr.tab')" }
    $script:targets[$slot] = @{address=$terminal.address; title=$title; tab=$tabId; machine=$machine;
        session=$identity.session; identityJson=$identityJson; pid=$terminal.pid; owner=$owner; relation=$relation}
}

function Assert-Identities {
    foreach ($target in $script:targets.Values) {
        $now = Core-Rpc 'terminal.get' @{terminal=$target.address}
        if ($now.address -cne $target.address -or $now.labels.$fixtureTag -cne $Id -or
            $now.state -cne 'live' -or $now.pid -ne $target.pid -or $now.labels.'herdr.pi' -cne $target.identityJson) {
            throw "Fixture Pi identity changed: $($target.address)"
        }
    }
}

# Moves one inert WSL agent to idle, working or blocked and waits until the Core and the App show it.
function Set-AgentState([string]$slot, [string]$state) {
    $null = Wsl-Fixture 'set-state' "$slot=$state"
    $null = Wait-For "$slot reported $state" {
        $r = Core-Rpc 'terminal.get' @{terminal=$script:targets[$slot].address}
        $r.status.state -eq $state -and $r.labels.$fixtureTag -ceq $Id
    } 9
}

function Remove-OwnTerminals {
    foreach ($record in @(Terminals)) {
        if ($record.labels.$fixtureTag -ne $Id) { throw "Refusing to remove unowned record $($record.address)" }
        if ($record.state -in @('live','waking','asleep')) { $null = Core-Rpc 'terminal.kill' @{terminal=$record.address} }
        $null = Core-Rpc 'terminal.rm' @{terminal=$record.address}
    }
}

# ---- the App home ----------------------------------------------------------------------------------------------

# Extracts the pinned plugins archive into the App home and writes settings, layout and the shared keys the scenario
# asks for (Get-HomeShared).
function Prepare-Home([string]$phase) {
    $pin = Read-Json (Join-Path $standHome "plugins\$PluginsName.archive.json")
    $preflight = Read-Json (Join-Path $root 'preflight.json')
    if ($pin.commit -cnotmatch '^[a-f0-9]{40}$' -or $pin.sha256 -cnotmatch '^[a-f0-9]{64}$') { throw 'Invalid archive pin' }
    if (!$preflight.peer.inertAgents) { throw 'Private inert agents were not verified' }
    $archiveFile = Join-Path $standHome "plugins\$PluginsName.tar.gz"
    $archiveDigest = (Get-FileHash -LiteralPath $archiveFile).Hash.ToLowerInvariant()
    if ($archiveDigest -cne $pin.sha256) { throw 'Fixture archive hash mismatch' }
    $source = Join-Path $root "$phase-extract"
    $null = [IO.Directory]::CreateDirectory($source)
    & "$system\tar.exe" -xf $archiveFile -C $source
    if ($LASTEXITCODE -ne 0) { throw 'Could not extract fixture mods' }
    $null = [IO.Directory]::CreateDirectory($appHome)
    foreach ($name in 'mods','layouts','themes','vendor','keys.json') {
        Copy-Item -LiteralPath (Join-Path $source $name) -Destination $appHome -Recurse
    }
    $settings = Read-Json (Join-Path $source 'settings.json')
    $settings | Add-Member -NotePropertyMembers @{
        core=$core; wsl=''; telemetry=$false; usage_enabled=$false; workflow_enabled=$true
        font='Cascadia Mono'; clipboard_write=$false; appearance=$appearance; copy_on_select=$false; sleep_enabled=$false
    } -Force
    $layout = Read-Json (Join-Path $source 'layouts/personal.json')
    $work = $layout.children | Where-Object id -eq 'work-area'
    $work.children = @($work.children | Where-Object id -ne 'paste-composer-capability')
    $homeName = Split-Path -Leaf $appHome
    Save-Json "$homeName/layouts/personal.json" $layout
    Save-Json "$homeName/settings.json" $settings
    Save-Json "$homeName/machines.json" @{}
    Save-Json "$homeName/update-notes.json" @{last_run='0.1.20'; presented=@('0.1.20')}
    Save-Json "$homeName/window.json" @{state='windowed'; bounds=@(20,20,1860,1020)}
    $shared = @{layout='personal'; 'frame.welcomed'='skipped'; 'sidebar.view'='collection'}
    foreach ($entry in (Get-HomeShared).GetEnumerator()) { $shared[$entry.Key] = $entry.Value }
    Save-Json "$homeName/shared.json" $shared
    Save-Json "$phase-input.json" @{phase=$phase; pluginsCommit=$pin.commit; inertAgents=$preflight.peer.inertAgents; archiveSha256=$archiveDigest; appSha256=$AppSha256}
    if ($script:SeedQuota) { Seed-Quota $phase }
}

# The USAGE panel needs no login or network. With HERDR_USAGE_SOURCE=windows the sidebar runs
# `node <app home>\mods\project-spaces\quota-service.mjs`. That service answers from the profile's cache file
# (<TEMP>\herdr-provider-quotas\<first 16 hex of SHA-256 of the Pi agent dir>\state.json) as long as it is not
# "due": same cache version, selection 'legacy', no profile stamp and an attempt time less than 5 minutes old.
# The seed puts the attempt time far in the future, so the service never starts Pi and never touches a credential.
# Resets are kept above 24 h so their text ("1d2h", "4d10h") does not change during a run.
function Seed-Quota([string]$phase) {
    $agentDir = [string]$envMap.PI_CODING_AGENT_DIR
    $sha = [Security.Cryptography.SHA256]::Create()
    try { $hex = [BitConverter]::ToString($sha.ComputeHash($utf8.GetBytes($agentDir))).Replace('-','').ToLowerInvariant() }
    finally { $sha.Dispose() }
    $folder = Join-Path (Join-Path $envMap.TEMP 'herdr-provider-quotas') $hex.Substring(0,16)
    $null = [IO.Directory]::CreateDirectory($folder)
    $now = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
    $hour = 3600000L
    function Meter([string]$label, [int]$minutes, [int]$left, [long]$resetsIn) {
        [ordered]@{label=$label; left=$left; text="$left% left"; windowMinutes=$minutes; resetsAt=($now + $resetsIn)}
    }
    function Provider([string]$id, [string]$name, $buckets) {
        [ordered]@{provider=$id; view=[ordered]@{name=$name; capturedAt=$now; buckets=@($buckets); metrics=@()}}
    }
    $state = [ordered]@{
        version=3; selection='legacy'; profileStamp=$null
        attemptedAt=($now + 30 * 24 * $hour); completedAt=$now
        results=@(
            (Provider 'anthropic' 'Claude' @((Meter '5 hours' 300 38 (26 * $hour + $hour / 2)), (Meter 'Week' 10080 59 (106 * $hour + $hour / 2)))),
            (Provider 'openai-codex' 'Codex' @((Meter '5 hours' 300 92 (27 * $hour + $hour / 2)), (Meter 'Week' 10080 77 (107 * $hour + $hour / 2))))
        )
    }
    [IO.File]::WriteAllText((Join-Path $folder 'state.json'), ($state | ConvertTo-Json -Depth 12), $utf8)
    # The collector, exactly as the App will run it, must now answer with both providers.
    $service = Join-Path (Join-Path (Join-Path $appHome 'mods') 'project-spaces') 'quota-service.mjs'
    $proc = Start-StandProcess 'C:\Program Files\nodejs\node.exe' @($service) -Capture
    $text = $proc.StandardOutput.ReadToEnd()
    $null = $proc.StandardError.ReadToEnd()
    if (!$proc.WaitForExit(30000) -or $proc.ExitCode -ne 0) { throw 'The seeded quota service did not run' }
    $providers = @(@($text | ConvertFrom-Json) | ForEach-Object { $_.provider })
    if (($providers -join ',') -cne 'anthropic,openai-codex') { throw "The seeded quota service answered $($providers -join ',')" }
    Save-Json "$phase-quota.json" @{cacheFolder=$folder; agentDir=$agentDir; answer=@($text | ConvertFrom-Json)}
}

# The App can briefly deny sharing while it replaces a saved key.
function Read-FixtureShared {
    $path = Join-Path $appHome 'shared.json'
    for ($attempt=0; $attempt -lt 12; $attempt++) {
        try { return (Read-Json $path) }
        catch {
            $cause = $_.Exception.GetBaseException()
            $code = $cause.HResult -band 0xffff
            if ($cause -isnot [IO.IOException] -or $code -notin @(32,33) -or $attempt -eq 11) { throw }
            Start-Sleep -Milliseconds 80
        }
    }
}
function Current-Mode { (Read-FixtureShared).'sidebar.view' }
function Set-Mode([string]$mode) {
    $null = Invoke-AppDo "project-spaces.$mode" @{}
    $null = Wait-For "sidebar $mode" { (Current-Mode) -eq $mode } 5
}
function Set-SidebarWidth([int]$width) {
    $null = Invoke-AppDo 'layout.resize' @{id='sidebar'; px=$width}
    Start-Sleep -Milliseconds 700
}

# Waits for the scenario's tab to exist in the App and selects it.
function Select-Fixture {
    $wantedTab = Get-SelectedTab
    $null = Wait-For 'the fixture tab appeared in the private App' {
        $world = Invoke-App @('ls') | ConvertFrom-Json
        $tabs = @($world.spaces | ForEach-Object { $_.tabs })
        $tabs.id -contains $wantedTab
    } 27
    $null = Invoke-AppDo 'tab.select' @{id=$wantedTab}
    $null = Wait-For 'the tab is selected' { (Get-AppStatus).tab -eq $wantedTab }
    Start-Sleep -Milliseconds 850
}

# The App of one stage: a fresh App home from the plugins archive, the App started with the gate, the tab selected.
function Start-FixtureApp([string]$phase, [switch]$NoGate) {
    $null = Assert-Route
    if ((Get-FileHash -LiteralPath $exe).Hash -ine $AppSha256) { throw 'Wrong App release hash' }
    $null = Start-StandApp -Gate:(!$NoGate) -Ready { param($s) $s.layout -eq 'personal' }
    $window = Get-StandWindow
    Save-Json "$phase.window.json" $window
    $window
}

function Invoke-Fixture {
    . (Join-Path $workspace "scenarios\$Scenario.ps1")
    $null = Assert-Route
    try {
        Seed-Fixture
        Save-Json 'targets.json' $script:targets
        Invoke-Scenario
    } finally {
        try {
            if ($script:Stand.Process) { $null = Stop-StandApp }
            Remove-OwnTerminals
            Save-Json '99-terminals-after.json' @{terminals=@(Terminals)}
        } finally { Save-Json '99-core-exit.json' (Core-Json @('server','stop')) }
    }
}
