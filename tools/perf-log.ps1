<#
.SYNOPSIS
  Records the memory and CPU of tokenpulse.exe to a CSV file, once every few seconds.

.DESCRIPTION
  Run this while TokenPulse is open. Do the same test three times, 10 minutes each:
    1. Dashboard open and visible.
    2. Dashboard minimised (the app still runs).
    3. Only the tray icon (dashboard closed, no overlay).
  Use one row per sample. Give each run a name with -Scenario so the files do not mix.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File tools\perf-log.ps1 -Scenario dashboard-open -Minutes 10
#>
param(
    [Parameter(Mandatory = $true)][string]$Scenario,
    [int]$Minutes = 10,
    [int]$IntervalSeconds = 5,
    [string]$OutDir = (Join-Path $env:USERPROFILE 'TokenPulse-perf')
)

$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$file = Join-Path $OutDir "$Scenario-$stamp.csv"
"time,working_set_mb,private_mb,cpu_seconds_total,threads,handles" | Set-Content -Path $file -Encoding utf8

$end = (Get-Date).AddMinutes($Minutes)
$previousCpu = $null
$previousTime = $null
Write-Host "Logging to $file for $Minutes minutes..."

while ((Get-Date) -lt $end) {
    $procs = Get-Process -Name tokenpulse -ErrorAction SilentlyContinue
    if (-not $procs) {
        Write-Warning "tokenpulse.exe is not running. Stopping."
        break
    }
    # Use the first instance (the app is single-instance).
    $p = $procs | Select-Object -First 1
    $now = Get-Date
    $cpu = [math]::Round($p.TotalProcessorTime.TotalSeconds, 2)
    $line = '{0},{1:N1},{2:N1},{3},{4},{5}' -f `
        $now.ToString('HH:mm:ss'),
        ($p.WorkingSet64 / 1MB),
        ($p.PrivateMemorySize64 / 1MB),
        $cpu,
        $p.Threads.Count,
        $p.HandleCount
    Add-Content -Path $file -Value $line -Encoding utf8
    Start-Sleep -Seconds $IntervalSeconds
}

# Summary: average and peak memory, and CPU percent over the run.
$rows = Import-Csv -Path $file
if ($rows.Count -gt 1) {
    $ws = $rows | ForEach-Object { [double]$_.working_set_mb }
    $pm = $rows | ForEach-Object { [double]$_.private_mb }
    $first = $rows[0]; $last = $rows[-1]
    $cpuDelta = [double]$last.cpu_seconds_total - [double]$first.cpu_seconds_total
    $secs = ([datetime]::ParseExact($last.time, 'HH:mm:ss', $null) - [datetime]::ParseExact($first.time, 'HH:mm:ss', $null)).TotalSeconds
    if ($secs -le 0) { $secs = 1 }
    Write-Host ("Scenario {0}: working set avg {1:N1} MB, peak {2:N1} MB; private avg {3:N1} MB; CPU {4:N2}% of one core" -f `
        $Scenario, ($ws | Measure-Object -Average).Average, ($ws | Measure-Object -Maximum).Maximum, `
        ($pm | Measure-Object -Average).Average, (100 * $cpuDelta / $secs))
}
Write-Host "Done: $file"
