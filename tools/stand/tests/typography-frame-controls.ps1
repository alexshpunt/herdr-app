$ErrorActionPreference = 'Stop'
$source = Join-Path (Get-Location) 'tools/stand/scenarios/typography-recheck.ps1'
$tokens = $null; $errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile($source, [ref]$tokens, [ref]$errors)
if ($errors.Count) { throw $errors[0] }
foreach ($name in 'Install-ControlsFixture', 'Save-ControlsShot', 'Test-OriginalSettingsValues') {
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
    $settings = '{"font_size":9e0,"terminal_line_height":1.000000000001000000,"minimum_contrast":1e0,"terminal_scroll_speed":1,"future":1.000,"future_settings":{ "name": "\u0061", "list": [ 9007199254740993, -0 ] }}'
    if (!(Test-OriginalSettingsValues $settings)) { throw 'Original settings were rejected' }
    if (!(Test-OriginalSettingsValues $settings.Replace('9e0', '9'))) { throw 'Explicitly edited terminal font was not accepted after undo' }
    if (Test-OriginalSettingsValues $settings.Replace('1.000000000001000000', '1')) { throw 'Lost precision was not detected' }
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
