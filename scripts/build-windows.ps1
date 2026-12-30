# Builds Onair on Windows 10 or 11 (64-bit). Run it from anywhere:
#   powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
Set-Location "$PSScriptRoot\.."
$ver = "1.28.9"
# checksum of that version: a new version needs a new one (the .sha256sum next to the download)
$sum = "ce4008705e8c6fe92803535b82fb3d6551e183f438e6ef26682ac4d0aca61076"
$innoVer = "6.7.3"
$innoSum = "9c73c3bae7ed48d44112a0f48e66742c00090bdb5bef71d9d3c056c66e97b732"
$gst = "C:\gstreamer\1.0\msvc_x86_64"

function Run($what) { & $what @args; if ($LASTEXITCODE) { throw "$what failed" } }

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
  throw "First install Rust from https://rustup.rs (say yes to the Visual Studio C++ build tools), then open a new terminal."
}

if (-not (Test-Path "$gst\lib\pkgconfig\gstreamer-1.0.pc")) {
  $exe = Join-Path ([IO.Path]::GetTempPath()) "gstreamer-$ver.exe"
  Write-Host "Downloading GStreamer (540 MB)"
  Run curl.exe -fL -o $exe "https://gstreamer.freedesktop.org/data/pkg/windows/$ver/msvc/gstreamer-1.0-msvc-x86_64-$ver.exe"
  if ((Get-FileHash $exe -Algorithm SHA256).Hash -ne $sum) { throw "bad download: $exe" }
  Write-Host "Installing it: Windows asks for permission"
  Start-Process $exe -Verb RunAs -Wait -ArgumentList "/VERYSILENT /NORESTART /ALLUSERS /TYPE=devel /DIR=$gst"
  if (-not (Test-Path "$gst\lib\pkgconfig\gstreamer-1.0.pc")) { throw "GStreamer did not install in $gst" }
  Remove-Item $exe
}

$env:PATH = "$gst\bin;$env:PATH"
$env:PKG_CONFIG_PATH = "$gst\lib\pkgconfig"
Run cargo build --release

# everything the app needs in one folder: it runs on a PC without GStreamer too
if (Test-Path Onair) { Remove-Item Onair -Recurse -Force }
New-Item -ItemType Directory Onair | Out-Null
Copy-Item target\release\onair.exe, "$gst\bin\*.dll" Onair
Copy-Item "$gst\lib\gstreamer-1.0" Onair\gstreamer-1.0 -Recurse -Filter *.dll
# the Fraunhofer AAC encoder may not be given away together with GPL parts like x264; the app does not use it
Get-ChildItem Onair -Recurse -Filter *fdk*aac*.dll | ForEach-Object { Write-Host "Left out: $($_.Name)"; Remove-Item $_.FullName }
Copy-Item LICENSE Onair\LICENSE.txt
Copy-Item ui\*-OFL.txt Onair
# the Visual C++ runtime: a fresh PC does not have it
Copy-Item "$env:SystemRoot\System32\vcruntime140.dll", "$env:SystemRoot\System32\vcruntime140_1.dll", "$env:SystemRoot\System32\msvcp140.dll" Onair
if (Test-Path "$gst\lib\gio\modules") { Copy-Item "$gst\lib\gio\modules" Onair\gio-modules -Recurse }
Write-Host "Done: $PWD\Onair\onair.exe (keep the folder together)"

# the same folder as one file that installs it
$iscc = "${env:ProgramFiles(x86)}", $env:ProgramFiles, "$env:LOCALAPPDATA\Programs" |
  ForEach-Object { "$_\Inno Setup 6\ISCC.exe" } | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) {
  $exe = Join-Path ([IO.Path]::GetTempPath()) "innosetup-$innoVer.exe"
  Write-Host "Downloading Inno Setup, which makes the installer"
  Run curl.exe -fL -o $exe "https://github.com/jrsoftware/issrc/releases/download/is-$($innoVer -replace '\.', '_')/innosetup-$innoVer.exe"
  if ((Get-FileHash $exe -Algorithm SHA256).Hash -ne $innoSum) { throw "bad download: $exe" }
  Start-Process $exe -Wait -ArgumentList "/VERYSILENT /NORESTART /CURRENTUSER"
  $iscc = "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
  if (-not (Test-Path $iscc)) { throw "Inno Setup did not install in $iscc" }
  Remove-Item $exe
}
$appVer = [regex]::Match((Get-Content Cargo.toml -Raw), '(?m)^version = "([^"]+)"').Groups[1].Value
Run $iscc /Qp "/DVersion=$appVer" scripts\installer.iss
Write-Host "Done: $PWD\Onair-setup.exe (this one file is all other people need)"

# last, so a failing test still leaves you an app to try
Run cargo test --release
