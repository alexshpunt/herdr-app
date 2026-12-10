# Herdr App stand driver library (LPT-2304). Dot-source it inside a run that stand.sh started on a private
# desktop (`private-desktop.sh run`, LPT-2292); it needs no desktop lock.
#
# It drives a throwaway App only through `herdr-app` commands (`do`, `status`, `shot`, `ls`) and the machine
# runner's `windows` query. Nothing here posts window messages, reads the OS cursor or runs OCR: elements are found
# by id, label or role (`ui.find`), clicked and hovered where they are (`ui.click`, `ui.hover`), and the App's own
# `shot` is the capture. docs/test-surface.md lists the few checks that need the visible desktop instead.
#
# Usage:
#   . Stand.ps1
#   Initialize-Stand -Id $Id -Root $root -Exe $exe -PdExe $pdExe -EnvMap $envMap
#   Start-StandApp -Gate
#   Invoke-UiClick @{id='sidebar-view-hierarchy'}
#   $frame = Save-StandShot 'hierarchy'
#   Stop-StandApp

function Initialize-Stand {
    param(
        [Parameter(Mandatory=$true)][string]$Id,
        [Parameter(Mandatory=$true)][string]$Root,
        [Parameter(Mandatory=$true)][string]$Exe,
        [Parameter(Mandatory=$true)][string]$PdExe,
        [Parameter(Mandatory=$true)][hashtable]$EnvMap
    )
    $script:Stand = @{ Id=$Id; Root=$Root; Exe=$Exe; PdExe=$PdExe; Env=$EnvMap; Process=$null; Gate=$false; Logs=@{}; LogSerial=0 }
}

function Quote-StandArg([string]$value) {
    if ($value -ne '' -and $value -notmatch '[\s"]') { return $value }
    return '"' + (($value -replace '(\\*)"', '$1$1\"') -replace '(\\+)$', '$1$1') + '"'
}

# Starts a process with exactly the run's environment map (nothing of the caller's environment), in the working
# directory of the run's home. It inherits the run's private desktop and job from this script.
function Start-StandProcess([string]$Image, [string[]]$Arguments, [switch]$Capture, [switch]$InputPipe, [hashtable]$ExtraEnv=@{}) {
    $i = New-Object Diagnostics.ProcessStartInfo
    $i.FileName = $Image
    $i.Arguments = ($Arguments | ForEach-Object { Quote-StandArg $_ }) -join ' '
    $i.WorkingDirectory = $script:Stand.Env.HOME
    $i.UseShellExecute = $false
    $i.CreateNoWindow = $true
    $i.RedirectStandardOutput = $Capture.IsPresent
    $i.RedirectStandardError = $Capture.IsPresent
    if ($Capture) {
        $i.StandardOutputEncoding = [Text.Encoding]::UTF8
        $i.StandardErrorEncoding = [Text.Encoding]::UTF8
    }
    $i.RedirectStandardInput = $InputPipe.IsPresent
    $i.EnvironmentVariables.Clear()
    foreach ($key in $script:Stand.Env.Keys) { $i.EnvironmentVariables[[string]$key] = [string]$script:Stand.Env[$key] }
    foreach ($key in $ExtraEnv.Keys) { $i.EnvironmentVariables[[string]$key] = [string]$ExtraEnv[$key] }
    [Diagnostics.Process]::Start($i)
}

# Drain both pipes directly to disk while the child runs. ReadToEndAsync would retain an
# unbounded debug log in the worker, and waiting for process exit first can fill a pipe.
function Start-StandLoggedProcess([string]$Image, [string[]]$Arguments, [string]$Name, [hashtable]$ExtraEnv=@{}) {
    if ($Name -cnotmatch '^[a-z0-9][a-z0-9-]*$') { throw 'Invalid stand log name' }
    $stdoutPath = Join-Path $script:Stand.Root "$Name.stdout.log"
    $stderrPath = Join-Path $script:Stand.Root "$Name.stderr.log"
    $out = $null; $err = $null; $process = $null
    try {
        $out = New-Object IO.FileStream($stdoutPath, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::Read, 1, [IO.FileOptions]::Asynchronous)
        $err = New-Object IO.FileStream($stderrPath, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::Read, 1, [IO.FileOptions]::Asynchronous)
        $process = Start-StandProcess $Image $Arguments -Capture -ExtraEnv $ExtraEnv
        $outTask = $process.StandardOutput.BaseStream.CopyToAsync($out)
        $errTask = $process.StandardError.BaseStream.CopyToAsync($err)
        $script:Stand.Logs[$process.Id] = @{ Out=$out; Err=$err; Tasks=@($outTask, $errTask) }
        $process
    } catch {
        if ($process -and !$process.HasExited) { $process.Kill(); $process.WaitForExit() }
        if ($out) { $out.Dispose() }
        if ($err) { $err.Dispose() }
        throw
    }
}

# A descendant may inherit a pipe: do not hang stand cleanup forever waiting for EOF.
function Finish-StandLog([Diagnostics.Process]$Process) {
    $log = $script:Stand.Logs[$Process.Id]
    if (!$log) { return }
    try {
        if (![Threading.Tasks.Task]::WaitAll([Threading.Tasks.Task[]]$log.Tasks, 5000)) {
            $Process.StandardOutput.Close()
            $Process.StandardError.Close()
            throw 'Stand log pipes did not close after process exit'
        }
        $log.Out.Flush()
        $log.Err.Flush()
    } finally {
        $log.Out.Dispose()
        $log.Err.Dispose()
        $script:Stand.Logs.Remove($Process.Id)
    }
}
# Runs a command of the machine runner (private-desktop.exe) and returns its JSON object; an {"ok":false} answer throws.
function Invoke-StandPd([string[]]$Arguments) {
    $i = New-Object Diagnostics.ProcessStartInfo
    $i.FileName = $script:Stand.PdExe
    $i.Arguments = ($Arguments | ForEach-Object { Quote-StandArg $_ }) -join ' '
    $i.UseShellExecute = $false
    $i.CreateNoWindow = $true
    $i.RedirectStandardOutput = $true
    $i.RedirectStandardError = $true
    $p = [Diagnostics.Process]::Start($i)
    $out = $p.StandardOutput.ReadToEndAsync()
    $err = $p.StandardError.ReadToEndAsync()
    if (!$p.WaitForExit(20000)) { $p.Kill(); throw "private-desktop $($Arguments[0]) timed out" }
    $answer = $out.Result | ConvertFrom-Json
    if (!$answer.ok) { throw "private-desktop $($Arguments[0]) refused: $($answer.error) $($err.Result)" }
    $answer
}

function Wait-StandFor([string]$Description, [scriptblock]$Check, [int]$Seconds=10) {
    $until = [DateTime]::UtcNow.AddSeconds($Seconds)
    do {
        $value = & $Check
        if ($value) { return $value }
        Start-Sleep -Milliseconds 250
    } while ([DateTime]::UtcNow -lt $until)
    throw "Timed out: $Description"
}

# ---- the App process -------------------------------------------------------------------------------------------

function Invoke-App([string[]]$Arguments, [int]$TimeoutMs=25000) {
    $p = $script:Stand.Process
    if (!$p -or $p.HasExited) { throw 'No owned stand App' }
    $proc = Start-StandProcess $script:Stand.Exe $Arguments -Capture -InputPipe
    $stdout = $proc.StandardOutput.ReadToEndAsync()
    $stderr = $proc.StandardError.ReadToEndAsync()
    $proc.StandardInput.Close()
    if (!$proc.WaitForExit($TimeoutMs)) { $proc.Kill(); throw "Timeout: herdr-app $($Arguments[0])" }
    if ($proc.ExitCode -ne 0) { throw "herdr-app $($Arguments -join ' ') failed: $($stderr.Result) $($stdout.Result)" }
    $stdout.Result
}

# `herdr-app do NAME JSON`; the answer is parsed.
function Invoke-AppDo([string]$Name, $Value=@{}, [int]$TimeoutMs=25000) {
    $json = $Value | ConvertTo-Json -Depth 50 -Compress
    $text = Invoke-App -Arguments @('do', $Name, $json) -TimeoutMs $TimeoutMs
    if ($text) { $text | ConvertFrom-Json } else { $null }
}

function Get-AppStatus { Invoke-App @('status') | ConvertFrom-Json }

# Starts the App on this run's private desktop. -Gate sets HERDR_TEST_INPUT=1 (the test surface); without it the
# commands are refused, which is what a gate-off check needs. -Scale is the render scale override the App arms at
# start (HERDR_TEST_SCALE_FACTOR), so app.test_scale can switch it later.
function Start-StandApp {
    param([switch]$Gate, [string]$Scale='1.0', [hashtable]$ExtraEnv=@{}, [scriptblock]$Ready, [int]$ReadySeconds=18)
    $s = $script:Stand
    $appEnv = @{ HERDR_TEST_SCALE_FACTOR=$Scale }
    if ($Gate) { $appEnv.HERDR_TEST_INPUT = '1' }
    foreach ($key in $ExtraEnv.Keys) { $appEnv[$key] = $ExtraEnv[$key] }
    $s.LogSerial++
    $name = 'app-{0:D3}' -f $s.LogSerial
    $p = Start-StandLoggedProcess $s.Exe @() $name $appEnv
    $s.Process = $p
    $s.Gate = $Gate.IsPresent
    $last = [ordered]@{ window=$false; status=$null; statusError=$null }
    try {
        $null = Wait-StandFor 'a ready App with a window on the private desktop' {
            if ($p.HasExited) { throw "App exited before it was ready: $($p.ExitCode)" }
            $last.window = [bool](Get-StandWindowRecord)
            if (!$last.window) { return }
            try {
                $status = Get-AppStatus
                $last.status = $status
                $last.statusError = $null
                if (@($status.errors).Count -ne 0) { return }
                if ($Ready) { if (& $Ready $status) { return $true } else { return } }
                return $true
            } catch { $last.statusError = $_.Exception.Message }
        } $ReadySeconds
    } catch {
        $failure = $_
        if (!$p.HasExited) { Stop-StandApp | Out-Null } else { Finish-StandLog $p; $s.Process = $null }
        $last.stdout = "$name.stdout.log"
        $last.stderr = "$name.stderr.log"
        [IO.File]::WriteAllText((Join-Path $s.Root 'app-startup-error.json'), ($last | ConvertTo-Json -Depth 20))
        throw $failure
    }
    $p
}

function Stop-StandApp {
    $p = $script:Stand.Process
    if (!$p) { return }
    if (!$p.HasExited) {
        try { $null = Invoke-AppDo 'app.quit' @{} } catch { if (!$p.HasExited) { $null = $p.CloseMainWindow() } }
        if (!$p.WaitForExit(6500)) { $p.Kill(); $null = $p.WaitForExit(4500) }
    }
    if (!$p.HasExited) { throw 'Stand App did not exit' }
    Finish-StandLog $p
    $script:Stand.Process = $null
    @{ pid=$p.Id; exited=$p.HasExited; status=$p.ExitCode }
}

# ---- the window (the machine runner's `windows`; sizes in App pixels come from window.state) -------------------

function Get-StandWindowRecord {
    $p = $script:Stand.Process
    if (!$p -or $p.HasExited) { return $null }
    @((Invoke-StandPd @('windows', '--desktop', $script:Stand.Id)).windows | Where-Object { $_.pid -eq $p.Id })[0]
}

# The App's window on this run's desktop: identity (desktop, pid, hwnd, start time), and with the gate open the
# client size and render scale as the App itself reports them.
function Get-StandWindow {
    $p = $script:Stand.Process
    $w = Get-StandWindowRecord
    if (!$w) { throw 'The stand App has no window on the private desktop' }
    $window = [ordered]@{
        desktop=$script:Stand.Id; pid=$p.Id; hwnd=$w.hwnd; image=$p.Path; startedUtc=$p.StartTime.ToUniversalTime().ToString('o')
    }
    if ($script:Stand.Gate) {
        $state = Invoke-AppDo 'window.state' @{}
        $window.client = @([int]$state.client.width, [int]$state.client.height)
        $window.scale = $state.scale
        $window.dpi = $state.dpi
    }
    $window
}

function Assert-StandWindow($Expected) {
    $seen = Get-StandWindow
    if ($seen.desktop -cne $Expected.desktop -or $seen.pid -ne $Expected.pid -or $seen.hwnd -ne $Expected.hwnd -or
        $seen.image -ine $Expected.image -or $seen.startedUtc -cne $Expected.startedUtc) {
        throw 'Stand desktop, PID, HWND, image or process start time changed'
    }
    $seen
}

# ---- structured input ------------------------------------------------------------------------------------------

function Set-StandScale([double]$Factor) {
    $null = Invoke-AppDo 'app.test_scale' @{factor=$Factor}
    Start-Sleep -Milliseconds 400
}

function Send-StandKeys([string]$Keys, [int]$SettleMs=450) {
    $null = Invoke-AppDo 'ui.key' @{keys=$Keys; settle_ms=$SettleMs}
}

function Move-StandPointer([double]$X, [double]$Y, [int]$SettleMs=0) {
    $null = Invoke-AppDo 'ui.pointer' @{action='move'; x=$X; y=$Y; settle_ms=$SettleMs}
}

# ---- elements --------------------------------------------------------------------------------------------------

# $Selector is a hashtable of ui.find arguments: id, label, contains, role, nth.
function Find-UiElements($Selector) {
    $answer = Invoke-AppDo 'ui.find' $Selector
    @($answer.matches)
}

# The one element that fits, or $null when none or several do.
function Get-UiElement($Selector) {
    $found = @(Find-UiElements $Selector)
    if ($found.Count -eq 1) { $found[0] } else { $null }
}

function Invoke-UiClick($Selector, [int]$SettleMs=450, [string]$Button='left') {
    $call = @{} + $Selector
    $call.settle_ms = $SettleMs
    if ($Button -ne 'left') { $call.button = $Button }
    Invoke-AppDo 'ui.click' $call
}

# Rests the pointer on an element for $RestMs after the move, as a hand does, so hover state and tooltips show.
function Invoke-UiHover($Selector, [int]$RestMs=250) {
    Invoke-AppDo 'ui.hover' (@{} + $Selector + @{settle_ms=$RestMs})
}

function Wait-UiElement($Selector, [string]$Until='present', [int]$TimeoutMs=3000) {
    Invoke-AppDo 'ui.wait' (@{} + $Selector + @{until=$Until; timeout_ms=$TimeoutMs})
}

# ---- frames ----------------------------------------------------------------------------------------------------

function Get-PngSize([string]$Path) {
    $png = [IO.File]::ReadAllBytes($Path)
    if ($png.Length -lt 24 -or [BitConverter]::ToString($png[0..7]) -ne '89-50-4E-47-0D-0A-1A-0A' -or
        [Text.Encoding]::ASCII.GetString($png,12,4) -cne 'IHDR') { throw 'Expected an App PNG screenshot' }
    @(16,20 | ForEach-Object { $b = $png[$_..($_+3)]; [Array]::Reverse($b); [BitConverter]::ToInt32($b,0) })
}

# The App's own screenshot of its client area, with a sidecar <name>.json (status, size, SHA-256).
function Save-StandShot([string]$Name, $Extra=@{}) {
    $status = Get-AppStatus
    if (@($status.errors).Count -ne 0) { throw "Stand App reported errors: $($status.errors -join '; ')" }
    $file = Join-Path $script:Stand.Root "$Name.png"
    $null = Invoke-App @('shot', $file)
    $frame = [ordered]@{ file="$Name.png"; size=@(Get-PngSize $file); sha256=(Get-FileHash -LiteralPath $file).Hash.ToLowerInvariant() }
    $sidecar = [ordered]@{ frame=$frame; status=$status; extra=$Extra }
    [IO.File]::WriteAllText((Join-Path $script:Stand.Root "$Name.json"), ($sidecar | ConvertTo-Json -Depth 20), (New-Object Text.UTF8Encoding($false)))
    $frame
}
