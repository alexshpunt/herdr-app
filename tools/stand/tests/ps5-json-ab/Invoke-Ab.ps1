# Offline test only. The caller verifies this harness hash before invoking it.
param(
    [Parameter(Mandatory=$true)][string]$Original,
    [Parameter(Mandatory=$true)][string]$OriginalSha256,
    [Parameter(Mandatory=$true)][string]$Candidate,
    [Parameter(Mandatory=$true)][string]$CandidateSha256,
    [Parameter(Mandatory=$true)][string]$ScratchRoot
)
$ErrorActionPreference = 'Stop'

function Assert-Hash([string]$Path, [string]$Expected) {
    if ($Expected -notmatch '^[a-fA-F0-9]{64}$') { throw 'Invalid fixture SHA-256' }
    $actual = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
    if ($actual -ine $Expected) { throw 'Fixture SHA-256 mismatch' }
    return $actual.ToLowerInvariant()
}

function Write-Shared([string]$Path, [string]$Json) {
    [IO.File]::WriteAllText($Path, $Json, [Text.UTF8Encoding]::new($false))
}

# The real job launcher is unavailable in this isolated test. Permit only the pinned Node image.
function Start-StandProcess([string]$Image, [string[]]$Arguments, [switch]$Capture, [switch]$InputPipe) {
    $node = 'C:\Program Files\nodejs\node.exe'
    if ($Image -ine $node -or !$Capture -or !$InputPipe -or $Arguments.Count -ne 3 -or $Arguments[0] -cne '-e') {
        throw 'Harness refused an unexpected process launch'
    }
    $info = New-Object Diagnostics.ProcessStartInfo
    $info.FileName = $node
    $info.Arguments = ($Arguments | ForEach-Object {
        if ($_ -ne '' -and $_ -notmatch '[\s"]') { $_ }
        else { '"' + (($_ -replace '(\\*)"', '$1$1\"') -replace '(\\+)$', '$1$1') + '"' }
    }) -join ' '
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.StandardOutputEncoding = [Text.Encoding]::UTF8
    $info.StandardErrorEncoding = [Text.Encoding]::UTF8
    $info.WorkingDirectory = $appHome
    $info.EnvironmentVariables.Clear()
    $info.EnvironmentVariables['SystemRoot'] = $env:SystemRoot
    $info.EnvironmentVariables['HOME'] = $appHome
    $info.EnvironmentVariables['TEMP'] = $appHome
    $info.EnvironmentVariables['TMP'] = $appHome
    return [Diagnostics.Process]::Start($info)
}

function Read-TestView([string]$Mode) {
    if ($Mode -eq 'original') { return (Read-FixtureShared).'sidebar.view' }
    return (Read-FixtureSharedValue 'sidebar.view')
}

function Assert-Retry([string]$SharedPath, [string]$Mode) {
    Write-Shared $SharedPath '{"sidebar.view":"collection"}'
    $lock = [IO.File]::Open($SharedPath, [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
    try {
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $failure = $null
        try { $null = Read-TestView $Mode } catch { $failure = $_ }
        $clock.Stop()
        if (!$failure) { throw 'An exclusively locked shared file unexpectedly succeeded' }
        $cause = $failure.Exception.GetBaseException()
        if ($cause -isnot [IO.IOException] -or ($cause.HResult -band 0xffff) -notin @(32, 33)) {
            throw 'The locked-file failure was not a Windows sharing violation'
        }
        # Eleven 80 ms waits must elapse before the twelfth failure.
        if ($clock.ElapsedMilliseconds -lt 800) { throw 'The sharing violation was not retried' }
    } finally { $lock.Dispose() }
    $unlocked = Read-TestView $Mode
    if ($unlocked -cne 'collection') { throw 'Unlocked file was not read' }
}

function Assert-Malformed([string]$SharedPath, [string]$Mode) {
    Write-Shared $SharedPath '{"broken":'
    $failure = $null
    try { $null = Read-TestView $Mode } catch { $failure = $_ }
    if (!$failure) { throw 'Malformed JSON was accepted' }
}

function Invoke-Original([string]$Path, [string]$appHome) {
    . $Path
    $sharedPath = Join-Path $appHome 'shared.json'
    Assert-Retry $sharedPath 'original'
    Assert-Malformed $sharedPath 'original'
    Write-Shared $sharedPath '{"sidebar.agentCounts":{"machines":{"":{"live":2}}}}'
    $failure = $null
    try { $null = Read-FixtureShared } catch { $failure = $_ }
    if (!$failure) { throw 'Original unexpectedly accepted the empty JSON name' }
    $id = $failure.FullyQualifiedErrorId
    $category = [string]$failure.CategoryInfo.Category
    if ($id -ne 'Argument,Microsoft.PowerShell.Commands.ConvertFromJsonCommand' -or $category -ne 'InvalidArgument') {
        throw "Original error did not match the recorded error shape: $id / $category"
    }
    return @{ errorId=$id; errorCategory=$category; retry=$true; malformedRejected=$true }
}

function Invoke-Candidate([string]$Path, [string]$appHome) {
    . $Path
    $sharedPath = Join-Path $appHome 'shared.json'
    Assert-Retry $sharedPath 'candidate'
    Assert-Malformed $sharedPath 'candidate'

    $unicode = [string]([char]0x00e9) + [char]0x4e2d
    $json = '{"__type":"root-value","sidebar.view":"collection","sidebar.color-settings":{"highlight":"both","generated":true},"fixture.typography":{"action":"UNICODE","steps":7,"error":null},"sidebar.agentCounts":{"machines":{"":{"live":2},"fixture-wsl":{"live":8},"Fixture-wsl":{"live":9}}},"unrelated":{"__type":"nested-value","array":[true,null,"value"]}}'.Replace('UNICODE', $unicode)
    Write-Shared $sharedPath $json
    $before = (Get-FileHash -LiteralPath $sharedPath -Algorithm SHA256).Hash
    $view = Read-FixtureSharedValue 'sidebar.view'
    $settings = Read-FixtureSharedValue 'sidebar.color-settings'
    $typography = Read-FixtureSharedValue 'fixture.typography'
    if ($view -cne 'collection' -or $settings.highlight -cne 'both' -or $settings.generated -ne $true) {
        throw 'Sidebar values changed'
    }
    if ($typography.action -cne $unicode -or $typography.steps -ne 7 -or $null -ne $typography.error) {
        throw 'Typography or UTF-8 data changed'
    }
    $after = (Get-FileHash -LiteralPath $sharedPath -Algorithm SHA256).Hash
    if ($before -cne $after) { throw 'Reading changed the original shared JSON bytes' }

    Write-Shared $sharedPath '{"sidebar.view":"collection"}'
    if ($null -ne (Read-FixtureSharedValue 'fixture.typography')) { throw 'Missing key was not null' }
    Write-Shared $sharedPath '{"fixture.typography":{"":1,"Name":2,"name":3}}'
    $failure = $null
    try { $null = Read-FixtureSharedValue 'fixture.typography' } catch { $failure = $_ }
    if (!$failure) { throw 'An unrepresentable selected value was silently accepted' }
    return @{ extracted=$true; utf8=$true; siblingBytesUnchanged=$true; missingIsNull=$true;
              unrepresentableRejected=$true; retry=$true; malformedRejected=$true }
}

if ($PSVersionTable.PSVersion.Major -ne 5 -or $PSVersionTable.PSEdition -ne 'Desktop') {
    throw 'This packet requires Windows PowerShell 5 Desktop'
}
$originalHash = Assert-Hash $Original $OriginalSha256
$candidateHash = Assert-Hash $Candidate $CandidateSha256
$scratch = Get-Item -LiteralPath $ScratchRoot
if (!$scratch.PSIsContainer) { throw 'Scratch root must be an existing directory owned by this job' }
$appHome = Join-Path $scratch.FullName ('stand-ps5-ab-' + [Guid]::NewGuid().ToString('N'))
$result = [ordered]@{
    protocol = 'stand-ps5-json-ab-v1'
    os = [Environment]::OSVersion.VersionString
    machine = [Environment]::MachineName
    clrVersion = [Environment]::Version.ToString()
    pid = $PID
    psVersion = $PSVersionTable.PSVersion.ToString()
    psEdition = $PSVersionTable.PSEdition
    originalSha256 = $originalHash
    candidateSha256 = $candidateHash
    actualSharedBytesRetained = $false
    outcome = 'failed'
    stage = 'scratch'
}
$failure = $null
try {
    $null = [IO.Directory]::CreateDirectory($appHome)
    $result.stage = 'node-identity'
    $node = 'C:\Program Files\nodejs\node.exe'
    $nodeHash = Assert-Hash $node '14319838b3f355e0398c13569a90270bce4fc68f25189f58c59b03dadae0e6d5'
    $versionProcess = Start-StandProcess $node @('-e', 'console.log(process.version)', 'version') -Capture -InputPipe
    try {
        $versionProcess.StandardInput.Close()
        $version = $versionProcess.StandardOutput.ReadToEnd().Trim()
        $versionError = $versionProcess.StandardError.ReadToEnd()
        $versionProcess.WaitForExit()
        if ($versionProcess.ExitCode -ne 0 -or !$version -or $versionError) { throw 'Cannot determine Node version' }
    } finally { $versionProcess.Dispose() }
    $result.node = @{ path=$node; sha256=$nodeHash; version=$version }
    $result.stage = 'original'
    $result.original = Invoke-Original $Original $appHome
    $result.stage = 'candidate'
    $result.candidate = Invoke-Candidate $Candidate $appHome
    $result.stage = 'complete'
    $result.outcome = 'passed'
} catch {
    $failure = $_
    $result.errorId = $failure.FullyQualifiedErrorId
    $result.errorType = $failure.Exception.GetType().FullName
} finally {
    try {
        if (Test-Path -LiteralPath $appHome) { Remove-Item -LiteralPath $appHome -Recurse -Force }
        if (Test-Path -LiteralPath $appHome) { throw 'Scratch cleanup failed' }
        $result.scratchRemoved = $true
    } catch {
        $result.scratchRemoved = $false
        $result.outcome = 'failed'
        $result.stage = 'cleanup'
        $result.errorId = $_.FullyQualifiedErrorId
        $failure = $_
    }
}
$result | ConvertTo-Json -Depth 10 -Compress
if ($failure) { exit 1 }
