# Entry of a stand run, started by stand.sh through `private-desktop.sh run` (LPT-2292): this process, the fixture
# Cores and the App all live on the run's private desktop and in its job, so stopping the desktop ends them all.
# It writes <run>.worker.json (stage, error) next to the run folder and exits 0 only when every check passed.
param(
    [Parameter(Mandatory=$true)][ValidatePattern('^[a-z0-9][a-z0-9-]{5,31}$')][string]$Id,
    [Parameter(Mandatory=$true)][ValidateSet('states','settings','typography')][string]$Scenario,
    [Parameter(Mandatory=$true)][ValidatePattern('^[a-z0-9-]{1,32}$')][string]$PluginsName,
    [Parameter(Mandatory=$true)][string]$PdExe,
    [Parameter(Mandatory=$true)][string]$WslHome,
    [string]$PdHome = ''
)
$ErrorActionPreference = 'Stop'
if ($PdHome) { $env:PRIVATE_DESKTOP_HOME = $PdHome }
$workspace = $PSScriptRoot
$log = Join-Path (Split-Path -Parent $workspace) "runs\$Id.worker.json"
$receipt = [ordered]@{ id=$Id; scenario=$Scenario; windowsSession=[Diagnostics.Process]::GetCurrentProcess().SessionId; pid=$PID; stage='start' }
function Save-Receipt { [IO.File]::WriteAllText($log, ($receipt | ConvertTo-Json -Depth 6)) }
try {
    $null = [IO.Directory]::CreateDirectory((Split-Path -Parent $log))
    . (Join-Path $workspace 'Stand.ps1')
    . (Join-Path $workspace 'Fixture.ps1')
    Initialize-Fixture
    $receipt.desktop = (Assert-StandDesktop).desktop
    $receipt.stage = 'start-core'
    Save-Receipt
    Start-FixtureCore
    $coreManifest = Read-Json (Join-Path $root 'core/manifest.json')
    $winVersion = (Invoke-Private $core @('--version')).Trim()
    $linux = Wsl-Fixture identity | ConvertFrom-Json
    $receipt.core = @{windows=@{commit=$coreManifest.commit; run_id=$coreManifest.run_id; version=$winVersion}; linux=$linux}
    $appManifest = Read-Json (Join-Path $root 'app-build/manifest.json')
    $receipt.app = @{commit=$appManifest.commit; run_id=$appManifest.run_id}
    $receipt.stage = 'run'
    Save-Receipt
    Invoke-Fixture
    $receipt.stage = 'complete'
    Save-Receipt
    exit 0
} catch {
    $receipt.error = "$($_ | Out-String)$($_.ScriptStackTrace)"
    Save-Receipt
    exit 1
}
