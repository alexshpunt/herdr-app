# Resizes the window of one Herdr App instance between 8 sizes, `-Rounds` times, `-PauseMs` apart, and
# writes "<unix ms> <width>x<height>" per step to `-Log`. Run it in the desktop session (for example from
# an Interactive scheduled task); the instance is found by the folder of its exe.
param(
  [Parameter(Mandatory)][string]$ExeFolder,
  [Parameter(Mandatory)][string]$Log,
  [int]$Rounds = 3,
  [int]$PauseMs = 600
)
Add-Type @'
using System; using System.Runtime.InteropServices;
public class ResizeBenchWin {
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int cx, int cy, uint f);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
}
'@
$proc = Get-Process herdr-app | Where-Object { $_.Path -like "$ExeFolder*" -and $_.MainWindowHandle -ne 0 } | Select-Object -First 1
if (-not $proc) { throw "no herdr-app window under $ExeFolder" }
$h = $proc.MainWindowHandle
[ResizeBenchWin]::ShowWindow($h, 1) | Out-Null   # un-maximize
$sizes = @(@(1250,780), @(1900,1150), @(1400,900), @(1800,1000), @(1300,820), @(1700,1100), @(1500,950), @(1250,780))
$log = @()
for ($r = 0; $r -lt $Rounds; $r++) {
  foreach ($s in $sizes) {
    [ResizeBenchWin]::SetWindowPos($h, [IntPtr]::Zero, 40, 40, $s[0], $s[1], 0x0014) | Out-Null  # no z-order change, no activation
    $log += "$([DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()) $($s[0])x$($s[1])"
    Start-Sleep -Milliseconds $PauseMs
  }
}
$log | Set-Content $Log
