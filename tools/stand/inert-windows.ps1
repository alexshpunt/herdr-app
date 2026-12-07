param([string]$State, [string]$Title)
$ErrorActionPreference = 'Stop'
if ($env:PI_OFFLINE -ne '1' -or $env:HC_SESSION -notmatch '^[a-z0-9][a-z0-9-]{5,31}$') { exit 65 }
if ($State -notin @('idle','blocked')) { exit 64 }
if ($Title -notmatch '^[A-Za-z0-9 ]{1,32}$') { exit 66 }
# Reports its state to the private Core like the WSL inert Pi (OSC 7501) and then only waits.
[Console]::Write( ([char]27) + ']7501;state=' + $State + ':app=pi' + ([char]27) + [char]92 )
[Console]::WriteLine($Title)
Start-Sleep -Seconds 1100
