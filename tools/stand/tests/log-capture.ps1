# Exercises stand process capture with real pipes larger than the OS pipe buffer.
param([Parameter(Mandatory=$true)][string]$StandScript)
$ErrorActionPreference = 'Stop'
. $StandScript
$root = Join-Path ([IO.Path]::GetTempPath()) ("stand-log-test-" + [Guid]::NewGuid().ToString('N'))
$null = [IO.Directory]::CreateDirectory($root)
try {
    Initialize-Stand -Id 'log-test' -Root $root -Exe 'unused.exe' -PdExe 'unused.exe' -EnvMap @{HOME=$root; SystemRoot=$env:SystemRoot}
    $powershell = Join-Path $env:SystemRoot 'System32/WindowsPowerShell/v1.0/powershell.exe'
    $code = '[Console]::Out.Write($env:STAND_LOG_PROBE + ("o" * 1048576)); [Console]::Error.Write("error-marker" + ("e" * 1048576))'
    $process = Start-StandLoggedProcess $powershell @('-NoProfile', '-NonInteractive', '-Command', $code) 'probe' @{STAND_LOG_PROBE='out-marker'}
    if (!$process.WaitForExit(30000)) { $process.Kill(); throw 'Logged child blocked while writing its output' }
    if ($process.ExitCode -ne 0) { throw "Logged child exited $($process.ExitCode)" }
    Finish-StandLog $process
    $stdout = [IO.File]::ReadAllText((Join-Path $root 'probe.stdout.log'))
    $stderr = [IO.File]::ReadAllText((Join-Path $root 'probe.stderr.log'))
    if ($stdout.Length -ne (1048576 + 10) -or !$stdout.StartsWith('out-marker')) { throw 'stdout was lost or truncated' }
    if ($stderr.Length -ne (1048576 + 12) -or !$stderr.StartsWith('error-marker')) { throw 'stderr was lost or truncated' }
    # The worker may die before the App exits. Bytes already emitted must be on
    # disk while the child is alive, not held until ReadToEnd completes.
    $code = '[Console]::Error.Write("live-marker"); [Console]::Error.Flush(); Start-Sleep -Seconds 30'
    $running = Start-StandLoggedProcess $powershell @('-NoProfile', '-NonInteractive', '-Command', $code) 'running' @{}
    try {
        $until = [DateTime]::UtcNow.AddSeconds(10)
        $path = Join-Path $root 'running.stderr.log'
        while ([DateTime]::UtcNow -lt $until -and (Get-Item -LiteralPath $path).Length -lt 11) {
            Start-Sleep -Milliseconds 50
        }
        $stream = New-Object IO.FileStream($path, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
        $reader = New-Object IO.StreamReader($stream)
        try { $live = $reader.ReadToEnd() } finally { $reader.Dispose() }
        if ($live -ne 'live-marker') { throw 'live output not preserved before process exit' }
    } finally {
        if (!$running.HasExited) { $running.Kill(); $running.WaitForExit() }
        Finish-StandLog $running
    }
    Write-Output 'stand log capture: PASS'
} finally {
    Remove-Item -LiteralPath $root -Recurse -Force
}
