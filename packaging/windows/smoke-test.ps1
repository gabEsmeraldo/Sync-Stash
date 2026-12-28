# CI only: overwrites %APPDATA%\Stash\settings.json.
# Drives the real app: closing hides it to the tray, a second launch brings the
# window back, and turning the setting off makes closing quit.
param([string]$Exe = "target/release/stash.exe")
$ErrorActionPreference = "Stop"
$Exe = (Resolve-Path $Exe).Path

function Wait-Until([string]$What, [scriptblock]$Test, [int]$Seconds = 30) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    while (-not (& $Test)) {
        if ((Get-Date) -gt $deadline) { throw "Timed out: $What" }
        Start-Sleep -Milliseconds 200
    }
    Write-Host "ok: $What"
}
# MainWindowHandle only reports visible windows.
function Test-Visible($p) { $p.Refresh(); -not $p.HasExited -and $p.MainWindowHandle -ne 0 }

$app = $null
try {
    $app = Start-Process $Exe -PassThru
    Wait-Until "window opens" { Test-Visible $app }
    Start-Sleep 2

    [void]$app.CloseMainWindow()
    Wait-Until "closing hides the window" { -not (Test-Visible $app) }
    Start-Sleep 3
    if ($app.HasExited) { throw "Stash quit when its window was closed" }
    Write-Host "ok: still running in the tray"

    $second = Start-Process $Exe -PassThru
    Wait-Until "second launch exits" { $second.HasExited }
    Wait-Until "first window is shown again" { Test-Visible $app }

    [void]$app.CloseMainWindow()
    Wait-Until "window can be hidden again" { -not (Test-Visible $app) }
    if ($app.HasExited) { throw "Stash quit on the second close" }
    Stop-Process $app -Force
    $app.WaitForExit()

    $data = Join-Path $env:APPDATA "Stash"
    New-Item -ItemType Directory -Force $data | Out-Null
    '{"close_to_tray": false}' | Set-Content (Join-Path $data "settings.json") -Encoding ascii
    $app = Start-Process $Exe -PassThru
    Wait-Until "window opens with the setting off" { Test-Visible $app }
    Start-Sleep 2
    [void]$app.CloseMainWindow()
    Wait-Until "closing quits with the setting off" { $app.HasExited }
} finally {
    if ($app -and -not $app.HasExited) { Stop-Process $app -Force }
}
