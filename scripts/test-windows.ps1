# Run in the extracted Windows test kit and follow the prompts for both launches.
[CmdletBinding()]
param(
    [string]$Launcher = (Join-Path $PSScriptRoot 'BetterDiscord.exe'),
    [string]$Plugin = (Join-Path $PSScriptRoot 'hello.wasm'),
    [switch]$LaunchCached
)

$ErrorActionPreference = 'Stop'

function Get-NativeMachine {
    if (-not ('BD.WindowsMachine' -as [type])) {
        Add-Type -Namespace BD -Name WindowsMachine -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("kernel32.dll", SetLastError = true)]
public static extern bool IsWow64Process2(System.IntPtr process, out ushort processMachine, out ushort nativeMachine);
'@
    }
    $shell = [Diagnostics.Process]::GetCurrentProcess()
    try {
        [uint16]$processMachine = 0
        [uint16]$nativeMachine = 0
        if (-not [BD.WindowsMachine]::IsWow64Process2($shell.Handle, [ref]$processMachine, [ref]$nativeMachine)) {
            throw [ComponentModel.Win32Exception]::new([Runtime.InteropServices.Marshal]::GetLastWin32Error())
        }
        return $nativeMachine
    } finally { $shell.Dispose() }
}

function Get-MachineName($machine) {
    switch ($machine) {
        0x8664 { 'x64' }
        0xaa64 { 'ARM64' }
        default { '0x{0:X4}' -f $machine }
    }
}

function Assert-NativeImage($path, $label, $expectedMachine) {
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($path))
    try {
        if ($reader.ReadUInt16() -ne 0x5a4d) { throw "Invalid executable: $path" }
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550) { throw "Invalid PE signature: $path" }
        $machine = $reader.ReadUInt16()
        if ($machine -ne $expectedMachine) {
            throw "$label is $(Get-MachineName $machine). This PC needs the $(Get-MachineName $expectedMachine) build for the native test."
        }
    } finally { $reader.Dispose() }
}

if (!(Test-Path -LiteralPath $Launcher -PathType Leaf) -or !(Test-Path -LiteralPath $Plugin -PathType Leaf)) {
    throw 'Supply the built BetterDiscord.exe and hello.wasm or run this script from the extracted test kit.'
}
$Launcher = (Get-Item -LiteralPath $Launcher).FullName
$hostMachine = Get-NativeMachine
$architecture = Get-MachineName $hostMachine
if ($architecture -notin 'x64', 'ARM64') { throw "Unsupported Windows machine type $architecture." }
Assert-NativeImage $Launcher 'BetterDiscord.exe' $hostMachine
$profileDir = Join-Path $env:TEMP ('BD Phoenix test ' + [guid]::NewGuid().ToString('N'))
$pluginDir = New-Item -ItemType Directory -Path (Join-Path $profileDir 'plugins') -Force
Copy-Item -LiteralPath $Plugin -Destination (Join-Path $pluginDir.FullName 'hello.wasm')
Write-Host "Test profile and logs: $profileDir"
& $Launcher --profile $profileDir --prepare
if ($LASTEXITCODE -ne 0) { throw "Preparing Phoenix failed ($LASTEXITCODE)." }

$logPath = Join-Path $profileDir 'logs\launcher.log'
foreach ($launch in 1..2) {
    $previousLines = @(Get-Content -LiteralPath $logPath).Count
    $start = [Diagnostics.ProcessStartInfo]::new($Launcher, ('--profile "{0}"' -f $profileDir))
    $start.UseShellExecute = $false
    if ($LaunchCached) {
        Write-Host "Launch $launch of 2. Leave the test window open until prompted. Sign-in is optional."
        $start.Arguments += ' --launch'
    } else {
        Read-Host "Launch $launch of 2. Open your installed Discord Phoenix normally. With its main window visible, press Enter"
    }
    $observer = [Diagnostics.Process]::Start($start)
    try {
        $timer = [Diagnostics.Stopwatch]::StartNew()
        do {
            $newLog = (Get-Content -LiteralPath $logPath | Select-Object -Skip $previousLines) -join "`n"
            if ($newLog -match 'observing Windows Phoenix pid=(\d+)\b') { break }
            if ($observer.HasExited) { throw "Launcher exited before identifying Phoenix (code $($observer.ExitCode))." }
            if ($timer.Elapsed.TotalSeconds -ge 60) { throw 'Timed out waiting for the launcher to identify Phoenix.' }
            Start-Sleep -Milliseconds 200
        } while ($true)
        $client = Get-CimInstance -ClassName Win32_Process -Property ExecutablePath -Filter "ProcessId = $($Matches[1])"
        if (-not $client.ExecutablePath) { throw 'Could not read the running Phoenix executable path. Keep its window open during the check.' }
        Assert-NativeImage $client.ExecutablePath 'Discord Phoenix' $hostMachine
        Write-Host "Confirmed $architecture Phoenix. Once hello logs a window event, quit Phoenix normally (including the system tray) to continue."
        $observer.WaitForExit()
        if ($observer.ExitCode -ne 0) { throw "Phoenix or the launcher exited with $($observer.ExitCode)." }
    } finally {
        if (-not $observer.HasExited) { $observer.Kill() }
        $observer.Dispose()
    }
    $sessionLog = (Get-Content -LiteralPath $logPath | Select-Object -Skip $previousLines) -join "`n"
    if ($sessionLog -notmatch 'window appeared:') { throw "No Phoenix window event on launch $launch." }
    if ($sessionLog -notmatch 'bye after') { throw "No plugin stop callback on launch $launch." }
    $stores = @(Get-ChildItem -LiteralPath (Join-Path $profileDir 'plugin-data') -Filter '*.json' |
        Where-Object Name -ne 'addons.json')
    if ($stores.Count -ne 1) { throw 'Expected one plugin store after the first visible window.' }
    $saved = Get-Content -Raw -LiteralPath $stores[0].FullName | ConvertFrom-Json
    if ([string]$saved.launches -ne [string]$launch) { throw "Expected hello launch count $launch, got '$($saved.launches)'." }
}
Write-Host "PASS on native $architecture -- two launches, window events, clean stops and persisted plugin data."
