# Records TokenPulse memory and CPU every few seconds into a CSV file, so two
# versions can be compared. Run it on the PC while the app is open:
#   .\tools\perf-log.ps1 -Minutes 10 -Out perf-1.6.1-dashboard.csv
# Keep the window state the same for each run (dashboard open, minimised, or in the tray).
param(
  [int]$Minutes = 10,
  [int]$EverySeconds = 5,
  [string]$Out = "tokenpulse-perf.csv",
  [string]$ProcessName = "tokenpulse"
)
$ErrorActionPreference = 'Stop'
"time,working_set_mb,private_mb,cpu_seconds,threads" | Set-Content -Path $Out -Encoding utf8
$end = (Get-Date).AddMinutes($Minutes)
$lastCpu = $null
$lastTime = $null
while ((Get-Date) -lt $end) {
  $p = Get-Process -Name $ProcessName -ErrorAction SilentlyContinue | Select-Object -First 1
  if (-not $p) { "app is not running, stopping" | Write-Host; break }
  $now = Get-Date
  $ws = [math]::Round($p.WorkingSet64 / 1MB, 1)
  $pm = [math]::Round($p.PrivateMemorySize64 / 1MB, 1)
  $cpu = [math]::Round($p.TotalProcessorTime.TotalSeconds, 2)
  "$($now.ToString('s')),$ws,$pm,$cpu,$($p.Threads.Count)" | Add-Content -Path $Out -Encoding utf8
  $lastCpu = $cpu; $lastTime = $now
  Start-Sleep -Seconds $EverySeconds
}
"saved $Out" | Write-Host
