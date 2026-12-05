# Runs the Windows update helper against native stand-ins, without an App or Core.
$ErrorActionPreference = 'Stop'
$temp = Join-Path ([IO.Path]::GetTempPath()) "herdr-update-test-$([guid]::NewGuid().ToString('N'))"
$root = Join-Path $temp "fixture [with spaces]'"
$null = [IO.Directory]::CreateDirectory($root)

function Assert($Condition, $Message) {
    if (!$Condition) { throw $Message }
}

function New-Installation($Path, $Mode) {
    $null = [IO.Directory]::CreateDirectory($Path)
    [IO.File]::WriteAllText([IO.Path]::Combine($Path, 'mode'), $Mode)
    if ($Mode -ne 'missing') {
        [IO.File]::Copy($fixture, [IO.Path]::Combine($Path, 'herdr-app.exe'))
    }
}

function Test-Relaunch($Mode, $ExpectedLaunches, $Restored) {
    $case = [IO.Path]::Combine($root, $Mode)
    $install = [IO.Path]::Combine($case, 'herdr-app')
    New-Installation $install $Mode
    New-Installation "$install.old" 'previous'
    $env:HERDR_FIXTURE_LAUNCHES = [IO.Path]::Combine($case, 'launches')
    $env:HERDR_UPDATE_ROOT = "\\?\$install"
    $env:HERDR_UPDATE_OLD_PID = [int]::MaxValue.ToString()
    $env:HERDR_APP_UPDATE_EXPECTED = '2'
    $env:HERDR_UPDATE_PREVIOUS_VERSION = '1'
    $env:HERDR_UPDATE_TEST_FAILURES = $null
    $log = [IO.Path]::Combine($temp, "$Mode.log")
    try {
        $helper = Start-Process -FilePath $powerShell -ArgumentList "-NoProfile -NonInteractive -EncodedCommand $encoded" -PassThru -NoNewWindow -RedirectStandardOutput $log
        $null = $helper.Handle
        if (!$helper.WaitForExit(45000)) {
            $helper.Kill()
            $null = $helper.WaitForExit(5000)
            throw "$Mode helper did not exit"
        }

        Assert ($helper.ExitCode -eq 0) "$Mode helper exited $($helper.ExitCode)"
        $launches = [IO.File]::ReadAllLines($env:HERDR_FIXTURE_LAUNCHES)
        Assert (($launches -replace ':.*') -join ',' -eq $ExpectedLaunches) "$Mode launched the wrong processes: $launches"
        $ready = [int][IO.File]::ReadAllText([IO.Path]::Combine($install, 'ready'))
        Assert (($launches[-1] -split ':')[1] -eq $ready) "$Mode left someone other than the last App running"
        Assert ($null -ne (Get-Process -Id $ready -ErrorAction SilentlyContinue)) "$Mode did not leave a responding App"
        Assert ([IO.Directory]::Exists("$install.old") -ne $Restored) "$Mode left the wrong installation in place"
        if ($Restored) {
            Assert ([IO.File]::ReadAllText([IO.Path]::Combine($install, 'mode')) -eq 'previous') "$Mode did not restore the previous App"
        }
        Write-Host "PASS: $Mode"
    } catch {
        if ([IO.File]::Exists($log)) { Write-Host ([IO.File]::ReadAllText($log)) }
        throw
    } finally {
        if ([IO.File]::Exists($env:HERDR_FIXTURE_LAUNCHES)) {
            foreach ($launch in [IO.File]::ReadAllLines($env:HERDR_FIXTURE_LAUNCHES)) {
                $fixtureProcess = Get-Process -Id ($launch -split ':')[1] -ErrorAction SilentlyContinue
                if ($fixtureProcess -and $fixtureProcess.Path.StartsWith("$case\", [StringComparison]::OrdinalIgnoreCase)) {
                    $fixtureProcess.Kill()
                    $null = $fixtureProcess.WaitForExit(5000)
                }
            }
        }
    }
}

$fixture = [IO.Path]::Combine($temp, 'fixture.exe')
$powerShell = [Diagnostics.Process]::GetCurrentProcess().MainModule.FileName
$script = [IO.File]::ReadAllText((Join-Path $PSScriptRoot '..\src\update\windows_relaunch.ps1'))
$encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($script))
try {
    Add-Type -OutputType WindowsApplication -OutputAssembly $fixture -TypeDefinition @'
using System;
using System.Diagnostics;
using System.IO;
using System.Threading;

public class Fixture {
    public static int Main(string[] args) {
        string dir = AppDomain.CurrentDomain.BaseDirectory;
        string ready = Path.Combine(dir, "ready");
        if (args.Length != 0) {
            if (args[0] != "status" || !File.Exists(ready)) return 1;
            Console.WriteLine("{\"layout\":\"fixture\",\"pid\":" + File.ReadAllText(ready) + "}");
            return 0;
        }
        string mode = File.ReadAllText(Path.Combine(dir, "mode"));
        int pid = Process.GetCurrentProcess().Id;
        string attempt = Path.Combine(dir, "attempt");
        bool first = (mode == "first" || mode == "timeout") && !File.Exists(attempt);
        if (first) File.WriteAllText(attempt, "");
        string launch = mode == "exit" || (first && mode == "first") ? "exit"
            : first && mode == "timeout" ? "hang" : mode;
        File.AppendAllText(Environment.GetEnvironmentVariable("HERDR_FIXTURE_LAUNCHES"), launch + ":" + pid + "\n");
        if (launch == "exit") return 77;
        if (launch != "hang") File.WriteAllText(ready, pid.ToString());
        Thread.Sleep(TimeSpan.FromMinutes(2));
        return 0;
    }
}
'@
    Test-Relaunch 'normal' 'normal' $false
    Test-Relaunch 'first' 'exit,first' $false
    Test-Relaunch 'timeout' 'hang,timeout' $false
    Test-Relaunch 'exit' 'exit,exit,exit,previous' $true
    Test-Relaunch 'missing' 'previous' $true
} finally {
    [IO.Directory]::Delete($temp, $true)
}
