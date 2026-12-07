param([Parameter(Mandatory=$true)][string]$Root)
$ErrorActionPreference = 'Stop'
$Root = [IO.Path]::GetFullPath($Root)
$expected = @{
    HOME = 'home'; USERPROFILE = 'home'; PI_CODING_AGENT_DIR = 'agent'
    XDG_CONFIG_HOME = 'config'; XDG_STATE_HOME = 'state'; XDG_RUNTIME_DIR = 'runtime'
    XDG_DATA_HOME = 'data'; APPDATA = 'appdata'; LOCALAPPDATA = 'localappdata'
    TMP = 'tmp'; TEMP = 'tmp'; HERDR_APP_HOME = 'app'
}
$paths = @{}
foreach ($key in $expected.Keys) {
    $want = Join-Path $Root $expected[$key]
    if ([Environment]::GetEnvironmentVariable($key) -ne $want) { throw "Private path mismatch: $key" }
    $paths[$key] = $want
}
if ($HOME -ne $paths.HOME -or $env:PI_OFFLINE -ne '1' -or $env:HERDR_USAGE_SOURCE -ne 'windows') {
    throw 'Unexpected PowerShell home, offline mode, or quota source'
}
$first = $env:PATH.Split(';')[0]
if ($first -ne (Join-Path $Root 'fake-bin')) { throw 'Unexpected PATH prefix' }
$bad = [bool](@(Get-ChildItem Env: | Where-Object Name -Match 'TOKEN|SECRET|PASSWORD|PASSWD|CREDENTIAL|API_KEY|PRIVATE_KEY|SSH_AUTH_SOCK').Count)
$auth = (Test-Path (Join-Path $paths.PI_CODING_AGENT_DIR 'auth.json')) -or
    (Test-Path (Join-Path $paths.HOME '.pi/agent/auth.json'))
if ($bad -or $auth) { throw 'Fixture is not credential-free' }
$pi = (Get-Command pi -CommandType Application).Source
if ($pi -ne (Join-Path $first 'pi.cmd')) { throw 'Unexpected Pi resolution' }
$stub = (& $pi).Trim()
if ($LASTEXITCODE -ne 0 -or $stub -ne 'fixture-pi-windows-inert') { throw 'Unexpected Pi stub' }
[ordered]@{
    session=$env:HC_SESSION; paths=$paths; firstPath=$first; offline=$true
    usageSource=$env:HERDR_USAGE_SOURCE; authFilePresent=$auth; credentialsPresent=$bad
    pi=$pi; stub=$stub
} | ConvertTo-Json -Compress -Depth 4

