# Installs a FaveShare installer (MSI or the jpackage setup EXE) silently, runs the INSTALLED
# FaveShare.exe in its hidden smoke-test mode (kotlin/windows/.../SmokeTest.kt) against the lp test
# peer, checks the result JSON and the Start-menu shortcut, uninstalls and checks the app is gone.
# Usage: windows-installed-smoke.ps1 -Installer <path> -Lp <lp.exe> -Out <dir>
param([Parameter(Mandatory)][string]$Installer, [Parameter(Mandatory)][string]$Lp, [Parameter(Mandatory)][string]$Out, [int]$TimeoutSeconds = 180)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $Out | Out-Null
$Installer = (Resolve-Path $Installer).Path; $Lp = (Resolve-Path $Lp).Path
$isMsi = $Installer.EndsWith('.msi')

function Wait-Proc($p, $seconds, $what) {
  if (-not $p.WaitForExit($seconds * 1000)) { try { $p.Kill($true) } catch {}; throw "$what did not finish in $seconds s" }
  return $p.ExitCode
}
function Find-App {
  $roots = @("$env:LOCALAPPDATA", "$env:ProgramFiles", "${env:ProgramFiles(x86)}") | Where-Object { $_ }
  foreach ($r in $roots) { $c = Join-Path $r 'FaveShare\FaveShare.exe'; if (Test-Path $c) { return $c } }
  $key = Get-ChildItem 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall', 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall' -ErrorAction SilentlyContinue |
    Get-ItemProperty | Where-Object { $_.DisplayName -eq 'FaveShare' } | Select-Object -First 1
  if ($key -and $key.InstallLocation) { $c = Join-Path $key.InstallLocation 'FaveShare.exe'; if (Test-Path $c) { return $c } }
  return $null
}
function Find-Shortcut {
  $dirs = @("$env:APPDATA\Microsoft\Windows\Start Menu\Programs", "$env:ProgramData\Microsoft\Windows\Start Menu\Programs")
  Get-ChildItem $dirs -Recurse -Filter 'FaveShare*.lnk' -ErrorAction SilentlyContinue | Select-Object -First 1
}

# Install
if ($isMsi) {
  $p = Start-Process msiexec.exe -ArgumentList @('/i', "`"$Installer`"", '/qn', '/norestart', '/l*v', "`"$Out\install.log`"") -PassThru
} else {
  $p = Start-Process $Installer -ArgumentList @('/quiet', '/norestart', '/l*v', "`"$Out\install.log`"") -PassThru
}
$code = Wait-Proc $p 300 'install'
if ($code -ne 0) { throw "install exited $code (see install.log)" }
$exe = Find-App
if (-not $exe) { throw 'FaveShare.exe not found after install' }
Write-Host "installed: $exe"
$lnk = Find-Shortcut
if (-not $lnk) { throw 'Start-menu shortcut not found' }
Write-Host "shortcut: $($lnk.FullName)"

# Run the installed app in smoke-test mode
$p = Start-Process $exe -ArgumentList @('--smoke-test', "`"$Out`"", '--smoke-lp', "`"$Lp`"", '--smoke-timeout', ($TimeoutSeconds - 30)) -PassThru
$code = Wait-Proc $p $TimeoutSeconds 'FaveShare.exe --smoke-test'
$resultFile = Join-Path $Out 'smoke-result.json'
if (-not (Test-Path $resultFile)) { throw "no smoke-result.json (app exit $code)" }
$result = Get-Content $resultFile -Raw | ConvertFrom-Json
$result.steps | ForEach-Object { Write-Host ("{0,-5} {1,6} ms  {2}  {3}" -f $(if ($_.ok) { 'ok' } else { 'FAIL' }), $_.ms, $_.name, $_.detail) }
Write-Host ("versions: " + ($result.versions | ConvertTo-Json -Compress))
if (-not $result.pass -or $code -ne 0) { throw "smoke test failed (exit $code): $($result.error)" }

# Uninstall
$appDir = Split-Path $exe
if ($isMsi) {
  $p = Start-Process msiexec.exe -ArgumentList @('/x', "`"$Installer`"", '/qn', '/norestart', '/l*v', "`"$Out\uninstall.log`"") -PassThru
} else {
  # The jpackage EXE has no silent uninstall (/uninstall waits on UI): remove the MSI product it installed.
  $key = Get-ChildItem 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall', 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall' -ErrorAction SilentlyContinue |
    Where-Object { (Get-ItemProperty $_.PSPath).DisplayName -eq 'FaveShare' } | Select-Object -First 1
  if (-not $key) { throw 'FaveShare not in the Uninstall registry' }
  $p = Start-Process msiexec.exe -ArgumentList @('/x', $key.PSChildName, '/qn', '/norestart', '/l*v', "`"$Out\uninstall.log`"") -PassThru
}
$code = Wait-Proc $p 300 'uninstall'
if ($code -ne 0) { throw "uninstall exited $code" }
if (Test-Path (Join-Path $appDir 'FaveShare.exe')) { throw "app still at $appDir after uninstall" }
if (Find-Shortcut) { throw 'Start-menu shortcut still there after uninstall' }
Write-Host 'installed-app smoke test passed; uninstalled cleanly'
