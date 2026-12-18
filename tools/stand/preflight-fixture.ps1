# Prepare the fixture inputs in scratch without a desktop, App, Core or live profile.
# The production Stand.ps1 and Fixture.ps1 functions do the work; this script only
# supplies the scratch paths and the selected scenario's scenario file.
param(
    [Parameter(Mandatory=$true)][string]$Id,
    [Parameter(Mandatory=$true)][string]$Root,
    [Parameter(Mandatory=$true)][string]$WslRoot,
    [Parameter(Mandatory=$true)][string]$Workspace,
    [Parameter(Mandatory=$true)][string]$StandHome,
    [Parameter(Mandatory=$true)][string]$Scenario,
    [Parameter(Mandatory=$true)][string]$PluginsName,
    [Parameter(Mandatory=$true)][string]$Core,
    [string]$Appearance = 'dark'
)
$ErrorActionPreference = 'Stop'
. (Join-Path $Workspace 'Stand.ps1')
. (Join-Path $Workspace 'Fixture.ps1')
$script:root = $Root
$root = $Root
$script:standHome = $StandHome
$workspace = $Workspace
$script:WslWorkspace = $Workspace
$script:wslRoot = $WslRoot
$script:WslDistro = 'Ubuntu'
$script:session = $Id
$script:core = $Core
$script:system = Join-Path $env:SystemRoot 'System32'
$script:windows = $env:SystemRoot
$script:ps = Join-Path $system 'WindowsPowerShell/v1.0/powershell.exe'
$script:wsl = Join-Path $system 'wsl.exe'
$script:peerName = 'fixture-wsl'
$script:appearance = $Appearance
$script:fixtureTag = 'fixture.stand'
$script:targets = [ordered]@{}
$script:envMap = @{
    HOME = (Join-Path $root 'home')
    USERPROFILE = (Join-Path $root 'home')
    APPDATA = (Join-Path $root 'appdata')
    LOCALAPPDATA = (Join-Path $root 'localappdata')
    TEMP = (Join-Path $root 'tmp')
    TMP = (Join-Path $root 'tmp')
    HERDR_APP_HOME = (Join-Path $root 'profile/home/app-preflight')
    PI_CODING_AGENT_DIR = (Join-Path $root 'profile/agent')
    HC_SESSION = $Id
    PI_OFFLINE = '1'
    HERDR_RELEASES_URL = 'http://127.0.0.1:9'
}
$script:appHome = $envMap.HERDR_APP_HOME
$script:SeedQuota = $false
foreach ($name in 'home','appdata','localappdata','tmp') {
    $null = [IO.Directory]::CreateDirectory((Join-Path $root $name))
}
Initialize-Stand -Id $Id -Root $Root -Exe (Join-Path $Root 'no-app.exe') -PdExe (Join-Path $Root 'no-pd.exe') -EnvMap $script:envMap
. (Join-Path $Workspace "scenarios/$Scenario.ps1")
Prepare-Home $Scenario
$marker = Read-Json (Join-Path $root "$Scenario-input.json")
if ($marker.phase -cne $Scenario) { throw 'Fixture marker was not written for the selected scenario' }
Write-Output 'fixture-prepared'
