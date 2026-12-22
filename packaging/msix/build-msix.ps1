# Builds Curvexa's MSIX package (Microsoft Store upload, or sideloading with -Sign).
# Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>
#
# Store:     .\packaging\msix\build-msix.ps1      (the defaults below are Curvexa's Partner Center identity)
# ARM64:     add -Arch arm64 on a Windows on ARM machine (the "windows-arm" GitHub workflow does this)
# Bundle:    .\packaging\msix\build-msix.ps1 -Bundle    (joins this version's x64 and arm64 .msix in target\msix)
# Sideload:  .\packaging\msix\build-msix.ps1 -Sign      (self-signed; trust the .cer once, then install the .msix)
#
# makeappx.exe and signtool.exe come from the Windows SDK; when it is not installed they are
# fetched once from NuGet (Microsoft.Windows.SDK.BuildTools) into packaging\.tools.
param(
    [string]$Version = "",
    # From Partner Center > Curvexa > Product identity (Store ID 9P5H33Q976ZT).
    [string]$IdentityName = "IndianInstituteofTechnolo.Curvexa",
    [string]$Publisher = "CN=0CC56327-9D7A-4136-BA51-0C3FDD52BCAC",
    [string]$PublisherDisplayName = "Indian Institute of Technology Kharagpur, India",
    [ValidateSet("x64", "arm64")][string]$Arch = "x64",
    [switch]$Bundle,
    [switch]$Sign,
    [switch]$NoBuild
)
$ErrorActionPreference = "Stop"
$root = Resolve-Path "$PSScriptRoot\..\.."
Set-Location $root

# MSIX versions have four parts; the workspace version gives the first three.
if (-not $Version) {
    $m = Select-String -Path "Cargo.toml" -Pattern '^version = "(\d+)\.(\d+)\.(\d+)"' | Select-Object -First 1
    $Version = "$($m.Matches[0].Groups[1].Value).$($m.Matches[0].Groups[2].Value).$($m.Matches[0].Groups[3].Value).0"
}

if (-not $NoBuild -and -not $Bundle) {
    # Two jobs at a time: more runs this machine out of memory on the large CorelDRAW reader.
    cargo build --release -j 2 -p curvexa
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}

function Find-SdkTool([string]$name) {
    $kits = "${env:ProgramFiles(x86)}\Windows Kits\10\bin"
    if (Test-Path $kits) {
        $hit = Get-ChildItem $kits -Recurse -Filter $name -ErrorAction SilentlyContinue | Where-Object { $_.FullName -match '\\x64\\' } | Sort-Object FullName -Descending | Select-Object -First 1
        if ($hit) { return $hit.FullName }
    }
    $tools = Join-Path $root "packaging\.tools"
    $hit = Get-ChildItem $tools -Recurse -Filter $name -ErrorAction SilentlyContinue | Where-Object { $_.FullName -match '\\x64\\' } | Select-Object -First 1
    if ($hit) { return $hit.FullName }
    New-Item -ItemType Directory -Force $tools | Out-Null
    $pkg = Join-Path $tools "buildtools.zip"
    Write-Host "Fetching the Windows SDK build tools from NuGet..."
    # curl.exe comes with Windows 10 and later, and follows NuGet's redirect to its download server.
    & curl.exe -sSL -o $pkg "https://www.nuget.org/api/v2/package/Microsoft.Windows.SDK.BuildTools"
    if ($LASTEXITCODE -ne 0) { throw "could not download the Windows SDK build tools" }
    Expand-Archive $pkg (Join-Path $tools "buildtools") -Force
    Remove-Item $pkg
    $hit = Get-ChildItem $tools -Recurse -Filter $name | Where-Object { $_.FullName -match '\\x64\\' } | Select-Object -First 1
    if (-not $hit) { throw "$name not found in the SDK build tools" }
    return $hit.FullName
}

$out = Join-Path $root "target\msix"
$makeappx = Find-SdkTool "makeappx.exe"
$layout = Join-Path $out "layout"
if (Test-Path $layout) { Remove-Item -Recurse -Force $layout }
if ($Bundle) {
    New-Item -ItemType Directory -Force $layout | Out-Null
    foreach ($a in "x64", "arm64") { Copy-Item (Join-Path $out "Curvexa_$($Version)_$a.msix") $layout }
    $msix = Join-Path $out "Curvexa_$Version.msixbundle"
    & $makeappx bundle /d $layout /p $msix /bv $Version /o
    if ($LASTEXITCODE -ne 0) { throw "makeappx failed" }
} else {
New-Item -ItemType Directory -Force "$layout\Assets" | Out-Null
Copy-Item "target\release\curvexa.exe" $layout
Copy-Item "packaging\msix\Assets\*" "$layout\Assets"
$manifest = Get-Content "packaging\msix\AppxManifest.xml" -Raw
$manifest = $manifest.Replace('$IdentityName$', $IdentityName).Replace('$Publisher$', $Publisher).Replace('$PublisherDisplayName$', $PublisherDisplayName).Replace('$Version$', $Version).Replace('$Arch$', $Arch)
[IO.File]::WriteAllText("$layout\AppxManifest.xml", $manifest, (New-Object Text.UTF8Encoding $false))

$msix = Join-Path $out "Curvexa_$($Version)_$Arch.msix"
& $makeappx pack /d $layout /p $msix /o
if ($LASTEXITCODE -ne 0) { throw "makeappx failed" }
}

if ($Sign) {
    # A self-signed certificate whose subject is the manifest's Publisher (sideloading only;
    # the Store signs packages itself). Install the .cer into Trusted People once.
    $cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object { $_.Subject -eq $Publisher } | Select-Object -First 1
    if (-not $cert) {
        $cert = New-SelfSignedCertificate -Type Custom -Subject $Publisher -KeyUsage DigitalSignature -FriendlyName "Curvexa sideload" -CertStoreLocation Cert:\CurrentUser\My -TextExtension @("2.5.29.37={text}1.3.6.1.5.5.7.3.3", "2.5.29.19={text}")
    }
    Export-Certificate -Cert $cert -FilePath (Join-Path $out "Curvexa.cer") | Out-Null
    $signtool = Find-SdkTool "signtool.exe"
    & $signtool sign /fd SHA256 /sha1 $cert.Thumbprint /s My $msix
    if ($LASTEXITCODE -ne 0) { throw "signtool failed" }
}
Write-Host "Built $msix"
