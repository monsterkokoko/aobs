# aobs installer: irm https://raw.githubusercontent.com/monsterkokoko/aobs/main/install.ps1 | iex
# Puts the latest release in %LOCALAPPDATA%\Programs\aobs, adds a Start menu
# shortcut and starts it. Run again to update.
#
# The first install asks for the interface language (English, Ukrainian,
# Russian; Windows' own is preselected). An update keeps the one chosen.
# To choose without the question:
#   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/monsterkokoko/aobs/main/install.ps1))) -Lang en
# or set $env:AOBS_LANG = 'en' | 'uk' | 'ru' before running it.
param([string]$Lang = $env:AOBS_LANG)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$url = 'https://github.com/monsterkokoko/aobs/releases/latest/download/aobs.exe'
$dir = Join-Path $env:LOCALAPPDATA 'Programs\aobs'
$exe = Join-Path $dir 'aobs.exe'
$cfg = Join-Path $env:APPDATA 'aobs\config.json'

# Cyrillic is written as \u escapes, so the script reads the same whatever
# encoding PowerShell opens it with.
function T([string]$s) { [regex]::Unescape($s) }

$text = @{
    en = @{
        get  = 'aobs: downloading the latest release...'
        done = 'aobs: installed to {0} and started. Look for the eye in the tray.'
    }
    uk = @{
        get  = T 'aobs: \u0437\u0430\u0432\u0430\u043d\u0442\u0430\u0436\u0443\u044e \u043e\u0441\u0442\u0430\u043d\u043d\u044e \u0432\u0435\u0440\u0441\u0456\u044e...'
        done = T 'aobs: \u0432\u0441\u0442\u0430\u043d\u043e\u0432\u043b\u0435\u043d\u043e \u0432 {0} \u0456 \u0437\u0430\u043f\u0443\u0449\u0435\u043d\u043e. \u0428\u0443\u043a\u0430\u0439 \u043e\u043a\u043e \u0432 \u0442\u0440\u0435\u0457.'
    }
    ru = @{
        get  = T 'aobs: \u0441\u043a\u0430\u0447\u0438\u0432\u0430\u044e \u043f\u043e\u0441\u043b\u0435\u0434\u043d\u044e\u044e \u0432\u0435\u0440\u0441\u0438\u044e...'
        done = T 'aobs: \u0443\u0441\u0442\u0430\u043d\u043e\u0432\u043b\u0435\u043d \u0432 {0} \u0438 \u0437\u0430\u043f\u0443\u0449\u0435\u043d. \u0418\u0449\u0438 \u0433\u043b\u0430\u0437 \u0432 \u0442\u0440\u0435\u0435.'
    }
}

function Norm([string]$code) {
    switch -Regex ("$code".Trim().ToLower()) {
        '^en' { return 'en' }
        '^(uk|ua)' { return 'uk' }
        '^ru' { return 'ru' }
    }
    return $null
}

# The language already chosen (an update), if any.
$chosen = $null
if (Test-Path $cfg) {
    try { $chosen = Norm (Get-Content -Raw -Encoding UTF8 $cfg | ConvertFrom-Json).lang } catch {}
}
$asked = Norm $Lang
if ($asked) {
    $chosen = $asked
} elseif (-not $chosen) {
    # Windows' display language, as aobs itself would pick it.
    $sys = (Get-UICulture).TwoLetterISOLanguageName
    $default = if ($sys -eq 'uk') { 'uk' } elseif ($sys -in 'ru', 'be', 'kk', 'ky', 'uz', 'tg', 'tk', 'az', 'ka', 'hy') { 'ru' } else { 'en' }
    $chosen = $default
    $interactive = [Environment]::UserInteractive -and -not [Console]::IsInputRedirected
    if ($interactive) {
        $codes = 'en', 'uk', 'ru'
        $names = 'English', (T '\u0423\u043a\u0440\u0430\u0457\u043d\u0441\u044c\u043a\u0430'), (T '\u0420\u0443\u0441\u0441\u043a\u0438\u0439')
        Write-Host ''
        Write-Host ('aobs: ' + (T 'language / \u043c\u043e\u0432\u0430 / \u044f\u0437\u044b\u043a'))
        for ($i = 0; $i -lt 3; $i++) {
            $mark = if ($codes[$i] -eq $default) { ' *' } else { '' }
            Write-Host ('  {0}) {1}{2}' -f ($i + 1), $names[$i], $mark)
        }
        $pick = Read-Host ('1/2/3 [Enter = {0}]' -f $names[$codes.IndexOf($default)])
        if ($pick -match '^\s*([123])\s*$') { $chosen = $codes[[int]$Matches[1] - 1] }
    }
}
$t = $text[$chosen]

Write-Host $t.get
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

# Into aobs' settings before it starts (it also switches in Settings later).
# A release older than the languages doesn't know the flag and would just
# start: don't wait for it then.
$p = Start-Process -PassThru -WindowStyle Hidden $exe -ArgumentList '--set-lang', $chosen
if (-not $p.WaitForExit(5000)) { $p | Stop-Process -Force; Start-Sleep -Milliseconds 300 }

Start-Process $exe
Write-Host ($t.done -f $dir)
