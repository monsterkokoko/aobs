# aobs installer: irm https://raw.githubusercontent.com/monsterkokoko/aobs/main/install.ps1 | iex
# Puts the latest release in %LOCALAPPDATA%\Programs\aobs, adds a Start menu
# shortcut and starts it. Run again to update.

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$url = 'https://github.com/monsterkokoko/aobs/releases/latest/download/aobs.exe'
$dir = Join-Path $env:LOCALAPPDATA 'Programs\aobs'
$exe = Join-Path $dir 'aobs.exe'

Write-Host 'aobs: downloading the latest release...'
New-Item -ItemType Directory -Force $dir | Out-Null
$tmp = "$exe.download"
Invoke-WebRequest -UseBasicParsing $url -OutFile $tmp

# An update: the running copy holds the file.
Get-Process aobs -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } | Stop-Process -Force
Start-Sleep -Milliseconds 300
Move-Item -Force $tmp $exe

$lnk = Join-Path ([Environment]::GetFolderPath('Programs')) 'aobs.lnk'
$sh = (New-Object -ComObject WScript.Shell).CreateShortcut($lnk)
$sh.TargetPath = $exe
$sh.WorkingDirectory = $dir
$sh.Save()

Start-Process $exe
Write-Host "aobs: installed to $dir and started. Look for the eye in the tray."
