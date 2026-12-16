# Verifies that every prepared stage uses a private App home and seeds it there.
param([Parameter(Mandatory=$true)][string]$FixtureScript)
$ErrorActionPreference = 'Stop'
. $FixtureScript
$standHome = Join-Path ([IO.Path]::GetTempPath()) ("stand-home-test-" + [Guid]::NewGuid().ToString('N'))
$root = Join-Path $standHome 'run'
$system = Join-Path $env:SystemRoot 'System32'
$PluginsName = 'fixture'
$envMap = @{HOME=(Join-Path $root 'profile/home')}
# The old fixture kept this value unless a scenario explicitly replaced it.
$appHome = Join-Path $root 'app-smoke'
$envMap.HERDR_APP_HOME = $appHome
$appearance = 'dark'
$core = 'fixture-core'
$wslRoot = '/fixture'
$WslDistro = 'Ubuntu'
function Get-HomeShared { @{fixture='seeded'} }
try {
    $source = Join-Path $standHome 'archive-source'
    foreach ($dir in @('plugins', 'archive-source/mods', 'archive-source/layouts', 'archive-source/themes', 'archive-source/vendor', 'run/snapshots/app-mods/mods/stereo-view', 'run/snapshots/app-mods/mods/paste-composer', 'archive-source/mods/paste-composer')) {
        $null = [IO.Directory]::CreateDirectory((Join-Path $standHome $dir))
    }
    [IO.File]::WriteAllText((Join-Path $source 'mods/paste-composer/old.js'), 'old archive version')
    foreach ($mod in 'stereo-view','paste-composer') {
        [IO.File]::WriteAllText((Join-Path $root "snapshots/app-mods/mods/$mod/main.js"), "selected $mod")
    }
    [IO.File]::WriteAllText((Join-Path $source 'settings.json'), '{}')
    [IO.File]::WriteAllText((Join-Path $source 'keys.json'), '{}')
    [IO.File]::WriteAllText((Join-Path $source 'layouts/personal.json'), '{"children":[{"id":"work-area","children":[{"id":"paste-composer-capability"}]}]}')
    $archive = Join-Path $standHome 'plugins/fixture.tar.gz'
    & "$system\tar.exe" -czf $archive -C $source .
    if ($LASTEXITCODE -ne 0) { throw 'Could not create fixture archive' }
    $pin = @{commit=('a' * 40); sha256=(Get-FileHash -LiteralPath $archive).Hash.ToLowerInvariant()}
    [IO.File]::WriteAllText((Join-Path $standHome 'plugins/fixture.archive.json'), ($pin | ConvertTo-Json))
    foreach ($phase in @('smoke', 'candidate', 'settings', 'workflow', 'typography')) {
        $Scenario = if ($phase -eq 'smoke') { 'smoke' } else { 'fixture' }
        Prepare-Home $phase
        $expected = Join-Path $envMap.HOME "app-$phase"
        if ($appHome -ne $expected -or $envMap.HERDR_APP_HOME -ne $expected) { throw "App home is not private for $phase" }
        foreach ($file in @('settings.json', 'layouts/personal.json', 'machines.json', 'shared.json')) {
            if (!(Test-Path -LiteralPath (Join-Path $expected $file))) { throw "Missing $file for $phase" }
        }
        if ((Read-Json (Join-Path $expected 'shared.json')).fixture -ne 'seeded') { throw "Missing shared seed for $phase" }
        $quotaProfiles = Read-Json (Join-Path $expected 'quota-profiles.json')
        if (@($quotaProfiles.PSObject.Properties).Count -ne 1 -or
            $null -eq $quotaProfiles.profiles -or $quotaProfiles.profiles -isnot [array] -or
            $quotaProfiles.profiles.Count -ne 0) { throw "Quota profiles are not empty for $phase" }
        foreach ($mod in 'stereo-view','paste-composer') {
            $actual = [IO.File]::ReadAllText((Join-Path $expected "mods/$mod/main.js"))
            if ($actual -cne "selected $mod") { throw "Wrong $mod snapshot for $phase" }
        }
        if (Test-Path -LiteralPath (Join-Path $expected 'mods/paste-composer/old.js')) { throw 'Archive composer was not replaced' }
        $children = @((Read-Json (Join-Path $expected 'layouts/personal.json')).children[0].children)
        $hasComposer = @($children | Where-Object id -eq 'paste-composer-capability').Count -eq 1
        if ($hasComposer -ne ($phase -eq 'smoke')) { throw "Unexpected composer layout for $phase" }
    }
    Write-Output 'stand app home: PASS'
} finally {
    Remove-Item -LiteralPath $standHome -Recurse -Force -ErrorAction SilentlyContinue
}
