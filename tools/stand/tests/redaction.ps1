# The saved JSON keeps terminal facts but never keeps the Pi socket credential.
param([Parameter(Mandatory=$true)][string]$FixtureScript)
$ErrorActionPreference = 'Stop'
. $FixtureScript
$root = Join-Path ([IO.Path]::GetTempPath()) ("stand-redaction-test-" + [Guid]::NewGuid().ToString('N'))
$null = [IO.Directory]::CreateDirectory($root)
try {
    $token = 'x' * 64
    $label = @{pid=42; token=$token; socket="herdr-agent-42-$token"} | ConvertTo-Json -Compress
    $record = @{pid=42; labels=@{'herdr.pi'=$label; 'herdr.view'='tui'}}
    Save-Json 'record.json' $record
    $raw = [IO.File]::ReadAllText((Join-Path $root 'record.json'))
    if ($raw.Contains($token)) { throw 'Saved terminal record contains its routing token' }
    $saved = $raw | ConvertFrom-Json
    $pi = $saved.labels.'herdr.pi' | ConvertFrom-Json
    if ($saved.pid -ne 42 -or $saved.labels.'herdr.view' -ne 'tui' -or $pi.pid -ne 42) { throw 'Terminal facts changed' }
    if ($pi.token -ne '[redacted]') { throw 'Token is not redacted' }
    if (!$record.labels.'herdr.pi'.Contains($token)) { throw 'The live record was modified' }
    if (![IO.File]::ReadAllText((Join-Path $root '.stand-routing-secrets')).Contains($token)) { throw 'The export registry lost the token' }
    Write-Output 'stand JSON redaction: PASS'
} finally { Remove-Item -LiteralPath $root -Recurse -Force }
