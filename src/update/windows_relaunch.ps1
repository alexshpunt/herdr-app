$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$maxAttempts = 3
$readyTimeoutMs = 30000
$probeTimeoutMs = 2000

function Write-Log($Message) {
    [Console]::WriteLine(('{0:O} {1}' -f [DateTimeOffset]::Now, $Message))
}

# Windows PowerShell's .NET launcher can forward the device prefix to the
# child, unlike ShellExecute. Use a normal path when it fits in MAX_PATH.
function Get-LaunchPath($Path) {
    $ordinary = $Path
    if ($Path.StartsWith('\\?\UNC\', [StringComparison]::OrdinalIgnoreCase)) {
        $ordinary = '\\' + $Path.Substring(8)
    } elseif ($Path -match '^\\\\\?\\[A-Za-z]:\\') {
        $ordinary = $Path.Substring(4)
    }
    if ($ordinary.Length -lt 260) { return $ordinary }
    return $Path
}

function Read-AppStatus($Exe, $TimeoutMs) {
    $probe = [Diagnostics.Process]::new()
    $probe.StartInfo.FileName = Get-LaunchPath $Exe
    $probe.StartInfo.Arguments = 'status'
    $probe.StartInfo.UseShellExecute = $false
    $probe.StartInfo.CreateNoWindow = $true
    $probe.StartInfo.RedirectStandardOutput = $true
    $probe.StartInfo.RedirectStandardError = $true
    try {
        if (!$probe.Start()) { return }
        $stdout = $probe.StandardOutput.ReadToEndAsync()
        $stderr = $probe.StandardError.ReadToEndAsync()
        if (!$probe.WaitForExit($TimeoutMs)) {
            if (!$probe.HasExited) { $probe.Kill() }
            return
        }
        if ($probe.ExitCode -eq 0 -and $stdout.Wait($TimeoutMs)) {
            $reply = ConvertFrom-Json -InputObject $stdout.Result
            if ($null -ne $reply.layout) { return $reply }
        }
    } catch {
        # The socket is not ready yet, or the executable could not run the probe.
    } finally {
        $probe.Dispose()
    }
}

# Returns "dead" for another launch attempt, or stops on ready, occupied or stuck.
function Invoke-AppLaunch($Exe, $Label, $KeepOnTimeout) {
    try {
        $app = Start-Process -FilePath $Exe -WorkingDirectory ([IO.Directory]::GetCurrentDirectory()) -PassThru
    } catch {
        Write-Log "$Label Start-Process failed: $_"
        return 'dead'
    }

    try {
        $appPid = $app.Id
        # Keep the original process handle for exit codes and timeout cleanup.
        $null = $app.Handle
        Write-Log "$Label Start-Process succeeded; PID $appPid"
        $clock = [Diagnostics.Stopwatch]::StartNew()
        while (!$app.HasExited -and $clock.ElapsedMilliseconds -lt $readyTimeoutMs) {
            $remaining = $readyTimeoutMs - $clock.ElapsedMilliseconds
            $status = Read-AppStatus $Exe ([int][Math]::Max(1, [Math]::Min($probeTimeoutMs, $remaining)))
            if ($status -and $status.pid -and $status.pid -ne $appPid) {
                Write-Log "$Label control socket already answered from another App (PID $($status.pid)); recovery stopped"
                return 'occupied'
            }
            if ($status -and !$app.HasExited) {
                Write-Log "$Label PID $appPid answered status"
                return 'ready'
            }
            if (!$app.WaitForExit(250)) { continue }
        }
        if ($app.HasExited) {
            Write-Log "$Label PID $appPid exited ($($app.ExitCode)) before answering status"
            return 'dead'
        }

        Write-Log "$Label PID $appPid did not answer status within ${readyTimeoutMs}ms"
        if ($KeepOnTimeout) { return 'stuck' }
        # Kill only the process this attempt started, never its process tree.
        try {
            $app.Kill()
            if ($app.WaitForExit(5000)) { return 'dead' }
        } catch {
            if ($app.HasExited) { return 'dead' }
            Write-Log "$Label could not stop PID ${appPid}: $_"
        }
        Write-Log "$Label PID $appPid is still running; recovery stopped"
        return 'stuck'
    } finally {
        $app.Dispose()
    }
}

function Restore-PreviousApp($Install, $OldPid) {
    $backup = "$Install.old"
    $failed = "$Install.failed-$OldPid-$PID"
    $previousExe = [IO.Path]::Combine($backup, 'herdr-app.exe')
    if (![IO.File]::Exists($previousExe)) {
        Write-Log "Previous executable is unavailable: $previousExe"
        return
    }

    try {
        [IO.Directory]::Move($Install, $failed)
        [IO.Directory]::Move($backup, $Install)
        Write-Log "Restored previous installation to $Install; failed installation kept at $failed"
        $previousExe = [IO.Path]::Combine($Install, 'herdr-app.exe')
    } catch {
        Write-Log "Could not restore the install folder: $_"
        # If both moves did not complete, leave the failed version at the
        # canonical path where possible and try running the backup directly.
        if (![IO.Directory]::Exists($Install) -and [IO.Directory]::Exists($failed)) {
            try { [IO.Directory]::Move($failed, $Install) }
            catch { Write-Log "Could not put the failed installation back: $_" }
        }
    }
    $result = Invoke-AppLaunch $previousExe 'Previous App' $true
    if ($result -eq 'dead') {
        Write-Log "Fallback failed; open the previous executable manually: $previousExe"
    }
}

try {
    $oldPid = [int]$env:HERDR_UPDATE_OLD_PID
    $install = $env:HERDR_UPDATE_ROOT
    $previousVersion = $env:HERDR_UPDATE_PREVIOUS_VERSION
    $testFailures = [int]$env:HERDR_UPDATE_TEST_FAILURES
    Remove-Item Env:HERDR_UPDATE_OLD_PID,Env:HERDR_UPDATE_ROOT,Env:HERDR_UPDATE_PREVIOUS_VERSION,Env:HERDR_UPDATE_TEST_FAILURES -ErrorAction SilentlyContinue
    Write-Log "Relaunch helper started after swap to $($env:HERDR_APP_UPDATE_EXPECTED); waiting for old PID $oldPid"
    $old = Get-Process -Id $oldPid -ErrorAction SilentlyContinue
    if ($old -and !$old.WaitForExit(30000)) {
        throw "The old App (PID $oldPid) did not exit; it was left running"
    }

    $exe = [IO.Path]::Combine($install, 'herdr-app.exe')
    for ($attempt = 1; $attempt -le $maxAttempts; $attempt++) {
        $candidate = $exe
        if ($attempt -le $testFailures) { $candidate = "$exe.update-test-missing" }
        $result = Invoke-AppLaunch $candidate "Update attempt $attempt/$maxAttempts" $false
        if ($result -ne 'dead') { return }
        if ($attempt -lt $maxAttempts) { Start-Sleep -Milliseconds (500 * $attempt) }
    }
    Write-Log 'All update launch attempts failed'
    if (Read-AppStatus $exe $probeTimeoutMs) {
        Write-Log 'Another App already answered status; installation left in place'
        return
    }

    $env:HERDR_APP_UPDATE_EXPECTED = $previousVersion
    Restore-PreviousApp $install $oldPid
} catch {
    Write-Log "Relaunch helper stopped: $_"
    exit 1
}
