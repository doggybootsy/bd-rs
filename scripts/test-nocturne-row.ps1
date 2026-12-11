# Verifies a bd-rs build that applies native Phoenix channel-row styling.
$ErrorActionPreference = 'Stop'
$expected = '#222842'

if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {
    throw 'The paint test requires Windows.'
}

if (!('BD.RowPaintProbe' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;

namespace BD {
    public static class RowPaintProbe {
        [StructLayout(LayoutKind.Sequential)]
        public struct Point { public int X, Y; }

        [StructLayout(LayoutKind.Sequential)]
        public struct Rect { public int Left, Top, Right, Bottom; }

        [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
        [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window, out uint pid);
        [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
        [DllImport("user32.dll", SetLastError = true)] private static extern bool GetWindowRect(IntPtr window, out Rect bounds);
        [DllImport("user32.dll", SetLastError = true)] private static extern bool GetPhysicalCursorPos(out Point point);
        [DllImport("user32.dll")] private static extern IntPtr WindowFromPhysicalPoint(Point point);
        [DllImport("user32.dll")] private static extern IntPtr GetAncestor(IntPtr window, uint flags);
        [DllImport("user32.dll")] private static extern IntPtr GetDC(IntPtr window);
        [DllImport("user32.dll")] private static extern int ReleaseDC(IntPtr window, IntPtr context);
        [DllImport("gdi32.dll")] private static extern uint GetPixel(IntPtr context, int x, int y);

        public static string Bounds(IntPtr window) {
            Rect bounds;
            if (!GetWindowRect(window, out bounds))
                throw new Win32Exception(Marshal.GetLastWin32Error());
            return String.Format("{0},{1},{2},{3}", bounds.Left, bounds.Top, bounds.Right, bounds.Bottom);
        }

        public static Point Pointer() {
            Point point;
            if (!GetPhysicalCursorPos(out point))
                throw new Win32Exception(Marshal.GetLastWin32Error());
            return point;
        }

        public static string Pixel(IntPtr window, Point point) {
            if (GetForegroundWindow() != window || GetAncestor(WindowFromPhysicalPoint(point), 2) != window)
                throw new InvalidOperationException("Keep the saved points visible in the foreground Phoenix window.");

            IntPtr dc = GetDC(IntPtr.Zero);
            if (dc == IntPtr.Zero)
                throw new InvalidOperationException("Couldn't read the Windows desktop.");
            try {
                uint color = GetPixel(dc, point.X, point.Y);
                if (color == 0xffffffff)
                    throw new InvalidOperationException("Couldn't read the selected pixel.");
                return String.Format("#{0:x2}{1:x2}{2:x2}", color & 255, (color >> 8) & 255, (color >> 16) & 255);
            } finally {
                ReleaseDC(IntPtr.Zero, dc);
            }
        }
    }
}
'@
}

function Wait-ForPhoenix {
    param([string]$Prompt)
    [void](Read-Host "$Prompt Press Enter to start the countdown")
    for ($seconds = 6; $seconds -gt 0; $seconds--) {
        Write-Host "$seconds..."
        Start-Sleep -Seconds 1
    }
}

function Read-RowColors {
    if ([BD.RowPaintProbe]::GetForegroundWindow() -ne $window -or [BD.RowPaintProbe]::Bounds($window) -ne $bounds) {
        throw 'Keep the same Phoenix window in the foreground, at its original size and position.'
    }
    return [PSCustomObject]@{
        Target = [BD.RowPaintProbe]::Pixel($window, $targetPoint)
        Neighbor = [BD.RowPaintProbe]::Pixel($window, $neighborPoint)
    }
}

Write-Host 'Run this only with a bd-rs build that can apply and clear a native row style.'
Write-Host 'The test samples colors. It does not apply the style.'
Write-Host 'Keep the channel list and window position fixed. Leave the test theme off for the first capture.'
$previousDpi = [BD.RowPaintProbe]::SetThreadDpiAwarenessContext([IntPtr](-4))
try {
    Wait-ForPhoenix 'Focus Phoenix with its title bar. Hover over a flat part of the target row away from text and icons.'
    $window = [BD.RowPaintProbe]::GetForegroundWindow()
    [uint32]$clientPid = 0
    [void][BD.RowPaintProbe]::GetWindowThreadProcessId($window, [ref]$clientPid)
    $client = Get-Process -Id $clientPid
    try { $clientPath = $client.Path } finally { $client.Dispose() }
    if (!$clientPath -or [IO.Path]::GetFileName($clientPath) -notlike 'Discord*.exe') {
        throw 'The foreground window is not Discord Phoenix.'
    }
    $clientDir = Split-Path -Parent $clientPath
    $metadata = Get-Content -Raw -LiteralPath (Join-Path $clientDir 'discord-packaging.json') | ConvertFrom-Json
    if ($metadata.platform -ne 'win' -or $metadata.runtime_executable -ne [IO.Path]::GetFileName($clientPath) -or
        !(Test-Path -LiteralPath (Join-Path $clientDir 'discord_media_core.dll') -PathType Leaf)) {
        throw 'The foreground executable does not have recognized Phoenix packaging.'
    }
    $bounds = [BD.RowPaintProbe]::Bounds($window)
    $targetPoint = [BD.RowPaintProbe]::Pointer()
    [void][BD.RowPaintProbe]::Pixel($window, $targetPoint)

    Wait-ForPhoenix 'Return to Phoenix. Hover over a flat part of the adjacent channel row.'
    $neighborPoint = [BD.RowPaintProbe]::Pointer()
    [void][BD.RowPaintProbe]::Pixel($window, $neighborPoint)
    if ($targetPoint.X -eq $neighborPoint.X -and $targetPoint.Y -eq $neighborPoint.Y) {
        throw 'Pick a different point on the adjacent row.'
    }

    Wait-ForPhoenix 'Leave the theme off. Focus Phoenix and move the pointer to the title bar.'
    $before = Read-RowColors
    if ($before.Target -eq $expected) {
        throw "The target already had $expected before the test. Choose a flat point whose original color differs."
    }
    Wait-ForPhoenix 'Use bd-rs to apply the row style. Return to the same channel list and move the pointer to the title bar.'
    $applied = Read-RowColors
    Wait-ForPhoenix 'Use bd-rs to clear the row style. Return to the same channel list and move the pointer to the title bar.'
    $cleared = Read-RowColors

    Write-Host "Target    $($before.Target) -> $($applied.Target) -> $($cleared.Target)"
    Write-Host "Neighbor  $($before.Neighbor) -> $($applied.Neighbor) -> $($cleared.Neighbor)"
    if ($applied.Target -eq $before.Target -and $cleared.Target -eq $before.Target -and
        $applied.Neighbor -eq $before.Neighbor -and $cleared.Neighbor -eq $before.Neighbor) {
        Write-Host "NO COLOR CHANGE. The target stayed $($before.Target). A successful paint test must reach $expected."
        exit 1
    }
    if ($applied.Target -ne $expected -or $cleared.Target -ne $before.Target -or
        $applied.Neighbor -ne $before.Neighbor -or $cleared.Neighbor -ne $before.Neighbor) {
        throw 'FAIL. The target change, restoration, or neighboring row did not match the expected colors.'
    }
    Write-Host 'PASS. The target changed and restored, and the neighboring sample stayed the same.'
} finally {
    if ($previousDpi -ne [IntPtr]::Zero) {
        [void][BD.RowPaintProbe]::SetThreadDpiAwarenessContext($previousDpi)
    }
}
