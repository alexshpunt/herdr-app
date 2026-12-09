# Entry of a stand run, started by stand.sh through `private-desktop.sh run` (LPT-2292): this process, the fixture
# Cores and the App all live on the run's private desktop and in its job, so stopping the desktop ends them all.
# It writes <run>.worker.json (stage, error) next to the run folder and exits 0 only when every check passed.
param(
    [Parameter(Mandatory=$true)][ValidatePattern('^[a-z0-9][a-z0-9-]{5,31}$')][string]$Id,
    [Parameter(Mandatory=$true)][ValidateSet('states','settings','typography','typography-recheck')][string]$Scenario,
    [Parameter(Mandatory=$true)][ValidatePattern('^[a-z0-9-]{1,32}$')][string]$PluginsName,
    [Parameter(Mandatory=$true)][ValidatePattern('^[a-f0-9]{64}$')][string]$AppSha256,
    [Parameter(Mandatory=$true)][string]$PdExe
)
$ErrorActionPreference = 'Stop'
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
    $expected = ((Get-Content -LiteralPath "$exe.sha256" -Raw).Trim() -split '\s+')[0].ToLowerInvariant()
    if ($expected -cne $AppSha256 -or (Get-FileHash -LiteralPath $exe).Hash -ine $expected) { throw 'Wrong App release hash' }
    $receipt.appSha256 = $expected
    foreach ($stage in 'preflight', 'run') {
        $receipt.stage = $stage
        Save-Receipt
        if ($stage -eq 'preflight') { Invoke-Preflight } else { Invoke-Fixture }
    }
    $receipt.stage = 'complete'
    Save-Receipt
    exit 0
} catch {
    $receipt.error = "$($_ | Out-String)$($_.ScriptStackTrace)"
    Save-Receipt
    exit 1
}
