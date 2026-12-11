# Run in the extracted Windows test kit. Close Phoenix normally after its window appears.
[CmdletBinding()]
param(
    [string]$Launcher = (Join-Path $PSScriptRoot 'BetterDiscord.exe'),
    [string]$Plugin = (Join-Path $PSScriptRoot 'hello.wasm'),
    [switch]$LaunchCached
)

$ErrorActionPreference = 'Stop'
if (!(Test-Path -LiteralPath $Launcher -PathType Leaf) -or !(Test-Path -LiteralPath $Plugin -PathType Leaf)) {
    throw 'Supply the built BetterDiscord.exe and hello.wasm or run this script from the extracted test kit.'
}
$profileDir = Join-Path $env:TEMP ('BD Phoenix test ' + [guid]::NewGuid().ToString('N'))
$pluginDir = New-Item -ItemType Directory -Path (Join-Path $profileDir 'plugins') -Force
Copy-Item -LiteralPath $Plugin -Destination (Join-Path $pluginDir.FullName 'hello.wasm')
Write-Host "Test profile and logs: $profileDir"
& $Launcher --profile $profileDir --prepare
if ($LASTEXITCODE -ne 0) { throw "Preparing Phoenix failed ($LASTEXITCODE)." }

$logPath = Join-Path $profileDir 'logs\launcher.log'
foreach ($launch in 1..2) {
    $previousLines = @(Get-Content -LiteralPath $logPath).Count
    if ($LaunchCached) {
        Write-Host "Launch $launch of 2. Close the test client after its main window appears. Sign-in is optional."
        & $Launcher --profile $profileDir --launch
    } else {
        Read-Host "Launch $launch of 2. Open your installed Discord Phoenix normally. With its main window visible, press Enter"
        Write-Host 'Once hello logs a window event, quit Phoenix normally (including the system tray) to continue.'
        & $Launcher --profile $profileDir
    }
    if ($LASTEXITCODE -ne 0) { throw "Phoenix or the launcher exited with $LASTEXITCODE." }
    $sessionLog = (Get-Content -LiteralPath $logPath | Select-Object -Skip $previousLines) -join "`n"
    if ($sessionLog -notmatch 'window appeared:') { throw "No Phoenix window event on launch $launch." }
    if ($sessionLog -notmatch 'bye after') { throw "No plugin stop callback on launch $launch." }
    $stores = @(Get-ChildItem -LiteralPath (Join-Path $profileDir 'plugin-data') -Filter '*.json' |
        Where-Object Name -ne 'addons.json')
    if ($stores.Count -ne 1) { throw 'Expected one plugin store after the first visible window.' }
    $saved = Get-Content -Raw -LiteralPath $stores[0].FullName | ConvertFrom-Json
    if ([string]$saved.launches -ne [string]$launch) { throw "Expected hello launch count $launch, got '$($saved.launches)'." }
}
Write-Host "PASS on $env:PROCESSOR_ARCHITECTURE -- two launches, window events, clean stops and persisted plugin data."
