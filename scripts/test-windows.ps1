# Run in the extracted Windows test kit. Close Phoenix normally after its window appears.
[CmdletBinding()]
param(
    [string]$Launcher = (Join-Path $PSScriptRoot 'BetterDiscord.exe'),
    [string]$Plugin = (Join-Path $PSScriptRoot 'hello.wasm')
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

foreach ($launch in 1..2) {
    Write-Host "Launch $launch of 2. Once the Phoenix window appears, close Phoenix fully (including the system tray) to continue. Sign-in is optional."
    & $Launcher --profile $profileDir
    if ($LASTEXITCODE -ne 0) { throw "Phoenix or the launcher exited with $LASTEXITCODE." }
    $stores = @(Get-ChildItem -LiteralPath (Join-Path $profileDir 'plugin-data') -Filter '*.json' |
        Where-Object Name -ne 'addons.json')
    if ($stores.Count -ne 1) { throw 'Expected one plugin store after the first visible window.' }
    $saved = Get-Content -Raw -LiteralPath $stores[0].FullName | ConvertFrom-Json
    if ([string]$saved.launches -ne [string]$launch) { throw "Expected hello launch count $launch, got '$($saved.launches)'." }
}
$log = Get-Content -Raw -LiteralPath (Join-Path $profileDir 'logs\launcher.log')
if ($log -notmatch 'window appeared:') { throw 'The plugin did not receive a Phoenix window event.' }
if ($log -notmatch 'bye after') { throw 'The plugin stop callback was not observed.' }
Write-Host "PASS on $env:PROCESSOR_ARCHITECTURE -- two launches, window events, clean stops and persisted plugin data."
