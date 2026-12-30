# Upgrades the released version to this one, starts it, and uninstalls it.
# Used by .github/workflows/build.yml.
param([Parameter(Mandatory)][string]$Released, [Parameter(Mandatory)][string]$New, [Parameter(Mandatory)][string]$Version)

# It replaces and removes an installed TokenPulse.
if (-not $env:CI) { throw 'Only for GitHub Actions' }
$ErrorActionPreference = 'Stop'

$folder = "$env:LOCALAPPDATA\Programs\TokenPulse"
$exe = "$folder\TokenPulse.exe"
$database = "$env:LOCALAPPDATA\TokenPulse\tokenpulse.db"
$uninstall = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{8F4A6C1E-2B7D-4E93-9C55-A1B2C3D4E5F6}'

function Assert([bool]$Ok, [string]$What) {
  if (-not $Ok) { throw "FAILED: $What" }
  "ok $What"
}

function Install([string]$Setup) {
  $setupProcess = Start-Process $Setup -ArgumentList '/S' -PassThru -Wait
  Assert ($setupProcess.ExitCode -eq 0) "installed $(Split-Path $Setup -Leaf)"
}

function Test-Start([string]$What) {
  $app = Start-Process $exe -PassThru
  Start-Sleep -Seconds 10
  $app.Refresh()
  Assert (-not $app.HasExited) "$What starts"
}

Install $Released
Test-Start 'the released version'
Assert (Test-Path $database) 'it has a database'

# The released version still runs, as it does for most users.
Install $New
Assert ((Get-ItemProperty $uninstall).DisplayVersion -eq $Version) "Windows lists version $Version"
Assert ((Get-Item $exe).VersionInfo.ProductVersion -like "$Version*") 'the app was replaced'
Assert (Test-Path "$folder\licenses.html") 'the licenses are there'
Test-Start 'the new version'

# A polite request ends the app and not only its icon.
taskkill /IM TokenPulse.exe | Out-Null
Start-Sleep -Seconds 5
Assert (-not (Get-Process TokenPulse -ErrorAction SilentlyContinue)) 'it ends when asked to'

Test-Start 'it again'
Start-Process "$folder\uninstall.exe" -ArgumentList '/S' -Wait
foreach ($i in 1..30) {
  if (-not (Test-Path $folder)) { break }
  Start-Sleep -Seconds 1
}
Assert (-not (Test-Path $folder)) 'uninstalling removes the app'
Assert (-not (Test-Path $uninstall)) 'Windows no longer lists it'
Assert (Test-Path $database) 'the database is kept'