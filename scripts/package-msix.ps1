# Packages FaveShare for the Microsoft Store as an MSIX (Windows, Windows 10 SDK tools; CI: windows.yml).
# Wraps the jpackage app folder that `gradlew :windows:createDistributable` makes (the same files as the MSI)
# with kotlin/windows/packaging/msix/AppxManifest.xml, its logos and a resources.pri.
#
#   package-msix.ps1 -AppDir kotlin/windows/build/compose/binaries/main/app/FaveShare -Version 1.2.0 -Out build/msix [-TestSign]
#
# Writes <Out>/FaveShare-<Version>.msix, unsigned: upload it to Partner Center, the Store signs it.
# -TestSign also writes FaveShare-<Version>-test.msix signed with a throwaway self-signed certificate for the
# package's Publisher and trusts that certificate on this machine (needs admin), so CI can install it.
param(
  [Parameter(Mandatory)][string]$AppDir,
  [Parameter(Mandatory)][string]$Version,
  [Parameter(Mandatory)][string]$Out,
  [switch]$TestSign
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$pkg = Join-Path $root 'kotlin/windows/packaging/msix'
$AppDir = (Resolve-Path $AppDir).Path
if (-not (Test-Path (Join-Path $AppDir 'FaveShare.exe'))) { throw "no FaveShare.exe in $AppDir" }
if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "Version must be x.y.z, got $Version" }
$msixVersion = "$Version.0"   # the Store needs the fourth number to be 0

# Package identity (Partner Center > Product identity)
$id = @{}
Get-Content (Join-Path $pkg 'identity.properties') | Where-Object { $_ -match '^\s*[^#\s][^=]*=' } | ForEach-Object {
  $k, $v = $_ -split '=', 2; $id[$k.Trim()] = $v.Trim()
}
foreach ($k in 'identity.name', 'publisher', 'publisher.displayName') { if (-not $id[$k]) { throw "identity.properties: $k is missing" } }

# Windows SDK tools (newest x64 bin folder that has all three)
$kits = "${env:ProgramFiles(x86)}\Windows Kits\10\bin"
$bin = Get-ChildItem $kits -Directory -ErrorAction SilentlyContinue | Where-Object { $_.Name -match '^10\.' } | Sort-Object { [version]$_.Name } -Descending |
  ForEach-Object { Join-Path $_.FullName 'x64' } | Where-Object { (Test-Path "$_\makeappx.exe") -and (Test-Path "$_\makepri.exe") -and (Test-Path "$_\signtool.exe") } | Select-Object -First 1
if (-not $bin) { throw "Windows 10 SDK tools (makeappx, makepri, signtool) not found under $kits" }
Write-Host "SDK tools: $bin"
function Run($exe, [string[]]$a) { & "$bin\$exe" @a; if ($LASTEXITCODE -ne 0) { throw "$exe failed ($LASTEXITCODE)" } }

New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$stage = Join-Path $Out 'stage'
$pri = Join-Path $Out 'pri'
Remove-Item $stage, $pri -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory $stage, $pri | Out-Null

# Manifest with the identity and version filled in (XML-escaped)
$esc = { param($s) [System.Security.SecurityElement]::Escape($s) }
$manifest = Get-Content (Join-Path $pkg 'AppxManifest.xml') -Raw
$manifest = $manifest.Replace('$IDENTITY_NAME$', (& $esc $id['identity.name']))
$manifest = $manifest.Replace('$PUBLISHER_DISPLAY_NAME$', (& $esc $id['publisher.displayName']))
$manifest = $manifest.Replace('$PUBLISHER$', (& $esc $id['publisher']))
$manifest = $manifest.Replace('$VERSION$', $msixVersion)
if ($manifest -match '\$[A-Z_]+\$') { throw "manifest placeholder left: $($Matches[0])" }
[xml]$manifest | Out-Null   # well-formed

# resources.pri from the logos only (indexing the whole app folder would list every runtime file)
Copy-Item (Join-Path $pkg 'Assets') (Join-Path $pri 'Assets') -Recurse
[IO.File]::WriteAllText((Join-Path $pri 'AppxManifest.xml'), $manifest, [Text.UTF8Encoding]::new($false))
Run makepri.exe @('createconfig', '/cf', "$Out\priconfig.xml", '/dq', 'en-US', '/pv', '10.0.0', '/o')
Run makepri.exe @('new', '/pr', $pri, '/cf', "$Out\priconfig.xml", '/mn', "$pri\AppxManifest.xml", '/of', "$stage\resources.pri", '/o')

# Package folder: the app, the logos, the manifest, resources.pri
Copy-Item "$AppDir\*" $stage -Recurse
Copy-Item (Join-Path $pkg 'Assets') (Join-Path $stage 'Assets') -Recurse
[IO.File]::WriteAllText((Join-Path $stage 'AppxManifest.xml'), $manifest, [Text.UTF8Encoding]::new($false))

$msix = Join-Path $Out "FaveShare-$Version.msix"
Run makeappx.exe @('pack', '/d', $stage, '/p', $msix, '/o')
Write-Host "Store package: $msix ($([math]::Round((Get-Item $msix).Length / 1MB, 1)) MB, identity $($id['identity.name']) $msixVersion)"

if ($TestSign) {
  $test = Join-Path $Out "FaveShare-$Version-test.msix"
  Copy-Item $msix $test -Force
  $cert = New-SelfSignedCertificate -Type Custom -Subject $id['publisher'] -KeyUsage DigitalSignature -FriendlyName 'FaveShare MSIX test' `
    -CertStoreLocation 'Cert:\CurrentUser\My' -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}')
  $pfx = Join-Path $Out 'test-cert.pfx'
  $pw = ConvertTo-SecureString ([guid]::NewGuid().ToString()) -AsPlainText -Force
  Export-PfxCertificate -Cert $cert -FilePath $pfx -Password $pw | Out-Null
  $plain = [Runtime.InteropServices.Marshal]::PtrToStringBSTR([Runtime.InteropServices.Marshal]::SecureStringToBSTR($pw))
  Run signtool.exe @('sign', '/fd', 'SHA256', '/f', $pfx, '/p', $plain, $test)
  Import-PfxCertificate -FilePath $pfx -CertStoreLocation 'Cert:\LocalMachine\TrustedPeople' -Password $pw | Out-Null
  Remove-Item $pfx
  Write-Host "Test-signed package (certificate trusted on this machine only): $test"
}
