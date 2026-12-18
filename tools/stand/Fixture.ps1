# Windows side of the stand fixture, dot-sourced by worker.ps1 inside a private desktop (LPT-2304).
# It starts Windows and WSL Cores, real Pi agents and an App seeded from a plugins archive.
# The caller sets $Id, $workspace, $Scenario and $PluginsName and calls Initialize-Fixture.
# A scenario file (scenarios\<name>.ps1) defines Seed-Fixture, Get-HomeShared, Get-SelectedTab and Invoke-Scenario.

$utf8 = New-Object Text.UTF8Encoding($false)

function Read-Json([string]$path) { [IO.File]::ReadAllText($path) | ConvertFrom-Json }

function Save-Json([string]$path, $value) {
    $text = $value | ConvertTo-Json -Depth 50
    [IO.File]::WriteAllText((Join-Path $root $path), $text, $utf8)
}

function Initialize-Fixture {
    $script:standHome = Split-Path -Parent $workspace
    $script:root = Join-Path $standHome "runs\run-$Id"
    $script:wslRoot = "$WslHome/runs/run-$Id"
    $script:WslWorkspace = "$WslHome/scripts"
    $script:WslDistro = 'Ubuntu'
    $script:session = $Id
    $script:core = Join-Path $CoreBuild 'herdr-core.exe'
    $script:system = Join-Path $env:SystemRoot 'System32'
    $script:windows = $env:SystemRoot
    $script:ps = Join-Path $system 'WindowsPowerShell/v1.0/powershell.exe'
    $script:wsl = Join-Path $system 'wsl.exe'
    $script:peerName = 'fixture-wsl'
    $script:appearance = if ($Id -match '-light') { 'light' } else { 'dark' }
    $script:fixtureTag = 'fixture.stand'
    $script:targets = [ordered]@{}
    # Pass the programs a small per-run environment, rather than inheriting the desktop's provider credentials.
    $script:envMap = @{}
    foreach ($name in @('PATH','SystemRoot','WINDIR','COMSPEC','PATHEXT','USERNAME','COMPUTERNAME',
            'PROCESSOR_ARCHITECTURE','NUMBER_OF_PROCESSORS','ProgramData','ProgramFiles','ProgramFiles(x86)',
            'PUBLIC','SystemDrive','OS','PRIVATE_DESKTOP_HOME')) {
        $value = [Environment]::GetEnvironmentVariable($name)
        if ($value) { $envMap[$name] = $value }
    }
    $envMap.PATH = (Read-Json (Join-Path $root 'profile/receipt.json')).piBinDir + ';' + $envMap.PATH
    $envMap.HOME = Join-Path $root 'profile/home'
    $envMap.USERPROFILE = $envMap.HOME
    $envMap.APPDATA = Join-Path $root 'profile/appdata'
    $envMap.LOCALAPPDATA = Join-Path $root 'profile/localappdata'
    $envMap.TEMP = Join-Path $root 'profile/tmp'
    $envMap.TMP = $envMap.TEMP
    $envMap.HERDR_APP_ID = $Id
    $envMap.HERDR_APP_HOME = Join-Path $envMap.HOME 'app'
    $envMap.HC_SESSION = $session
    $envMap.HC_NO_AUTOSTART = '1'
    $envMap.HC_NO_REGISTRY_ENV = '1'
    $envMap.PI_OFFLINE = '1'
    $envMap.HERDR_CORE_DIRS = Split-Path -Parent $core
    $envMap.HC_BIN = $core
    # A published App checks GitHub releases and replaces the staged Core with the latest release. A release server
    # that refuses connections turns that check off without changing the App: the checked pair stays the pair that runs.
    $envMap.HERDR_RELEASES_URL = 'http://127.0.0.1:9'
    $envMap.PI_CODING_AGENT_DIR = Join-Path $root 'profile/agent'
    $envMap.HERDR_USAGE_SOURCE = 'windows'
    if ($AppLog) { $envMap.HERDR_APP_LOG = $AppLog }
    $script:exe = (Resolve-Path -LiteralPath (Join-Path $AppBuild 'herdr-app.exe')).ProviderPath
    $script:appHome = $envMap.HERDR_APP_HOME
    $processEnv = @{} + $envMap
    $processEnv.Remove('HC_SOCKET')
    Initialize-Stand -Id $Desktop -Root $root -Exe $exe -PdExe $PdExe -EnvMap $processEnv
}

# The run's private desktop must exist, be live and be this process's: the runner lists it under this run ID.
function Assert-StandDesktop {
    $list = Invoke-StandPd @('list')
    $desktopName = if ($Desktop.StartsWith('pd-')) { $Desktop } else { "pd-$Desktop" }
    $mine = @($list.desktops | Where-Object { $_.desktop -ceq $desktopName })
    if ($mine.Count -ne 1 -or $mine[0].state -cne 'live') { throw "No live private desktop $desktopName" }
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
# Run an argv in the WSL side of this run. Use only explicit stand paths, not the user's Pi.
function Invoke-RealPiGuest([string[]]$argv) {
    $output = & $wsl -d $WslDistro --user user --exec @argv
    if ($LASTEXITCODE -ne 0) { throw "WSL command $($argv[0]) failed ($LASTEXITCODE)" }
    ($output -join "`n")
}
function Write-WslFixtureFile([string]$path, [string]$content) {
    $path64 = [Convert]::ToBase64String($utf8.GetBytes($path))
    $content64 = [Convert]::ToBase64String($utf8.GetBytes($content))
    # The Python program contains no shell-sensitive path or content and creates only this run's file.
    $program = "import base64,pathlib;p=pathlib.Path(base64.b64decode('$path64').decode());p.parent.mkdir(parents=True,exist_ok=True);p.write_bytes(base64.b64decode('$content64'))"
    $encoded = [Convert]::ToBase64String($utf8.GetBytes($program))
    $null = Invoke-RealPiGuest @('/usr/bin/python3','-c',"exec(__import__('base64').b64decode('$encoded'))")
}
function Get-WslReceipt {
    $json = Invoke-RealPiGuest @('/bin/cat',"$wslRoot/profile/receipt.json")
    $json | ConvertFrom-Json
}

# A distinct synthetic saved session for each seeded agent: no real history is read.
function New-FixtureSession([string]$slot, [string]$title, [string]$cwd, [bool]$local) {
    $id = "fixture-$slot"
    $time = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ss.fffZ')
    $header = @{type='session';version=3;id=$id;timestamp=$time;cwd=$cwd}
    $name = @{type='session_info';id='00000001';parentId=$null;timestamp=$time;name=$title}
    $content = ($header | ConvertTo-Json -Compress) + "`n" + ($name | ConvertTo-Json -Compress) + "`n"
    if ($local) {
        $directory = Join-Path $root 'profile/fixture-sessions'
        $null = [IO.Directory]::CreateDirectory($directory)
        $file = Join-Path $directory "$slot.jsonl"
        [IO.File]::WriteAllText($file, $content, $utf8)
    } else {
        $file = "$wslRoot/profile/fixture-sessions/$slot.jsonl"
        Write-WslFixtureFile $file $content
    }
    @{id=$id;path=$file}
}

# For scenarios that compare sidebar status glyphs, a Pi extension emits only the requested
# deterministic status over the same terminal protocol as Pi. The process is still real Pi.
function New-FixtureStateExtension([string]$slot) {
    $stateFile = "$wslRoot/home/.$slot-state"
    $file = "$wslRoot/profile/fixture-state/$slot.ts"
    $quoted = $stateFile | ConvertTo-Json -Compress
    $source = @"
import { readFileSync } from 'node:fs';
export default function(pi) {
  let previous = '';
  let timer;
  pi.on('session_start', async () => {
    timer = setInterval(() => {
      let state = 'idle';
      try { state = readFileSync($quoted, 'utf8').trim(); } catch (e) { if (e.code !== 'ENOENT') throw e; }
      if (state !== previous && ['idle', 'working', 'blocked'].includes(state)) {
        process.stdout.write('\x1b]7501;state=' + state + ':app=pi\x1b\\');
        previous = state;
      }
    }, 200);
  });
  pi.on('session_shutdown', async () => clearInterval(timer));
}
"@
    Write-WslFixtureFile $file $source
    $file
}

function Prepare-RealPi {
    $receipt = Get-WslReceipt
    @{pi='/usr/bin/node'; cli=$receipt.piEntrypoint; session=$receipt.session.id;
      sessionFile=$receipt.session.path; markerId=$receipt.session.markerId;
      work="$wslRoot/home/Workbench"; model='stand-model'; node='/usr/bin/node';
      verifier="$WslWorkspace/profile/verify-session.mjs"}
}

function Wait-For([string]$description, [scriptblock]$check, [int]$seconds=10) { Wait-StandFor $description $check $seconds }

function Start-FixtureCore {
    foreach ($dir in 'work', 'app', 'agent') {
        $null = [IO.Directory]::CreateDirectory((Join-Path $root $dir))
    }
    foreach ($dir in 'Workbench', 'Notes') {
        $null = [IO.Directory]::CreateDirectory((Join-Path $envMap.HOME $dir))
    }
    $script:coreProcess = Start-StandLoggedProcess $core @('serve') 'core-windows'
    Start-Sleep -Milliseconds 750
    if ($script:coreProcess.HasExited) { throw 'Windows Core exited during startup' }
    $via = "$wsl -d $WslDistro --user user --exec /bin/bash $WslWorkspace/fixture-wsl.sh $Id connect"
    $null = Core-Json @('machine','add','--via',$via,'--name',$peerName,'--session',$session)
}

# ---- agents ----------------------------------------------------------------------------------------------------

function Terminals { @((Core-Rpc 'terminal.list' @{all=$true}).terminals) }

# A leaf agent has its own tab. A helper (sub-agent or replica) names its owner and appears under it.
# $machine is the peer's name, or empty for an agent on "This computer".
# $space and $tab override the generated space and tab ids of a leaf.
function New-SeedAgent([string]$slot, [string]$title, [string]$folder='Workbench', [string]$owner='', [string]$relation='subagent',
        [string]$machine=$peerName, [string]$space='', [string]$tab='') {
    $labels = @{$fixtureTag=$Id; 'fixture.slot'=$slot; 'herdr.seen'='0'}
    $local = !$machine
    $cwd = if ($local) { Join-Path $envMap.HOME $folder } else { "$wslRoot/home/$folder" }
    $saved = New-FixtureSession $slot $title $cwd $local
    if ($local) {
        $pi = Read-Json (Join-Path $root 'profile/receipt.json')
        $argv = @('C:\Program Files\nodejs\node.exe', $pi.piEntrypoint)
    } else {
        $pi = Get-WslReceipt
        $argv = @('/usr/bin/node', $pi.piEntrypoint)
    }
    $argv += @('--offline','--session',$saved.path,'--no-builtin-tools','--no-skills','--no-prompt-templates',
        '--provider','stand','--model','stand-model','--thinking','off')
    if (!$local) { $argv += @('--extension',(New-FixtureStateExtension $slot)) }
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
    $started = [Diagnostics.Stopwatch]::StartNew()
    $created = Core-Rpc 'terminal.run' $params
    if ($created.address -notmatch '^(fixture-wsl/)?t[a-z0-9]+$' -or ($local -and $created.address -match '/') -or (!$local -and $created.address -notmatch '^fixture-wsl/')) {
        throw "Unexpected address $($created.address)"
    }
    $terminal = Wait-For "$slot reported real Pi/idle" {
        $record = Core-Rpc 'terminal.get' @{terminal=$created.address}
        if ($record.labels.$fixtureTag -ne $Id -or $record.state -ne 'live' -or !$record.pid -or !$record.labels.'herdr.pi') { return }
        if ($record.status.app -ne 'pi' -or $record.status.state -ne 'idle') { return }
        $identity = $record.labels.'herdr.pi' | ConvertFrom-Json
        if ($identity.session -cne $saved.id) { return }
        $record
    } 60
    $started.Stop()
    if (!$script:agentStartups) { $script:agentStartups = @() }
    $script:agentStartups += @{slot=$slot; side=$(if ($local) { 'windows' } else { 'wsl' }); seconds=$started.Elapsed.TotalSeconds}
    Save-Json 'agent-startup.json' $script:agentStartups
    $tabId = if ($local) { $labels.'herdr.tab' } else { "$peerName/$($labels.'herdr.tab')" }
    $script:targets[$slot] = @{address=$terminal.address; title=$title; tab=$tabId; machine=$machine;
        session=$saved.id; pid=$terminal.pid; owner=$owner; relation=$relation}
}

function Assert-Identities {
    foreach ($target in $script:targets.Values) {
        $now = Core-Rpc 'terminal.get' @{terminal=$target.address}
        if ($now.address -cne $target.address -or $now.labels.$fixtureTag -cne $Id -or
            $now.state -cne 'live' -or $now.pid -ne $target.pid -or !$now.labels.'herdr.pi') {
            throw "Fixture Pi identity changed: $($target.address)"
        }
        $pi = $now.labels.'herdr.pi' | ConvertFrom-Json
        if ($pi.session -cne $target.session) { throw "Fixture Pi session changed: $($target.address)" }
    }
}

# Sets a real WSL Pi's fixture status to idle, working or blocked for sidebar rendering.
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
    $homeName = "profile/home/app-$phase"
    $script:appHome = Join-Path $root $homeName
    $envMap.HERDR_APP_HOME = $script:appHome
    $pin = Read-Json (Join-Path $standHome "plugins\$PluginsName.archive.json")
    if ($pin.commit -cnotmatch '^[a-f0-9]{40}$' -or $pin.sha256 -cnotmatch '^[a-f0-9]{64}$') { throw 'Invalid archive pin' }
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
    foreach ($mod in 'stereo-view','paste-composer') {
        $destination = Join-Path $appHome "mods/$mod"
        if (Test-Path -LiteralPath $destination) { Remove-Item -LiteralPath $destination -Recurse -Force }
        Copy-Item -LiteralPath (Join-Path $root "snapshots/app-mods/mods/$mod") -Destination $destination -Recurse
    }
    $settings = Read-Json (Join-Path $source 'settings.json')
    $appCore = if ($phase -eq 'smoke') { "$wslRoot/core/app-core" } else { $core }
    $appWsl = if ($phase -eq 'smoke') { $WslDistro } else { '' }
    $settings | Add-Member -NotePropertyMembers @{
        core=$appCore; wsl=$appWsl; telemetry=$false; usage_enabled=$false; workflow_enabled=$true
        font='Cascadia Mono'; clipboard_write=$false; appearance=$appearance; copy_on_select=$false; sleep_enabled=$false
    } -Force
    $layout = Read-Json (Join-Path $source 'layouts/personal.json')
    if ($Scenario -ne 'smoke') {
        $work = $layout.children | Where-Object id -eq 'work-area'
        $work.children = @($work.children | Where-Object id -ne 'paste-composer-capability')
    }
    Save-Json "$homeName/layouts/personal.json" $layout
    Save-Json "$homeName/settings.json" $settings
    Save-Json "$homeName/machines.json" @{}
    Save-Json "$homeName/quota-profiles.json" @{profiles=@()}
    Save-Json "$homeName/update-notes.json" @{last_run='0.1.20'; presented=@('0.1.20')}
    Save-Json "$homeName/window.json" @{state='windowed'; bounds=@(20,20,1860,1020)}
    $shared = @{layout='personal'; 'frame.welcomed'='skipped'; 'sidebar.view'='collection'}
    foreach ($entry in (Get-HomeShared).GetEnumerator()) { $shared[$entry.Key] = $entry.Value }
    Save-Json "$homeName/shared.json" $shared
    $markerPath = Join-Path $root "$phase-input.json"
    $markerValue = @{phase=$phase; pluginsCommit=$pin.commit; archiveSha256=$archiveDigest}
    if (Test-Path -LiteralPath $markerPath) {
        $prior = Read-Json $markerPath
        if ($prior.phase -cne $phase -or $prior.pluginsCommit -cne $pin.commit -or $prior.archiveSha256 -cne $archiveDigest) {
            throw "Stale fixture marker: $phase-input.json"
        }
    }
    Save-Json "$phase-input.json" $markerValue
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

# The App can briefly deny sharing while it replaces a saved key. Only the requested
# stand value is projected: unrelated shared keys cannot be represented by PS 5 objects.
function Read-FixtureSharedValue([ValidateSet('sidebar.view','sidebar.color-settings','fixture.typography')][string]$Key) {
    $path = Join-Path $appHome 'shared.json'
    for ($attempt=0; $attempt -lt 12; $attempt++) {
        try { $text = [IO.File]::ReadAllText($path); break }
        catch {
            $cause = $_.Exception.GetBaseException()
            $code = $cause.HResult -band 0xffff
            if ($cause -isnot [IO.IOException] -or $code -notin @(32,33) -or $attempt -eq 11) { throw }
            Start-Sleep -Milliseconds 80
        }
    }
    # Base64 carries the snapshot over stdin without shell quoting or console code-page loss.
    $program = 'const fs=require("fs");const doc=JSON.parse(Buffer.from(fs.readFileSync(0,"utf8"),"base64").toString("utf8"));const key=process.argv[1];const value=doc!==null&&typeof doc==="object"&&Object.prototype.hasOwnProperty.call(doc,key)?doc[key]:null;process.stdout.write(JSON.stringify({value}));'
    $proc = Start-StandProcess 'C:\Program Files\nodejs\node.exe' @('-e', $program, $Key) -Capture -InputPipe
    try {
        $stdout = $proc.StandardOutput.ReadToEndAsync()
        $stderr = $proc.StandardError.ReadToEndAsync()
        $encoded = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($text))
        $write = $proc.StandardInput.WriteAsync($encoded)
        if (!$write.Wait(25000)) { throw 'Shared state parser input timed out' }
        $proc.StandardInput.Close()
        if (!$proc.WaitForExit(25000)) { throw 'Shared state parser timed out' }
        if ($proc.ExitCode -ne 0) { throw "Shared state parser failed (exit $($proc.ExitCode))" }
        return (($stdout.Result | ConvertFrom-Json -ErrorAction Stop).value)
    } finally {
        if (!$proc.HasExited) { $proc.Kill(); $proc.WaitForExit() }
        $proc.Dispose()
    }
}
function Current-Mode { Read-FixtureSharedValue 'sidebar.view' }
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
    $script:Stand.Env.HERDR_APP_HOME = $appHome
    $null = Start-StandApp -Gate:(!$NoGate) -Ready { param($s) $s.layout -eq 'personal' }
    $window = Get-StandWindow
    Save-Json "$phase.window.json" $window
    $window
}

function Invoke-Fixture {
    . (Join-Path $workspace "scenarios\$Scenario.ps1")
    try {
        Seed-Fixture
        Save-Json 'targets.json' $script:targets
        $winStatus = Core-Json @('server','status')
        $wslStatus = Wsl-Fixture 'status' | ConvertFrom-Json
        Save-Json 'fixture-identity.json' @{
            windows=@{pid=$winStatus.pid; holders=@($winStatus.holders | ForEach-Object { @{pid=$_.pid; instance=$_.instance} })}
            wsl=@{pid=$wslStatus.pid; holders=@($wslStatus.holders | ForEach-Object { @{pid=$_.pid; instance=$_.instance} })}
            targets=$script:targets
        }
        Invoke-Scenario
    } finally {
        try {
            if ($script:Stand.Process) { $null = Stop-StandApp }
            Remove-OwnTerminals
            $remaining = @(Terminals)
            Save-Json '99-terminals-after.json' @{terminals=$remaining}
            if ($remaining.Count -ne 0) { throw 'Fixture terminals remain after cleanup' }
        } finally { Save-Json '99-core-exit.json' (Core-Json @('server','stop')) }
    }
}
