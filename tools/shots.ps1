# Captures each page of the built app in light and dark, without needing a GPU.
# Used by .github/workflows/build.yml; the PNGs are uploaded as an artifact.
param([string]$Exe = 'target/release/tokenpulse.exe', [string]$Out = 'shots')

# It changes the theme of Windows and never changes it back.
if (-not $env:CI) { throw 'Only for GitHub Actions' }

Add-Type -AssemblyName System.Drawing
# Only the Win32 calls are declared here. Bitmaps are made in PowerShell,
# because the System.Drawing types are not visible to Add-Type in PowerShell 7.
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Win {
  public delegate bool P(IntPtr h, IntPtr l);
  [StructLayout(LayoutKind.Sequential)] public struct R { public int L, T, Rr, B; }
  [DllImport("user32.dll")] public static extern bool EnumWindows(P p, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
}
'@
[void][Win]::SetProcessDPIAware()
New-Item -ItemType Directory -Force $Out | Out-Null
# Keep the sample data directory the workflow seeded; only default one if unset.
if (-not $env:AIM_DATA_DIR) { $env:AIM_DATA_DIR = "$env:RUNNER_TEMP\shots-data" }

function Save-Window([uint32]$procId, [string]$path) {
  $script:hit = [IntPtr]::Zero
  [void][Win]::EnumWindows({ param($h, $l)
      [uint32]$p = 0
      [void][Win]::GetWindowThreadProcessId($h, [ref]$p)
      if ($p -eq $procId -and [Win]::IsWindowVisible($h) -and $script:hit -eq [IntPtr]::Zero) {
        $r = New-Object Win+R
        [void][Win]::GetWindowRect($h, [ref]$r)
        if (($r.Rr - $r.L) -ge 200 -and ($r.B - $r.T) -ge 200) { $script:hit = $h }
      }
      return $true }, [IntPtr]::Zero)
  if ($script:hit -eq [IntPtr]::Zero) { return $false }
  $r = New-Object Win+R
  [void][Win]::GetWindowRect($script:hit, [ref]$r)
  $bmp = New-Object System.Drawing.Bitmap ($r.Rr - $r.L), ($r.B - $r.T)
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $dc = $g.GetHdc()
  [void][Win]::PrintWindow($script:hit, $dc, 2)
  $g.ReleaseHdc($dc)
  $bmp.Save($path)
  $g.Dispose(); $bmp.Dispose()
  return $true
}

$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize'
$pages = 'dashboard', 'providers', 'opencode', 'models', 'analytics', 'sessions', 'alerts', 'settings/0', 'settings/5', 'settings/6'
$failed = $false
foreach ($mode in 'light', 'dark') {
  $value = if ($mode -eq 'light') { 1 } else { 0 }
  Set-ItemProperty -Path $key -Name AppsUseLightTheme -Value $value
  Set-ItemProperty -Path $key -Name SystemUsesLightTheme -Value $value
  foreach ($page in $pages) {
    $p = Start-Process (Resolve-Path $Exe) -ArgumentList '--page', $page -PassThru
    Start-Sleep -Seconds 9
    $p.Refresh()
    if ($p.HasExited) { "$mode $page EXITED $($p.ExitCode)"; $failed = $true; continue }
    $name = ($page -replace '/', '-')
    $path = Join-Path (Resolve-Path $Out) "$mode-$name.png"
    $ok = Save-Window ([uint32]$p.Id) $path
    "$mode $page -> saved=$ok $path"
    if (-not $ok) { $failed = $true }
    Stop-Process -Id $p.Id -Force
    # Only one copy can run: the next one would end at once.
    $p.WaitForExit()
    Start-Sleep -Seconds 1
  }
}
if ($failed) { exit 1 }
