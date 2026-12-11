# LPT-2418: drive the shipped Fonts editor, not a second copy of the page.
$script:SeedQuota = $false
$script:Checks = [ordered]@{}
$script:Evidence = [ordered]@{}
$script:LongFamily = 'Fixture Extraordinarily Long Typeface Family Name That Should Truncate Before the Numbers'

function Seed-Fixture {
    New-SeedAgent 'fonts' 'Typography specimen' 'Workbench' '' 'subagent' $peerName 'sp-fonts' 'tb-fonts'
}
function Get-SelectedTab { $script:targets.fonts.tab }
function Get-HomeShared { @{} }
function Check([string]$name, [bool]$ok) { $script:Checks[$name] = $ok }

function Prepare-FontsHome {
    Prepare-Home 'fonts'
    $script:settingsPath = Join-Path $appHome 'settings.json'
    $settings = Read-Json $settingsPath
    $settings | Add-Member -NotePropertyMembers @{
        theme=$(if ($appearance -eq 'light') { 'paper' } else { 'ink' })
        zoom=1; ui_font='Segoe UI'; ui_font_size=10; ui_font_size_unit='pt'
        font='Consolas'; font_size=9; terminal_line_height=1
        typography=@{activity=@{family=$script:LongFamily; size=11; line_height=1.65}}
    } -Force
    Save-Json 'profile/home/app-fonts/settings.json' $settings
    # Noncanonical JSON spellings reveal accidental legacy preference rewrites.
    $raw = [IO.File]::ReadAllText($settingsPath)
    $raw = $raw -replace '("font_size"\s*:\s*)9(?=\s*[,}])', '${1}9e0'
    $raw = $raw -replace '("terminal_line_height"\s*:\s*)1(?=\s*[,}])', '${1}1.0000000000000000'
    [IO.File]::WriteAllText($settingsPath, $raw, $utf8)
}

function Get-SettingsHash { (Get-FileHash -LiteralPath $settingsPath).Hash }
function Get-GridPitch {
    $grid = (Get-AppStatus).terminal_grid
    if (!$grid -or $grid.cell_width_dip -le 0 -or $grid.cell_height_dip -le 0) { throw 'A2 live terminal grid metrics are missing' }
    $grid
}
function Get-PreviewPitch {
    # Measured in the drawn specimen, not by issuing a second fontSettings request.
    $cell = (Wait-UiElement @{id='fonts-preview-terminal-cell'} 'stable' 4000).element.bounds
    $row = (Wait-UiElement @{id='fonts-preview-terminal-row'} 'stable' 4000).element.bounds
    @{width=$cell.width; height=$row.height}
}
function Same-Grid($before, $after) {
    ($before | ConvertTo-Json -Compress) -ceq ($after | ConvertTo-Json -Compress)
}
function Compare-DrawnPitch([string]$stamp, $preview, $live, [double]$renderScale) {
    # The driver rounds accessibility bounds to 0.1 client pixels. Zoom is 1 here.
    $script:Evidence[$stamp] = @{previewClientPx=$preview; liveDip=$live; renderScale=$renderScale}
    Check "$stamp-width" ([Math]::Abs($preview.width - $live.cell_width_dip * $renderScale) -le 0.1)
    Check "$stamp-height" ([Math]::Abs($preview.height - $live.cell_height_dip * $renderScale) -le 0.1)
}

function Click-Font([string]$id, [int]$settle=0) { $null = Invoke-UiClick @{id="fonts-$id"} $settle }
function Find-Font([string]$id) { Get-UiElement @{id="fonts-$id"} }
function Wait-Font([string]$id, [string]$until='stable') { Wait-UiElement @{id="fonts-$id"} $until 4000 }
function Wait-PreviewX([scriptblock]$condition) {
    [bool](Wait-For 'Fonts preview geometry' {
        $preview = Find-Font 'preview-chat'
        $preview -and (& $condition $preview.bounds.x)
    } 4)
}
function Wait-Apply([bool]$enabled) {
    $null = Wait-For "Fonts Apply enabled=$enabled" {
        $now = Find-Font 'apply'
        $now -and ($now.disabled -ne $true) -eq $enabled
    } 6
}
function Open-Look {
    $null = Invoke-AppDo 'app.settings' @{section='look'}
    $entry = (Wait-Font 'entry').element
    # The tree includes clipped children; bring the card into view before hovering or clicking it.
    $anchor = (Wait-UiElement @{id='st-l-personal'} 'stable' 4000).element
    $null = Invoke-AppDo 'ui.pointer' @{
        action='wheel'; unit='pixels'; x=$anchor.center.x; y=$anchor.center.y; dy=-450; settle_ms=450
    }
    $visibleEntry = (Wait-Font 'entry').element
    if ($visibleEntry.center.y -ge $entry.center.y) { throw 'Look content did not scroll toward the Fonts card' }
}
function Open-Fonts {
    Save-Json 'fonts-entry-before-click.json' @{
        entry=(Find-Font 'entry'); tree=(Invoke-AppDo 'ui.tree' @{})
    }
    $click = Invoke-UiClick @{id='fonts-entry'}
    Save-Json 'fonts-entry-click.json' @{click=$click; status=(Get-AppStatus); tree=(Invoke-AppDo 'ui.tree' @{})}
    $null = Wait-Font 'preview-chat'
    $null = Wait-Font 'chat-family'
    Wait-Apply $false
}
function Check-LookReturn([string]$stamp) {
    $null = Wait-Font 'page' 'absent'
    $look = (Wait-Font 'entry').element
    Check "$stamp-focus" ($look.focused -eq $true)
    Check "$stamp-settings-remains" ((Get-AppStatus).overlays -contains 'frame-settings')
}

function Check-MenuAndResets([string]$stamp, [string]$hash) {
    Click-Font 'chat-family'
    $null = Wait-Font 'family-menu'
    $null = Wait-Font 'family-group-monospace'
    $null = Save-StandShot "$stamp-family-monospace"
    $hover = @{id='fonts-family-option-1'; role='list_box_option'}
    $null = Wait-UiElement $hover 'stable' 4000
    $null = Invoke-UiHover $hover
    $null = Save-StandShot "$stamp-family-hover"
    Send-StandKeys 'down' 0
    $null = Save-StandShot "$stamp-family-arrow"
    Wait-Apply $false
    Check "$stamp-menu-preview-no-write" ((Get-SettingsHash) -ceq $hash)
    Send-StandKeys 'escape' 0
    $null = Wait-Font 'family-menu' 'absent'
    Check "$stamp-menu-escape-focus" ((Wait-Font 'chat-family').element.focused -eq $true)
    Check "$stamp-menu-escape-uncommitted" ($null -eq (Find-Font 'chat-reset-family'))

    Click-Font 'chat-family'
    $null = Wait-Font 'family-menu'
    Check "$stamp-menu-search-focus" ((Wait-Font 'family-search').element.focused -eq $true)
    $null = Invoke-AppDo 'ui.key' @{text='Segoe UI'; settle_ms=0}
    $null = Wait-Font 'family-group-other'
    $null = Wait-UiElement @{role='list_box_option'; label='Segoe UI'} 'stable' 4000
    Send-StandKeys 'ctrl-a' 0
    $null = Invoke-AppDo 'ui.key' @{text='cOnSoLaS'; settle_ms=0}
    $null = Wait-Font 'family-group-monospace'
    $filtered = @{role='list_box_option'; label='Consolas'}
    $null = Wait-UiElement $filtered 'stable' 4000
    $options = @(Find-UiElements @{role='list_box_option'})
    Check "$stamp-menu-search-filters" ($options.Count -lt 3 -and ($options.label -contains 'Consolas'))
    Check "$stamp-menu-search-no-write" ((Get-SettingsHash) -ceq $hash)
    $null = Save-StandShot "$stamp-family-search-filtered"
    Send-StandKeys 'down' 0
    $null = Save-StandShot "$stamp-family-search-keyboard-highlight"
    Send-StandKeys 'enter' 0
    $null = Wait-Font 'family-menu' 'absent'
    $null = Wait-Font 'chat-reset-family'
    Check "$stamp-menu-search-keyboard-choice" ((Find-Font 'chat-family').label -clike '*Consolas*')
    Wait-Apply $true
    Click-Font 'chat-more-line_height'
    $null = Wait-Font 'chat-reset-line_height'
    Click-Font 'chat-reset-family'
    $null = Wait-Font 'chat-reset-family' 'absent'
    Check "$stamp-family-reset-only" ($null -ne (Find-Font 'chat-reset-line_height'))
    Click-Font 'chat-reset-category'
    Wait-Apply $false
    Check "$stamp-category-reset" ($null -eq (Find-Font 'chat-reset-line_height'))

    Send-StandKeys 'ctrl-z' 0
    Wait-Apply $true
    Check "$stamp-draft-undo" ($null -ne (Find-Font 'chat-reset-line_height'))
    Send-StandKeys 'ctrl-shift-z' 0
    Wait-Apply $false
    Check "$stamp-draft-redo" ($null -eq (Find-Font 'chat-reset-line_height'))
    Click-Font 'reset-all'
    Wait-Apply $true
    $null = Wait-For 'Reset all changes the Activity font summary' {
        $summary = Find-Font 'activity-header'
        $summary -and $summary.label -cnotlike "*$script:LongFamily*"
    } 6
    Check "$stamp-all-reset" $true
    $null = Save-StandShot "$stamp-reset-all"
    Click-Font 'draft-undo'
    Wait-Apply $false
    $null = Wait-For 'Undo restores the long Activity family' {
        (Find-Font 'activity-header').label -clike "*$script:LongFamily*"
    } 6
    Check "$stamp-all-reset-undone" $true
    Check "$stamp-reset-history-no-write" ((Get-SettingsHash) -ceq $hash)
}

function Check-BackdropAndDiscard([string]$stamp, [string]$hash) {
    $entry = (Wait-Font 'entry').element
    $null = Invoke-AppDo 'ui.pointer' @{
        action='wheel'; unit='pixels'; x=$entry.center.x; y=$entry.center.y; dy=-60; settle_ms=0
    }
    $scrolled = (Wait-Font 'entry').element
    Check "$stamp-look-scroll-moved" ($entry.bounds.y -ne $scrolled.bounds.y)
    foreach ($exit in 'back','close','cancel','escape') {
        Open-Fonts
        Click-Font 'chat-more-line_height'
        Wait-Apply $true
        if ($exit -eq 'back') {
            # The centered dialog leaves a rim of the live App visible.
            $null = Invoke-AppDo 'ui.pointer' @{action='click'; x=1; y=1; settle_ms=0}
            Check "$stamp-backdrop-keeps-draft" ($null -ne (Find-Font 'chat-reset-line_height'))
        }
        if ($exit -eq 'escape') { Send-StandKeys 'escape' 0 } else { Click-Font $exit }
        Check-LookReturn "$stamp-discard-$exit"
        Check "$stamp-discard-$exit-preserves-scroll" ((Find-Font 'entry').bounds.y -eq $scrolled.bounds.y)
        Check "$stamp-discard-$exit-no-write" ((Get-SettingsHash) -ceq $hash)
        $notice = (Wait-Font 'look-toast').element
        Check "$stamp-discard-$exit-no-undo" ($notice.role -eq 'status' -and $null -eq (Find-Font 'apply-undo'))
        $null = Save-StandShot "$stamp-discard-$exit"
    }
}

function Check-PreviewAlignment([string]$stamp, [double]$renderScale) {
    $title = (Wait-Font 'preview-titlebar').element.bounds
    $sidebar = (Wait-Font 'preview-sidebar').element.bounds
    $chat = (Wait-Font 'preview-chat').element.bounds
    $composer = (Wait-Font 'preview-composer').element.bounds
    $activity = (Wait-Font 'preview-activity').element.bounds
    $tolerance = 2 * $renderScale
    $script:Evidence["$stamp-preview-alignment"] = @{title=$title; sidebar=$sidebar; chat=$chat; composer=$composer; activity=$activity}
    Check "$stamp-sidebar-top" ([Math]::Abs($sidebar.y - ($title.y + $title.height)) -le $tolerance)
    # The specimen keeps the r3 1280:800 aspect ratio at every preview scale.
    $specimenBottom = $title.y + $title.width * 800 / 1280
    Check "$stamp-sidebar-bottom" ([Math]::Abs(($sidebar.y + $sidebar.height) - $specimenBottom) -le $tolerance)
    Check "$stamp-activity-top" ([Math]::Abs($activity.y - $chat.y) -le $tolerance)
    Check "$stamp-activity-bottom" ([Math]::Abs(($activity.y + $activity.height) - ($composer.y + $composer.height)) -le $tolerance)
}

function Get-ToastTree {
    $nodes = (Invoke-AppDo 'ui.tree' @{}).nodes
    $headers = @($nodes | Where-Object { $_.id -in @('fonts-interface-header','fonts-chat-header','fonts-activity-header','fonts-terminal-header','fonts-code-header') })
    @{
        toast=($nodes | Where-Object { $_.id -eq 'fonts-draft-toast' } | Select-Object -First 1)
        undo=($nodes | Where-Object { $_.id -eq 'fonts-draft-undo' } | Select-Object -First 1)
        panel=($nodes | Where-Object { $_.id -eq 'fonts-panel' } | Select-Object -First 1)
        headers=$headers
        chatPreview=($nodes | Where-Object { $_.id -eq 'fonts-preview-chat' } | Select-Object -First 1)
    }
}

function Check-ToastHitTesting([string]$stamp, [double]$renderScale, [string]$hash) {
    $window = Get-StandWindow
    try {
        Open-Fonts
        Click-Font 'chat-more-line_height'
        Wait-Apply $true
        $null = Invoke-AppDo 'window.resize' @{width=[int](1200 * $renderScale); height=[int](400 * $renderScale)}
        $null = Wait-Font 'draft-undo'
        $tree = Get-ToastTree
        if (!$tree.toast -or !$tree.undo -or !$tree.panel) { throw 'Toast hit-test controls are missing' }
        $target = @($tree.headers | Where-Object { $_.selected -ne $true -and $_.center.y -ge $tree.undo.center.y } | Sort-Object { $_.center.y }) | Select-Object -First 1
        if (!$target) {
            Save-Json "$stamp-toast-hit-geometry.json" @{tree=$tree; window=(Get-StandWindow)}
            throw 'No font row below the toast for the hit-test'
        }
        $null = Invoke-AppDo 'ui.pointer' @{
            action='wheel'; unit='pixels'; x=$tree.panel.center.x; y=$tree.panel.center.y
            dy=($tree.undo.center.y - $target.center.y); settle_ms=0
        }
        $tree = Get-ToastTree
        $target = $tree.headers | Where-Object { $_.id -eq $target.id } | Select-Object -First 1
        $y = $tree.undo.center.y
        $emptyX = $tree.toast.bounds.x + 4 * $renderScale
        $emptyInsideRow = $emptyX -gt $target.bounds.x -and $emptyX -lt ($target.bounds.x + $target.bounds.width)
        $insideRow = $y -gt $target.bounds.y -and $y -lt ($target.bounds.y + $target.bounds.height) -and
            $tree.undo.center.x -gt $target.bounds.x -and $tree.undo.center.x -lt ($target.bounds.x + $target.bounds.width)
        if (!$insideRow -or !$emptyInsideRow -or $emptyX -ge $tree.undo.bounds.x) {
            Save-Json "$stamp-toast-hit-geometry.json" @{tree=$tree; target=$target}
            throw 'Cannot place toast hit-test points over a font row'
        }
        $script:Evidence["$stamp-toast-hit-geometry"] = @{toast=$tree.toast.bounds; undo=$tree.undo.bounds; row=$target.bounds}
        $writeTime = (Get-Item -LiteralPath $settingsPath).LastWriteTimeUtc.Ticks
        if (!$tree.chatPreview -or $tree.chatPreview.selected -ne $true -or $target.id -eq 'fonts-chat-header') {
            throw 'Toast hit-test requires Chat selected and a different row underneath'
        }
        $null = Invoke-AppDo 'ui.pointer' @{action='click'; x=$emptyX; y=$y; settle_ms=0}
        $afterEmpty = Get-ToastTree
        Check "$stamp-toast-empty-no-row-selection" ($afterEmpty.chatPreview -and $afterEmpty.chatPreview.selected -eq $true)
        Check "$stamp-toast-empty-settings-remain" ((Get-AppStatus).overlays -contains 'frame-settings')
        Check "$stamp-toast-empty-no-write" ((Get-SettingsHash) -ceq $hash -and (Get-Item -LiteralPath $settingsPath).LastWriteTimeUtc.Ticks -eq $writeTime)
        if (!$afterEmpty.undo) { throw 'Draft Undo disappeared after clicking empty toast area' }
        Click-Font 'draft-undo'
        Wait-Apply $false
        $afterUndo = Get-ToastTree
        Check "$stamp-toast-undo-no-row-selection" ($afterUndo.chatPreview -and $afterUndo.chatPreview.selected -eq $true)
        Check "$stamp-toast-undo-settings-remain" ((Get-AppStatus).overlays -contains 'frame-settings')
        Check "$stamp-toast-undo-no-write" ((Get-SettingsHash) -ceq $hash -and (Get-Item -LiteralPath $settingsPath).LastWriteTimeUtc.Ticks -eq $writeTime)
        Click-Font 'cancel'
        Check-LookReturn "$stamp-toast-hit-close"
    } finally {
        $null = Invoke-AppDo 'window.resize' @{width=$window.client[0]; height=$window.client[1]}
    }
}

function Check-ToastErrorBounds([string]$stamp) {
    $toast = (Wait-Font 'draft-toast').element.bounds
    $errorBounds = (Wait-Font 'error').element.bounds
    $script:Evidence["$stamp-write-failure-toast-bounds"] = @{toast=$toast; error=$errorBounds}
    $overlap = $toast.x -lt ($errorBounds.x + $errorBounds.width) -and
        ($toast.x + $toast.width) -gt $errorBounds.x -and
        $toast.y -lt ($errorBounds.y + $errorBounds.height) -and
        ($toast.y + $toast.height) -gt $errorBounds.y
    Check "$stamp-write-failure-toast-does-not-cover-error" (!$overlap)
}

function Check-ToastFocus([string]$stamp, [string]$hash, $initialGrid) {
    Open-Fonts
    Click-Font 'preview-terminal'
    $null = Wait-Font 'terminal-more-size'
    Click-Font 'terminal-more-size'
    Wait-Apply $true
    Click-Font 'terminal-more-size'
    Wait-Apply $true
    $null = Wait-Font 'draft-toast'
    $null = Save-StandShot "$stamp-dirty"
    $lock = [IO.File]::Open($settingsPath, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
    try {
        Click-Font 'apply'
        $null = Wait-Font 'error'
        Wait-Apply $true
        Check "$stamp-write-failure-keeps-draft" ((Get-SettingsHash) -ceq $hash -and (Same-Grid $initialGrid (Get-GridPitch)))
        Check-ToastErrorBounds $stamp
        $null = Save-StandShot "$stamp-write-failed"
    } finally { $lock.Dispose() }
    Click-Font 'cancel'
    Check-LookReturn "$stamp-cancel"
}

function Check-DraftAndApply([string]$stamp, [double]$renderScale, [string]$hash, $initialGrid) {
    Open-Fonts
    $null = Invoke-UiHover @{id='fonts-activity-header'}
    $null = Save-StandShot "$stamp-category-hover"
    $null = Invoke-UiHover @{id='fonts-preview-terminal'}
    $null = Save-StandShot "$stamp-specimen-hover"
    Click-Font 'preview-terminal'
    $null = Wait-Font 'terminal-more-size'
    $null = Wait-For 'Terminal category expanded' { (Find-Font 'terminal-header').label -cmatch ', expanded$' } 4
    Check "$stamp-specimen-selected-category" $true
    $null = Save-StandShot "$stamp-preview-selected"
    $fitX = (Wait-Font 'preview-chat').element.bounds.x
    Click-Font 'actual'
    Check "$stamp-actual-selected" (Wait-PreviewX { param($x) [Math]::Abs($x - $fitX) -gt 1 })
    $basePitch = Get-PreviewPitch
    Compare-DrawnPitch "$stamp-baseline-pitch" $basePitch $initialGrid $renderScale
    $null = Save-StandShot "$stamp-actual"

    $elapsed = [Diagnostics.Stopwatch]::StartNew()
    Click-Font 'terminal-more-size'
    Wait-Apply $true
    $elapsed.Stop()
    Click-Font 'terminal-more-size'
    Wait-Apply $true
    $null = Wait-Font 'draft-badge'
    $script:Evidence["$stamp-terminal-edit"] = @{clickToReadyMs=$elapsed.ElapsedMilliseconds}
    $draftPitch = Get-PreviewPitch
    Check "$stamp-draft-terminal-reflows" ($draftPitch.width -ne $basePitch.width -or $draftPitch.height -ne $basePitch.height)
    Check "$stamp-draft-live-grid-unchanged" (Same-Grid $initialGrid (Get-GridPitch))
    Check "$stamp-draft-file-unchanged" ((Get-SettingsHash) -ceq $hash)
    Click-Font 'fit'
    Check "$stamp-fit-selected" (Wait-PreviewX { param($x) [Math]::Abs($x - $fitX) -le 1 })
    $null = Save-StandShot "$stamp-dirty"
    $toastBounds = (Wait-Font 'draft-toast').element.bounds
    $panelBounds = (Wait-Font 'panel').element.bounds
    $footerBounds = (Wait-Font 'apply').element.bounds
    $script:Evidence["$stamp-toast-bounds"] = @{toast=$toastBounds; panel=$panelBounds; footer=$footerBounds}
    Check "$stamp-toast-above-apply" (($toastBounds.y + $toastBounds.height) -le $footerBounds.y + 1)
    Check "$stamp-toast-inside-panel-right" (($toastBounds.x + $toastBounds.width) -le ($panelBounds.x + $panelBounds.width) + 1)
    $null = Invoke-UiHover @{id='fonts-apply'}
    $null = Save-StandShot "$stamp-apply-hover"
    $null = Invoke-UiHover @{id='fonts-preview-terminal'}
    # Starting at the last clicked control, traverse the actual tab order without activating it.
    $focusable = @(Find-UiElements @{role='button'}).Count + @(Find-UiElements @{role='default_button'}).Count + @(Find-UiElements @{role='text_field'}).Count
    for ($i = 0; $i -le $focusable -and !(Find-Font 'apply').focused; $i++) { Send-StandKeys 'tab' 0 }
    Check "$stamp-apply-keyboard-focus" ((Find-Font 'apply').focused -eq $true)
    $null = Save-StandShot "$stamp-apply-focus"

    $before = Read-Json $settingsPath
    # Allow readers but deny the final atomic replacement. This is a real
    # Windows save failure without making the live settings invalid.
    $lock = [IO.File]::Open($settingsPath, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
    try {
        Click-Font 'apply'
        $null = Wait-Font 'error'
        Wait-Apply $true
        Check "$stamp-write-failure-keeps-draft" ((Get-SettingsHash) -ceq $hash -and (Same-Grid $initialGrid (Get-GridPitch)))
        Check-ToastErrorBounds $stamp
        $null = Save-StandShot "$stamp-write-failed"
    } finally { $lock.Dispose() }

    Click-Font 'apply'
    Check-LookReturn "$stamp-apply"
    $now = Read-Json $settingsPath
    Check "$stamp-only-terminal-size-saved" ($now.font_size -eq 10 -and (Same-SettingsExcept $before $now 'font_size'))
    Compare-DrawnPitch "$stamp-applied-pitch" $draftPitch (Get-GridPitch) $renderScale
    $null = Save-StandShot "$stamp-applied"
    # Simulate another writer atomically editing a non-font preference before Undo.
    $nextCopyOnSelect = !$now.copy_on_select
    $jsonBool = $nextCopyOnSelect.ToString().ToLowerInvariant()
    $afterApply = [IO.File]::ReadAllText($settingsPath)
    $changed = $afterApply -replace '("copy_on_select"\s*:\s*)(true|false)(?=\s*[,}])', ('${1}' + $jsonBool)
    if ($changed -ceq $afterApply) { throw 'Fixture copy_on_select preference not found' }
    $staged = "$settingsPath.stand-edit"
    [IO.File]::WriteAllText($staged, $changed, $utf8)
    [IO.File]::Replace($staged, $settingsPath, [NullString]::Value)
    $null = Save-StandShot "$stamp-undo-before"
    Click-Font 'apply-undo'
    $null = Wait-For 'Undo restored exact Terminal font size' {
        [IO.File]::ReadAllText($settingsPath) -cmatch '"font_size"\s*:\s*9e0(?=\s*[,}])'
    } 6
    $restored = Read-Json $settingsPath
    Check "$stamp-undo-keeps-unrelated-edit" ($restored.copy_on_select -eq $nextCopyOnSelect)
    Check "$stamp-undo-restores-fonts" (Same-SettingsExcept $before $restored 'copy_on_select')
    Check "$stamp-undo-restores-live-grid" (Same-Grid $initialGrid (Get-GridPitch))
    $null = Save-StandShot "$stamp-undo-after"
}

function Same-SettingsExcept($before, $after, [string]$except) {
    $left = @($before.PSObject.Properties.Name | Where-Object { $_ -cne $except } | Sort-Object -CaseSensitive)
    $right = @($after.PSObject.Properties.Name | Where-Object { $_ -cne $except } | Sort-Object -CaseSensitive)
    if (($left -join '|') -cne ($right -join '|')) { return $false }
    foreach ($key in $left) {
        if (($before.$key | ConvertTo-Json -Depth 50 -Compress) -cne ($after.$key | ConvertTo-Json -Depth 50 -Compress)) { return $false }
    }
    $true
}

function Check-RevertedField([string]$stamp) {
    Open-Fonts
    Click-Font 'terminal-header'
    Click-Font 'terminal-more-size'
    Wait-Apply $true
    Click-Font 'terminal-less-size'
    Wait-Apply $false
    Click-Font 'chat-header'
    Click-Font 'chat-more-line_height'
    Wait-Apply $true
    Click-Font 'apply'
    Check-LookReturn "$stamp-reverted-field-apply"
    $raw = [IO.File]::ReadAllText($settingsPath)
    $saved = Read-Json $settingsPath
    Check "$stamp-legacy-fields-byte-stable" (
        $raw -cmatch '"font_size"\s*:\s*9e0(?=\s*[,}])' -and
        $raw -cmatch '"terminal_line_height"\s*:\s*1\.0000000000000000(?=\s*[,}])' -and
        $saved.ui_font -ceq 'Segoe UI' -and $saved.ui_font_size -eq 10 -and $saved.ui_font_size_unit -ceq 'pt' -and
        [Math]::Abs($saved.typography.chat.line_height - 1.60) -lt 0.00001 -and
        $saved.typography.activity.family -ceq $script:LongFamily)
    Click-Font 'apply-undo'
    $null = Wait-For 'Undo removed the Chat override' { $null -eq (Read-Json $settingsPath).typography.chat } 6
}

function Check-PreviewScroll([string]$stamp, [double]$renderScale) {
    $window = Get-StandWindow
    # Deliberately leave less room than the 1280 x 800 DIP specimen.
    $null = Invoke-AppDo 'window.resize' @{width=[int](1200 * $renderScale); height=[int](720 * $renderScale)}
    try {
        Open-Fonts
        Click-Font 'actual'
        $before = (Wait-Font 'preview-chat').element.bounds
        Save-Json "$stamp-scroll-before-tree.json" @{window=(Get-StandWindow); tree=(Invoke-AppDo 'ui.tree' @{})}
        $null = Save-StandShot "$stamp-scroll-before"
        $null = Invoke-AppDo 'ui.pointer' @{
            action='wheel'; unit='pixels'; x=($before.x + 24); y=($before.y + 48); dy=-120; settle_ms=0
        }
        $null = Wait-For '100% specimen scrolls in the canvas' {
            $after = Find-Font 'preview-chat'
            $after -and $after.bounds.y -lt $before.y
        } 6
        Check "$stamp-actual-scroll" $true
        $null = Save-StandShot "$stamp-actual-scrolled"
        Click-Font 'cancel'
        Check-LookReturn "$stamp-scroll-close"
    } catch {
        Save-Json "$stamp-scroll-failure-tree.json" @{window=(Get-StandWindow); tree=(Invoke-AppDo 'ui.tree' @{})}
        $null = Save-StandShot "$stamp-scroll-failure"
        throw
    } finally {
        $null = Invoke-AppDo 'window.resize' @{width=$window.client[0]; height=$window.client[1]}
    }
}

function Invoke-Scenario {
    $themeName = if ($appearance -eq 'light') { 'paper' } else { 'ink' }
    Prepare-FontsHome
    try {
        $null = Start-FixtureApp 'fonts'
        Select-Fixture
        Check 'theme' ((Get-AppStatus).theme.name -eq $themeName)
        foreach ($scale in 1.0,1.5) {
            $stamp = "$themeName-$([int]($scale * 100))"
            Set-StandScale $scale
            Check "$stamp-scale" ((Get-StandWindow).scale -eq $scale)
            $initialGrid = Get-GridPitch
            $hash = Get-SettingsHash
            Open-Look
            $window = Get-StandWindow
            # A short tf- run ID selects the focused toast regression without changing normal runs.
            if ($Id.StartsWith('tf-')) {
                Check-ToastFocus $stamp $hash $initialGrid
                Send-StandKeys 'escape' 0
                $null = Wait-Font 'entry' 'absent'
                Assert-Identities
                $null = Assert-StandWindow $window
                continue
            }
            $null = Save-StandShot "$stamp-look" @{window=$window}
            Save-Json "$stamp-look-tree.json" (Invoke-AppDo 'ui.tree' @{})
            $null = Invoke-UiHover @{id='fonts-entry'}
            $null = Save-StandShot "$stamp-look-entry-hover"
            Open-Fonts
            $activity = (Wait-Font 'activity-header').element
            Check "$stamp-long-family-summary" ($activity.label -clike "*$script:LongFamily*11 pt*1.65*")
            $null = Save-StandShot "$stamp-clean"
            Check-PreviewAlignment $stamp $scale
            $null = Invoke-UiHover @{id='fonts-chat-family'}
            $null = Save-StandShot "$stamp-family-control-hover"
            Check-MenuAndResets $stamp $hash
            Click-Font 'cancel'
            Check-LookReturn "$stamp-clean-close"
            Check-BackdropAndDiscard $stamp $hash
            Check-ToastHitTesting $stamp $scale $hash
            Check-DraftAndApply $stamp $scale $hash $initialGrid
            Check-RevertedField $stamp
            Check-PreviewScroll $stamp $scale
            Send-StandKeys 'escape' 0
            $null = Wait-Font 'entry' 'absent'
            Assert-Identities
            $null = Assert-StandWindow $window
        }
    } finally {
        Save-Json 'checks.json' $script:Checks
        Save-Json 'fonts-evidence.json' $script:Evidence
        if ($script:Stand.Process -and !$script:Stand.Process.HasExited) {
            try { $null = Save-StandShot 'fonts-failure-or-final'; Save-Json 'fonts-final-tree.json' (Invoke-AppDo 'ui.tree' @{}) }
            catch { Save-Json 'fonts-final-capture-error.json' @{error="$($_ | Out-String)"} }
        }
        if ($script:Stand.Process -and !$script:Stand.Process.HasExited) {
            try { Save-Json 'fonts-last-status.json' (Get-AppStatus) }
            catch { Save-Json 'fonts-last-status-error.json' @{error="$($_ | Out-String)"} }
        }
    }
    $failed = @($script:Checks.GetEnumerator() | Where-Object { !$_.Value })
    if ($failed.Count -gt 0) { throw "Fonts checks failed: $($failed.Name -join ', ')" }
}
