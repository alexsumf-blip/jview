# Снимает скриншоты JView на настоящей Windows (запускается в GitHub Actions).
#   powershell -File tools/screens/windows.ps1 -Exe target/release/JView.exe -Json sample.json -Out shots
param([string]$Exe, [string]$Json, [string]$Out, [string]$Lang = "ru", [string]$Theme = "light", [string]$Prefix = "windows", [switch]$OpenOnly)
$ErrorActionPreference = "Stop"
$env:JVIEW_NO_CRASH_DIALOG = "1"

# настройки JView: язык и тема
$cfg = Join-Path $env:APPDATA "JView"
New-Item -ItemType Directory -Force -Path $cfg | Out-Null
Set-Content -Path (Join-Path $cfg "settings.txt") -Value "lang=$Lang`ntheme=$Theme" -Encoding ASCII
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
public class W {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int hh, bool r);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr h, int a, out RECT r, int s);
}
"@
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$p = Start-Process -FilePath $Exe -ArgumentList "`"$((Resolve-Path $Json).Path)`"" -PassThru
$h = [IntPtr]::Zero
for ($i = 0; $i -lt 60 -and $h -eq [IntPtr]::Zero; $i++) { Start-Sleep -Milliseconds 500; $p.Refresh(); $h = $p.MainWindowHandle }
function Report-Crash {
    $p.Refresh()
    if ($p.HasExited) { Write-Host ("JView завершился, код 0x{0:X8}" -f $p.ExitCode) }
    $crash = Join-Path $cfg "crash.txt"
    if (Test-Path $crash) { Write-Host "---- crash.txt ----"; Get-Content $crash | Write-Host }
}
if ($h -eq [IntPtr]::Zero) { Report-Crash; throw "окно JView не появилось" }
$screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$w = [Math]::Min(1100, $screen.Width); $hh = [Math]::Min(700, $screen.Height - 40)
[W]::MoveWindow($h, 0, 0, $w, $hh, $true) | Out-Null
[W]::SetForegroundWindow($h) | Out-Null
Start-Sleep -Seconds 4

function Shot([string]$name) {
    [W]::SetForegroundWindow($h) | Out-Null
    Start-Sleep -Milliseconds 700
    $r = New-Object W+RECT
    if ([W]::DwmGetWindowAttribute($h, 9, [ref]$r, 16) -ne 0) { [W]::GetWindowRect($h, [ref]$r) | Out-Null }
    if (($r.R - $r.L) -le 0 -or ($r.B - $r.T) -le 0) { Report-Crash; throw "окно JView пропало перед снимком $name" }
    $bmp = New-Object System.Drawing.Bitmap ($r.R - $r.L), ($r.B - $r.T)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($r.L, $r.T, 0, 0, $bmp.Size)
    $bmp.Save((Join-Path $Out $name), [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
    Write-Host "снято: $name"
}
function Keys([string]$k, [int]$ms = 250) { [W]::SetForegroundWindow($h) | Out-Null; [System.Windows.Forms.SendKeys]::SendWait($k); Start-Sleep -Milliseconds $ms }

if ($OpenOnly) {
    Shot "$Prefix.png"
    Stop-Process -Id $p.Id -Force
    exit 0
}

# 1. Дерево: users → [0 … 999] → запись [2] (справа — её JSON)
Keys "{DOWN}"; Keys "{DOWN}"; Keys "{RIGHT}" 600
Keys "{DOWN}"; Keys "{RIGHT}" 600
Keys "{DOWN}"; Keys "{DOWN}"; Keys "{DOWN}"; Keys "{RIGHT}" 600
Shot "$Prefix-tree.png"

# 2. Поиск: Ctrl+F, «Харків»... SendKeys с кириллицей ненадёжен, ищем латиницу
Keys "^f"; Keys "Odesa"; Keys "{ENTER}" 4000
Shot "$Prefix-search.png"

Stop-Process -Id $p.Id -Force
