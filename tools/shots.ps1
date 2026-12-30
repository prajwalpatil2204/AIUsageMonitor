# Captures each page of the built app in light and dark, without needing a GPU.
# Used by .github/workflows/gpui-app.yml; the PNGs are uploaded as an artifact.
param([string]$Exe = 'target/release/tokenpulse.exe', [string]$Out = 'shots')
Add-Type -AssemblyName System.Drawing
if (-not ('Shot' -as [type])) {
Add-Type -ReferencedAssemblies System.Drawing, System.Drawing.Common @'
using System; using System.Text; using System.Drawing; using System.Runtime.InteropServices;
public static class Shot {
  public delegate bool P(IntPtr h, IntPtr l);
  [StructLayout(LayoutKind.Sequential)] public struct R { public int L, T, Rr, B; }
  [DllImport("user32.dll")] static extern bool EnumWindows(P p, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  public static string Take(uint pid, string prefix) {
    string found = "";
    EnumWindows((h, l) => {
      uint p; GetWindowThreadProcessId(h, out p);
      if (p != pid || !IsWindowVisible(h)) return true;
      R r; GetWindowRect(h, out r); int w = r.Rr - r.L, y = r.B - r.T;
      if (w < 200 || y < 200) return true;
      using (var b = new Bitmap(w, y)) { using (var g = Graphics.FromImage(b)) { var dc = g.GetHdc(); PrintWindow(h, dc, 2); g.ReleaseHdc(dc); }
        string f = prefix + ".png"; b.Save(f); found = f; }
      return false; }, IntPtr.Zero);
    return found;
  }
}
'@ }
[void][Shot]::SetProcessDPIAware()
New-Item -ItemType Directory -Force $Out | Out-Null
$env:AIM_DATA_DIR = "$env:RUNNER_TEMP\shots-data"
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize'
$pages = 'dashboard', 'providers', 'opencode', 'models', 'analytics', 'sessions', 'alerts', 'settings/0'
foreach ($mode in 'light', 'dark') {
  $value = if ($mode -eq 'light') { 1 } else { 0 }
  Set-ItemProperty -Path $key -Name AppsUseLightTheme -Value $value
  Set-ItemProperty -Path $key -Name SystemUsesLightTheme -Value $value
  foreach ($page in $pages) {
    $p = Start-Process (Resolve-Path $Exe) -ArgumentList '--page', $page -PassThru
    Start-Sleep -Seconds 9
    $p.Refresh()
    if ($p.HasExited) { "$mode $page EXITED $($p.ExitCode)"; continue }
    $name = ($page -replace '/', '-')
    $shot = [Shot]::Take([uint32]$p.Id, (Join-Path $Out "$mode-$name"))
    "$mode $page -> $shot"
    Stop-Process -Id $p.Id -Force
    Start-Sleep -Seconds 1
  }
}
