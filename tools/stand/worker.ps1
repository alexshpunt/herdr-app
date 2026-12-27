# Entry of a stand run, started by stand.sh through `private-desktop.sh run` (LPT-2292): this process, the fixture
# Cores and the App all live on the run's private desktop and in its job, so stopping the desktop ends them all.
# It writes <run>.worker.json (stage, error) next to the run folder and exits 0 only when every check passed.
param(
    [Parameter(Mandatory=$true)][ValidatePattern('^[a-z0-9][a-z0-9-]{5,31}$')][string]$Id,
    [Parameter(Mandatory=$true)][ValidatePattern('^[a-z0-9][a-z0-9-]{0,31}$')][string]$Scenario,
    [Parameter(Mandatory=$true)][ValidatePattern('^[a-z0-9-]{1,32}$')][string]$PluginsName,
    [Parameter(Mandatory=$true)][string]$PdExe,
    [Parameter(Mandatory=$true)][string]$Desktop,
    [Parameter(Mandatory=$true)][string]$WslHome,
    [Parameter(Mandatory=$true)][string]$AppBuild,
    [Parameter(Mandatory=$true)][string]$CoreBuild,
    [string]$PdHome = '',
    [string]$AppLog = ''
)
$ErrorActionPreference = 'Stop'
if ($PdHome) { $env:PRIVATE_DESKTOP_HOME = $PdHome }
$workspace = $PSScriptRoot
$log = Join-Path (Split-Path -Parent $workspace) "runs\$Id.worker.json"
$receipt = [ordered]@{ id=$Id; scenario=$Scenario; windowsSession=[Diagnostics.Process]::GetCurrentProcess().SessionId; pid=$PID; stage='start' }
function Save-Receipt { [IO.File]::WriteAllText($log, ($receipt | ConvertTo-Json -Depth 50)) }
# The runner's desktop is shared for the native-check job, so the worker must own a nested job.
# Its non-inherited handle closes when the worker exits, including on forced termination, and Windows
# then terminates every remaining process started by this run without stopping the desktop itself.
function Start-FixtureJob {
    Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;

public static class StandWorkerJob {
    [StructLayout(LayoutKind.Sequential)] struct BasicLimits {
        public long ProcessTime, JobTime;
        public uint Flags;
        public UIntPtr MinWorkingSet, MaxWorkingSet;
        public uint ActiveProcesses;
        public UIntPtr Affinity;
        public uint PriorityClass, SchedulingClass;
    }
    [StructLayout(LayoutKind.Sequential)] struct Accounting {
        public long TotalUserTime, TotalKernelTime, ThisPeriodTotalUserTime, ThisPeriodTotalKernelTime;
        public uint TotalPageFaultCount, TotalProcesses, ActiveProcesses, TotalTerminatedProcesses;
    }
    [StructLayout(LayoutKind.Sequential)] struct IoCounters {
        public ulong ReadOperations, WriteOperations, OtherOperations, ReadBytes, WriteBytes, OtherBytes;
    }
    [StructLayout(LayoutKind.Sequential)] struct ExtendedLimits {
        public BasicLimits Basic;
        public IoCounters Io;
        public UIntPtr ProcessMemory, JobMemory, PeakProcessMemory, PeakJobMemory;
    }
    [DllImport("kernel32.dll", SetLastError=true, CharSet=CharSet.Unicode)]
    static extern IntPtr CreateJobObject(IntPtr attributes, string name);
    [DllImport("kernel32.dll", SetLastError=true)]
    static extern bool SetInformationJobObject(IntPtr job, int type, ref ExtendedLimits limits, uint length);
    [DllImport("kernel32.dll", SetLastError=true)]
    static extern bool AssignProcessToJobObject(IntPtr job, IntPtr process);
    [DllImport("kernel32.dll", SetLastError=true)]
    static extern bool QueryInformationJobObject(IntPtr job, int type, out Accounting info, uint length, out uint returnedLength);
    [DllImport("kernel32.dll", SetLastError=true)]
    static extern bool QueryInformationJobObject(IntPtr job, int type, IntPtr info, uint length, out uint returnedLength);
    [DllImport("kernel32.dll", SetLastError=true)]
    static extern bool GetNamedPipeServerProcessId(IntPtr pipe, out uint pid);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
    static IntPtr job;
    public static uint PipeServerPid(IntPtr pipe) {
        uint pid;
        if (!GetNamedPipeServerProcessId(pipe, out pid))
            throw new Win32Exception(Marshal.GetLastWin32Error());
        return pid;
    }
    public static uint ActiveProcesses() {
        Accounting info;
        uint returned;
        if (!QueryInformationJobObject(job, 1, out info, (uint)Marshal.SizeOf(typeof(Accounting)), out returned))
            throw new Win32Exception(Marshal.GetLastWin32Error());
        return info.ActiveProcesses;
    }
    public static int[] ProcessIds() {
        const int capacity = 1024;
        // JOBOBJECT_BASIC_PROCESS_ID_LIST: two 32-bit counts, then one pointer-sized ID per process.
        int size = 8 + capacity * IntPtr.Size;
        IntPtr buffer = Marshal.AllocHGlobal(size);
        try {
            uint returned;
            if (!QueryInformationJobObject(job, 3, buffer, (uint)size, out returned))
                throw new Win32Exception(Marshal.GetLastWin32Error());
            var ids = new int[Marshal.ReadInt32(buffer, 4)];
            for (int i = 0; i < ids.Length; i++) ids[i] = (int)Marshal.ReadIntPtr(buffer, 8 + i * IntPtr.Size);
            return ids;
        } finally { Marshal.FreeHGlobal(buffer); }
    }
    public static void Start() {
        job = CreateJobObject(IntPtr.Zero, null);
        if (job == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error());
        var limits = new ExtendedLimits();
        limits.Basic.Flags = 0x2000; // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        if (!SetInformationJobObject(job, 9, ref limits, (uint)Marshal.SizeOf(typeof(ExtendedLimits))) ||
            !AssignProcessToJobObject(job, Process.GetCurrentProcess().Handle)) {
            int error = Marshal.GetLastWin32Error();
            CloseHandle(job);
            job = IntPtr.Zero;
            throw new Win32Exception(error);
        }
    }
}
'@
    [StandWorkerJob]::Start()
}

# The processes of the job without the worker itself. One that ends meanwhile has only its PID.
function Get-FixtureJobProcesses {
    foreach ($id in [StandWorkerJob]::ProcessIds()) {
        if ($id -eq $PID) { continue }
        $process = Get-CimInstance Win32_Process -Filter "ProcessId=$id"
        [ordered]@{ pid=$id; parent=$process.ParentProcessId; name=$process.Name; commandLine=$process.CommandLine }
    }
}

$exitCode = 1
$fixtureJobStarted = $false
try {
    $null = [IO.Directory]::CreateDirectory((Split-Path -Parent $log))
    Start-FixtureJob
    $fixtureJobStarted = $true
    if (!(Test-Path -LiteralPath (Join-Path $workspace "scenarios/$Scenario.ps1") -PathType Leaf) -or
        !(Test-Path -LiteralPath (Join-Path $workspace "scenarios/$Scenario.provider.json") -PathType Leaf)) {
        throw "Scenario or provider missing: $Scenario"
    }
    . (Join-Path $workspace 'Stand.ps1')
    . (Join-Path $workspace 'Fixture.ps1')
    Initialize-Fixture
    $receipt.desktop = (Assert-StandDesktop).desktop
    $receipt.stage = 'start-provider'
    Save-Receipt
    $provider = Start-StandProcess 'C:\Program Files\nodejs\node.exe' @((Join-Path $workspace 'provider/host.mjs'), (Join-Path $root 'profile/agent'), (Join-Path $workspace "scenarios/$Scenario.provider.json")) -Capture
    $null = $provider.StandardOutput.ReadToEndAsync()
    $providerErrors = $provider.StandardError.ReadToEndAsync()
    $null = Wait-StandFor 'Windows fake provider' {
        if ($provider.HasExited) { throw "Windows provider exited: $($providerErrors.Result)" }
        Test-Path (Join-Path $root 'profile/agent/models.json')
    } 30
    $receipt.stage = 'start-core'
    Save-Receipt
    Start-FixtureCore
    $winStatus = Core-Json @('server','status')
    if ([int]$winStatus.pid -ne $script:coreProcess.Id) { throw 'Windows Core status PID does not match the owned process' }
    $pipeName = 'herdr-core-{0}-{1}.sock' -f ($envMap.USERNAME -creplace '[^a-zA-Z0-9]', ''), $session
    $pipe = New-Object IO.Pipes.NamedPipeClientStream('.', $pipeName, [IO.Pipes.PipeDirection]::InOut)
    try {
        $pipe.Connect(0)
        $pipePid = [StandWorkerJob]::PipeServerPid($pipe.SafePipeHandle.DangerousGetHandle())
    } finally { $pipe.Dispose() }
    if ($pipePid -ne $script:coreProcess.Id) { throw 'Windows named pipe server does not match the owned Core' }
    $receipt.windowsProcess = @{pid=$script:coreProcess.Id; startTimeUtc=$script:coreProcess.StartTime.ToUniversalTime().ToString('o');
        pipeName=$pipeName; pipeServerPid=$pipePid; configuredGuard=($envMap.HC_NO_AUTOSTART -ceq '1')}
    if (!$receipt.windowsProcess.configuredGuard) { throw 'Windows Core guard not configured' }
    $guardProbe = Invoke-Private $ps @('-NoProfile','-NonInteractive','-Command',
        'if ($env:HC_NO_AUTOSTART -ceq "1") { "true" } else { "false" }')
    $receipt.windowsProcess.clientProbeGuard = $guardProbe.Trim() -ceq 'true'
    if (!$receipt.windowsProcess.clientProbeGuard) { throw 'Windows client probe did not inherit the guard' }
    Save-Receipt
    $coreManifest = Read-Json (Join-Path $CoreBuild 'manifest.json')
    $winVersion = (Invoke-Private $core @('--version')).Trim()
    $linux = Wsl-Fixture identity | ConvertFrom-Json
    $receipt.core = @{windows=@{commit=$coreManifest.commit; run_id=$coreManifest.run_id; version=$winVersion; release=$coreManifest.release}; linux=$linux}
    $appManifest = Read-Json (Join-Path $AppBuild 'manifest.json')
    $receipt.app = @{commit=$appManifest.commit; run_id=$appManifest.run_id; release=$appManifest.release}
    $receipt.pi = @{ windows=(Read-Json (Join-Path $root 'profile/receipt.json')); wsl=(Get-WslReceipt) }
    $receipt.stage = 'run'
    Save-Receipt
    $scenarioTime = [Diagnostics.Stopwatch]::StartNew()
    try { Invoke-Fixture } finally {
        $scenarioTime.Stop()
        $receipt.scenarioSeconds = $scenarioTime.Elapsed.TotalSeconds
        $receipt.agentStartups = @($script:agentStartups)
        # The Cores that served the run are the files left in place, not the staged manifests: an updater may replace them.
        try {
            $receipt.core.windows.sha256 = (Get-FileHash -LiteralPath $core -Algorithm SHA256).Hash.ToLowerInvariant()
            $receipt.core.linux = Wsl-Fixture identity | ConvertFrom-Json
        } catch { $receipt.coreIdentityError = "$_" }
    }
    $receipt.stage = 'cleanup'
    Save-Receipt
    $exitCode = 0
} catch {
    $receipt.error = "$($_ | Out-String)$($_.ScriptStackTrace)"
    Save-Receipt
} finally {
    try {
        if ($provider -and !$provider.HasExited) { $provider.Kill(); $provider.WaitForExit() }
        if ($script:coreProcess) {
            if (!$script:coreProcess.HasExited -and !$script:coreProcess.WaitForExit(5000)) {
                $script:coreProcess.Kill(); $script:coreProcess.WaitForExit()
            }
            Finish-StandLog $script:coreProcess
        }
        if ($fixtureJobStarted) {
            $receipt.jobActiveProcesses = [StandWorkerJob]::ActiveProcesses()
            if ($receipt.jobActiveProcesses -ne 1) {
                $receipt.jobProcessesLeft = @(Get-FixtureJobProcesses)
                throw "Fixture job still contains other processes: $(($receipt.jobProcessesLeft | ForEach-Object { "$($_.name) ($($_.pid))" }) -join ', ')"
            }
            if ($exitCode -eq 0) { $receipt.stage = 'complete' }
        }
    } catch {
        $exitCode = 1
        $receipt.cleanupError = "$($_ | Out-String)$($_.ScriptStackTrace)"
    }
    Save-Receipt
}
exit $exitCode
