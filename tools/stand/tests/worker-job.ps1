# Exercise the worker's nested job under the runner's desktop job, including abrupt termination.
param([switch]$Child, [string]$Marker, [switch]$WithoutJob, [switch]$ForceStop)
$ErrorActionPreference = 'Stop'
if ($Child) {
    if (!$WithoutJob) {
        $tokens = $null; $errors = $null
        $ast = [Management.Automation.Language.Parser]::ParseFile((Join-Path $PSScriptRoot '../worker.ps1'), [ref]$tokens, [ref]$errors)
        $definition = $ast.Find({ param($node) $node -is [Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq 'Start-FixtureJob' }, $true)
        . ([scriptblock]::Create($definition.Extent.Text))
        Start-FixtureJob
    }
    $descendant = Start-Process -FilePath "$PSHOME/powershell.exe" -ArgumentList '-NoProfile', '-Command', 'Start-Sleep -Seconds 300' -PassThru
    [IO.File]::WriteAllText($Marker, [string]$descendant.Id)
    if ($ForceStop) { Start-Sleep -Seconds 300 }
    exit 7
}

$dir = Join-Path $env:TEMP ('stand-worker-test-' + [Guid]::NewGuid().ToString('N'))
$null = [IO.Directory]::CreateDirectory($dir)
try {
    foreach ($force in @($false, $true)) {
        $marker = Join-Path $dir "child-$force.txt"
        $args = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', ('"' + $PSCommandPath + '"'), '-Child', '-Marker', ('"' + $marker + '"'))
        if ($WithoutJob) { $args += '-WithoutJob' }
        if ($force) { $args += '-ForceStop' }
        $worker = Start-Process -FilePath "$PSHOME/powershell.exe" -ArgumentList $args -RedirectStandardOutput (Join-Path $dir 'worker.out') -RedirectStandardError (Join-Path $dir 'worker.err') -PassThru
        $deadline = [DateTime]::UtcNow.AddSeconds(30)
        while (!(Test-Path $marker) -and !$worker.HasExited -and [DateTime]::UtcNow -lt $deadline) { Start-Sleep -Milliseconds 100 }
        if (!(Test-Path $marker)) {
            if (!$worker.HasExited) { $worker.Kill() }
            $worker.WaitForExit()
            throw "Worker did not create its child: $([IO.File]::ReadAllText((Join-Path $dir 'worker.err')))"
        }
        $childId = [int][IO.File]::ReadAllText($marker)
        if ($force) { $worker.Kill() }
        if (!$worker.WaitForExit(30000)) { throw 'Worker did not exit' }
        $deadline = [DateTime]::UtcNow.AddSeconds(10)
        do {
            $descendant = Get-Process -Id $childId -ErrorAction SilentlyContinue
            if (!$descendant) { break }
            Start-Sleep -Milliseconds 100
        } while ([DateTime]::UtcNow -lt $deadline)
        if ($descendant) { Stop-Process -Id $childId -Force; throw "Worker left child $childId alive (forced=$force)" }
    }
    Write-Output 'Worker job cleaned children after error exit and forced termination.'
} finally {
    Remove-Item -LiteralPath $dir -Recurse -Force
}
