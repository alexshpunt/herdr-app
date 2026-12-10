# Entry of a stand run, started by stand.sh through `private-desktop.sh run` (LPT-2292): this process, the fixture
# Cores and the App all live on the run's private desktop and in its job, so stopping the desktop ends them all.
# It writes <run>.worker.json (stage, error) next to the run folder and exits 0 only when every check passed.
param(
    [Parameter(Mandatory=$true)][ValidatePattern('^[a-z0-9][a-z0-9-]{5,31}$')][string]$Id,
    [Parameter(Mandatory=$true)][ValidatePattern('^[a-z0-9][a-z0-9-]{0,31}$')][string]$Scenario,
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
function Save-Receipt { [IO.File]::WriteAllText($log, ($receipt | ConvertTo-Json -Depth 50)) }
try {
    $null = [IO.Directory]::CreateDirectory((Split-Path -Parent $log))
    if (!(Test-Path -LiteralPath (Join-Path $workspace "scenarios/$Scenario.ps1") -PathType Leaf) -or
        !(Test-Path -LiteralPath (Join-Path $workspace "scenarios/$Scenario.provider.json") -PathType Leaf)) {
        throw "Scenario or provider missing: $Scenario"
    }
    . (Join-Path $workspace 'Stand.ps1')
    . (Join-Path $workspace 'Fixture.ps1')
    Initialize-Fixture
    $receipt.desktop = (Assert-StandDesktop).desktop
    $receipt.stage = 'start-provider'
    Save-Receipt
    $provider = Start-StandProcess 'C:\Program Files\nodejs\node.exe' @((Join-Path $workspace 'provider/host.mjs'), (Join-Path $root 'profile/agent'), (Join-Path $workspace "scenarios/$Scenario.provider.json")) -Capture
    $null = $provider.StandardOutput.ReadToEndAsync()
    $providerErrors = $provider.StandardError.ReadToEndAsync()
    $null = Wait-StandFor 'Windows fake provider' {
        if ($provider.HasExited) { throw "Windows provider exited: $($providerErrors.Result)" }
        Test-Path (Join-Path $root 'profile/agent/models.json')
    } 30
    $receipt.stage = 'start-core'
    Save-Receipt
    Start-FixtureCore
    $coreManifest = Read-Json (Join-Path $root 'core/manifest.json')
    $winVersion = (Invoke-Private $core @('--version')).Trim()
    $linux = Wsl-Fixture identity | ConvertFrom-Json
    $receipt.core = @{windows=@{commit=$coreManifest.commit; run_id=$coreManifest.run_id; version=$winVersion}; linux=$linux}
    $appManifest = Read-Json (Join-Path $root 'app-build/manifest.json')
    $receipt.app = @{commit=$appManifest.commit; run_id=$appManifest.run_id}
    $receipt.pi = @{ windows=(Read-Json (Join-Path $root 'profile/receipt.json')); wsl=(Get-WslReceipt) }
    $receipt.stage = 'run'
    Save-Receipt
    $scenarioTime = [Diagnostics.Stopwatch]::StartNew()
    try { Invoke-Fixture } finally {
        $scenarioTime.Stop()
        $receipt.scenarioSeconds = $scenarioTime.Elapsed.TotalSeconds
        $receipt.agentStartups = @($script:agentStartups)
    }
    $receipt.stage = 'complete'
    Save-Receipt
    exit 0
} catch {
    $receipt.error = "$($_ | Out-String)$($_.ScriptStackTrace)"
    Save-Receipt
    exit 1
} finally {
    if ($provider -and !$provider.HasExited) { $provider.Kill(); $provider.WaitForExit() }
}
