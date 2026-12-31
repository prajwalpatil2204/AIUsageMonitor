# Clicks the buttons in the title bar of the dashboard and checks what they do.
# Used by .github/workflows/build.yml. Set AIM_DATA_DIR to a test folder first.
param([Parameter(Mandatory)][string]$Exe)
$ErrorActionPreference = 'Stop'
if (-not $env:AIM_DATA_DIR) { throw 'AIM_DATA_DIR is not set' }

Add-Type @"
using System; using System.Text; using System.Runtime.InteropServices;
public static class Bar {
  public delegate bool Each(IntPtr h, IntPtr l);
  public struct Rect { public int L, T, R, B; }
  public struct Pt { public int X, Y; }
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] static extern bool EnumWindows(Each e, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr h);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out Rect r);
  [DllImport("user32.dll")] static extern bool SystemParametersInfo(uint a, uint p, out Rect r, uint f);
  // True when the window fills the desktop work area (the maximized size), with a few pixels of slack.
  public static bool Filled(IntPtr h) {
    Rect w, area;
    GetWindowRect(h, out w);
    SystemParametersInfo(0x0030, 0, out area, 0); // SPI_GETWORKAREA
    return w.R - w.L >= (area.R - area.L) - 16 && w.B - w.T >= (area.B - area.T) - 16;
  }
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int how);
  [DllImport("user32.dll")] static extern int GetDpiForWindow(IntPtr h);
  [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out Rect r);
  [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref Pt p);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  static IntPtr At(int x, int y) { return (IntPtr)((y << 16) | (x & 0xffff)); }
  public static IntPtr Find(uint pid) {
    IntPtr found = IntPtr.Zero;
    EnumWindows((h, l) => {
      uint p; GetWindowThreadProcessId(h, out p);
      if (p == pid && IsWindowVisible(h)) {
        var s = new StringBuilder(99); GetWindowText(h, s, 99);
        if (s.ToString() == "TokenPulse") found = h;
      }
      return true;
    }, IntPtr.Zero);
    return found;
  }
  // What Windows is told about a place in the title bar, so many pixels from the right.
  public static int Hit(IntPtr h, int fromRight, out IntPtr screen) {
    Rect r; GetClientRect(h, out r);
    double f = GetDpiForWindow(h) / 96.0;
    int x = r.R - (int)(fromRight * f), y = (int)(18 * f);
    var o = new Pt { X = x, Y = y }; ClientToScreen(h, ref o);
    screen = At(o.X, o.Y);
    SendMessage(h, 0x200, IntPtr.Zero, At(x, y));
    return (int)SendMessage(h, 0x84, IntPtr.Zero, screen);
  }
  public static void Click(IntPtr h, int fromRight) {
    IntPtr at; int what = Hit(h, fromRight, out at);
    PostMessage(h, 0xA1, (IntPtr)what, at);
    PostMessage(h, 0xA2, (IntPtr)what, at);
  }
}
"@
[void][Bar]::SetProcessDPIAware()
$script:failed = $false
# Polls until the test is true, so a slow repaint on the runner is not a failure.
function Wait-Until([scriptblock]$Test, [int]$Seconds = 10) {
  $end = (Get-Date).AddSeconds($Seconds)
  while ((Get-Date) -lt $end) { if (& $Test) { return $true }; Start-Sleep -Milliseconds 250 }
  return $false
}

function Check([string]$What, [bool]$Ok) {
  if ($Ok) { "ok $What" } else { "FAILED $What"; $script:failed = $true }
}
# Places in the title bar from the right, and the numbers Windows has for them.
$places = [ordered]@{ 'free part' = @(300, 2); 'minimize' = @(115, 8); 'maximize' = @(69, 9); 'close' = @(23, 20) }
function Check-Places([string]$When) {
  foreach ($name in $places.Keys) {
    $at = [IntPtr]::Zero
    $hit = [Bar]::Hit($window, $places[$name][0], [ref]$at)
    Check "$When, $name is where it looks ($hit)" ($hit -eq $places[$name][1])
  }
}

$app = Start-Process (Resolve-Path $Exe).Path -ArgumentList '--page', 'dashboard' -PassThru
try {
  Start-Sleep 9
  $window = [Bar]::Find($app.Id)
  if ($window -eq [IntPtr]::Zero) { throw 'the dashboard did not open' }
  Check-Places 'normal size'
  [Bar]::Click($window, $places['maximize'][0])
  Check 'a click maximizes the window' (Wait-Until { [Bar]::Filled($window) })
  Check-Places 'maximized'
  [Bar]::Click($window, $places['maximize'][0])
  Check 'another click restores it' (Wait-Until { -not [Bar]::Filled($window) })
  [Bar]::Click($window, $places['minimize'][0]); Start-Sleep 2
  Check 'a click minimizes it' ([Bar]::IsIconic($window))
  [void][Bar]::ShowWindow($window, 9); Start-Sleep 2
  Check 'it comes back from the taskbar' (-not [Bar]::IsIconic($window))
  [Bar]::Click($window, $places['close'][0]); Start-Sleep 3
  Check 'a click closes it' ([Bar]::Find($app.Id) -eq [IntPtr]::Zero)
  $app.Refresh()
  Check 'the app stays in the tray' (-not $app.HasExited)
}
finally {
  if (-not $app.HasExited) { Stop-Process -Id $app.Id -Force; $app.WaitForExit() }
}
if ($script:failed) { exit 1 }