$ErrorActionPreference = 'Stop'
$source = Join-Path (Get-Location) 'tools/stand/scenarios/typography-recheck.ps1'
$tokens = $null; $errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile($source, [ref]$tokens, [ref]$errors)
if ($errors.Count) { throw $errors[0] }
foreach ($name in 'Install-ControlsFixture', 'Save-ControlsShot') {
    $fn = $ast.Find({ param($n) $n -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name }, $true)
    if (!$fn) { throw "missing $name" }
    . ([scriptblock]::Create($fn.Extent.Text))
}
$root = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid().ToString())
try {
    $script:appHome = Join-Path $root 'app'; $script:workspace = Join-Path $root 'workspace'
    $frame = Join-Path $appHome 'frame/settings'; $settings = Join-Path $workspace 'typography-settings'
    $null = New-Item -ItemType Directory -Force $frame, $settings
    [IO.File]::WriteAllText((Join-Path $frame 'main.js'), "shipped`r`nline")
    [IO.File]::WriteAllText((Join-Path $settings 'main.js'), "shipped`nline")
    [IO.File]::WriteAllText((Join-Path $workspace 'TypographyFrameControls.js'), 'wrapper')
    function Save-TypographyJson { }
    Install-ControlsFixture
    if ([IO.File]::ReadAllText((Join-Path $frame 'shipped-main.js')) -cne "shipped`r`nline") { throw 'Shipped module changed' }
    if ([IO.File]::ReadAllText((Join-Path $frame 'main.js')) -cne 'wrapper') { throw 'Wrapper missing' }
    [IO.File]::WriteAllText((Join-Path $frame 'main.js'), 'different source')
    $rejected = $false
    try { Install-ControlsFixture } catch { $rejected = $_.Exception.Message -like 'Extracted Settings does not match*' }
    if (!$rejected) { throw 'Different source was not rejected' }
    $script:calls = [Collections.Generic.List[string]]::new()
    function Invoke-AppDo($action, $parameters) { $script:calls.Add("$action`:$($parameters.id)") }
    function Wait-UiElement { throw 'specimen timeout' }
    function Check($name, $value) { if ($value) { throw 'Expected failure' } }
    function Get-AppStatus { @{} }
    function Get-StandWindow { @{} }
    Save-ControlsShot 'paper-100'
    if (($script:calls -join ',') -cne 'app.settings:,overlay.close:settings') { throw "Wrong actions: $script:calls" }
    'Frame fixture staging and timeout cleanup passed.'
} finally { Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue }
