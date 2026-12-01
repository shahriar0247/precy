$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")
cargo build --locked --release
if ($LASTEXITCODE) { throw "Engine build failed" }
npm ci --prefix desktop
if ($LASTEXITCODE) { throw "Frontend dependency installation failed" }
npm run build --prefix desktop
if ($LASTEXITCODE) { throw "Frontend build failed" }
cargo build --locked --release --manifest-path desktop/src-tauri/Cargo.toml
if ($LASTEXITCODE) { throw "Desktop build failed" }
$install = Join-Path $env:LOCALAPPDATA "Programs\Precy"
New-Item -ItemType Directory -Force -Path $install | Out-Null
Copy-Item target\release\precy.exe (Join-Path $install "precy-engine.exe") -Force
Copy-Item desktop\src-tauri\target\release\precy-desktop.exe (Join-Path $install "Precy.exe") -Force
$shell = New-Object -ComObject WScript.Shell
$shortcut = $shell.CreateShortcut((Join-Path ([Environment]::GetFolderPath("Programs")) "Precy.lnk"))
$shortcut.TargetPath = Join-Path $install "Precy.exe"
$shortcut.WorkingDirectory = $install
$shortcut.IconLocation = $shortcut.TargetPath
$shortcut.Save()
Write-Output "Installed Precy in $install"
