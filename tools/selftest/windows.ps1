# Both apps, installed and started as on a Windows without Microsoft's Visual C++ runtime. For a
# throwaway machine of GitHub's only, as an administrator: it installs the desktop app and moves
# the runtime's DLLs in System32 aside while it runs. Used by release-check.yml (the released
# files) and ci.yml (a debug build's).
#
#   pwsh tools/selftest/windows.ps1 -Setup <…-setup.exe> -Terminal <folder of coxswain.exe> -Version X.Y.Z
#
# That no program of ours imports the runtime at all is proven by tools/windows-imports.py; this
# shows that they start and run without it, DuckDB's C++ and its exceptions too.
param(
  [Parameter(Mandatory)][string]$Setup,
  [Parameter(Mandatory)][string]$Terminal,
  [Parameter(Mandatory)][string]$Version
)
$ErrorActionPreference = 'Stop'
if (-not $env:GITHUB_ACTIONS) { throw 'Only for a throwaway machine of GitHub Actions: it changes System32.' }
$system = "$env:SystemRoot\System32"
$work = Join-Path $env:RUNNER_TEMP 'windows-selftest'
New-Item -ItemType Directory $work | Out-Null
$Terminal = (Resolve-Path $Terminal).Path

# One run to its end: what it printed (both streams). Its stdin gets $text and stays open: the SQL
# child takes a closed one for its app being gone.
function Invoke-App([string]$exe, [string[]]$arguments, [string]$text) {
  $start = [Diagnostics.ProcessStartInfo]::new($exe)
  $arguments | ForEach-Object { $start.ArgumentList.Add($_) }
  $start.WorkingDirectory = $work
  $start.RedirectStandardInput = $start.RedirectStandardOutput = $start.RedirectStandardError = $true
  $app = [Diagnostics.Process]::Start($start)
  $out = $app.StandardOutput.ReadToEndAsync()
  $err = $app.StandardError.ReadToEndAsync()
  # A program that died at its start has closed it: its exit code, below, says why.
  try { $app.StandardInput.Write($text); $app.StandardInput.Flush() } catch [IO.IOException] { Write-Host "$exe took no input" }
  if (-not $app.WaitForExit(120000)) { $app.Kill($true); throw "$exe $arguments did not end in two minutes" }
  $app.WaitForExit()
  # A DLL that is not found ends the program with 0xC0000135 before its first line.
  Write-Host "$exe $arguments : exit 0x$('{0:X}' -f $app.ExitCode)"
  $out.Result + $err.Result
}

function Assert-Says([string]$said, [string]$pattern, [string]$what) {
  Write-Host $said
  if ($said -notmatch $pattern) { throw "$what : not the answer expected ($pattern)" }
}

# The program and what it started; one of those already gone is no fault of the app.
function Stop-App($app) {
  try { $app.Kill($true) } catch { Write-Host "Stopping it: $_" }
}

function Test-Sql([string]$exe) {
  foreach ($q in @(@('select a+b as s from data', '(?m)^42\r?$'), @('select nosuch from data', 'Binder Error.*nosuch'))) {
    Assert-Says (Invoke-App $exe @('--sql-query', 'csv', "$work\t.csv") "$($q[0].Length)`n$($q[0])") $q[1] "SQL in $exe"
  }
}

Write-Host "Installing $Setup"
$install = Start-Process -FilePath (Resolve-Path $Setup).Path -ArgumentList '/S' -Wait -PassThru
if ($install.ExitCode -ne 0) { throw "the installer ended with $($install.ExitCode)" }
$entry = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Coxswain'
if ($entry.DisplayVersion -ne $Version) { throw "installed: $($entry.DisplayVersion), not $Version" }
$gui = Join-Path $entry.InstallLocation.Trim('"') 'coxswain-gui.exe'
Set-Content "$work\t.csv" "a,b`n40,2`n" -NoNewline # one kind of line end: DuckDB refuses a mix

# Read once before the DLLs go: PowerShell's own module for it may load them.
Get-CimInstance Win32_Process -Filter "ProcessId=$PID" | Out-Null
$path = $env:PATH
$moved = @()
try {
  # Not *_clr0400.dll: .NET Framework's own copies, part of Windows, which no program asks for by the runtime's names.
  foreach ($dll in Get-ChildItem $system -File | Where-Object Name -Match '^(msvcp|vcruntime|concrt|vccorlib)140(?!.*_clr0400).*\.dll$') {
    Rename-Item $dll.FullName "$($dll.Name).aside"
    $moved += $dll.FullName
  }
  Write-Host "Moved aside: $($moved -join ', ')"
  # Other programs on the machine bring copies of their own in folders on the PATH.
  $env:PATH = "$system;$env:SystemRoot"
  & "$system\where.exe" msvcp140.dll vcruntime140.dll 2>$null
  if ($LASTEXITCODE -eq 0) { throw 'the runtime can still be found: this would prove nothing' }

  Assert-Says (Invoke-App "$Terminal\coxswain.exe" @('--version')) "^coxswain $([regex]::Escape($Version))\s*$" 'coxswain --version'
  Assert-Says (Invoke-App "$Terminal\cox.exe" @('--version')) ([regex]::Escape($Version)) 'cox --version'
  Assert-Says (Invoke-App $gui @('--version')) "^coxswain-gui $([regex]::Escape($Version))\s*$" 'coxswain-gui --version'
  Test-Sql "$Terminal\coxswain.exe"
  Test-Sql $gui

  # The terminal app, live in a console of its own.
  $tui = Start-Process "$Terminal\coxswain.exe" -WorkingDirectory $work -WindowStyle Hidden -PassThru
  Start-Sleep 15
  if ($tui.HasExited) { throw "the terminal app ended by itself: $($tui.ExitCode)" }
  Write-Host 'The terminal app is up.'
  Stop-App $tui

  # The desktop app: its window, and the web view's process it starts once it draws its page. A
  # time limit against a hang only.
  $app = Start-Process $gui -WorkingDirectory $work -PassThru
  $web = $null
  foreach ($i in 1..90) {
    Start-Sleep 2
    $app.Refresh()
    if ($app.HasExited) { throw "the desktop app ended by itself: $($app.ExitCode)" }
    $web = Get-CimInstance Win32_Process -Filter "ParentProcessId=$($app.Id) AND Name='msedgewebview2.exe'"
    if ($web -and $app.MainWindowHandle -ne 0) { break }
  }
  if (-not $web -or $app.MainWindowHandle -eq 0) { throw "no window (handle $($app.MainWindowHandle)) or no web view ($($web.ProcessId))" }
  Start-Sleep 10
  $app.Refresh()
  if ($app.HasExited) { throw "the desktop app did not stay up: $($app.ExitCode)" }
  Write-Host "The desktop app is up: window '$($app.MainWindowTitle)', web view process $($web.ProcessId -join ', ')."
  Stop-App $app
} finally {
  $env:PATH = $path
  $moved | ForEach-Object { Rename-Item "$_.aside" (Split-Path $_ -Leaf) }
}
