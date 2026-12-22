param(
    [string]$Workspace = (Get-Location).Path,
    [switch]$SkipBuild,
    [switch]$NoLaunch
)
$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
$installDir = Join-Path $env:LOCALAPPDATA 'Programs\oh-my-opencode'
$cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
$winlibs = Join-Path $env:USERPROFILE 'winlibs\mingw64\bin'
$mingw = Join-Path $env:USERPROFILE '.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained'
if (Test-Path $winlibs) { $env:Path = "$winlibs;$env:Path" }
if (Test-Path $mingw) { $env:Path = "$mingw;$env:Path" }
if (Test-Path $cargoBin) { $env:Path = "$cargoBin;$env:Path" }

if (-not $SkipBuild) {
    Write-Host 'Building Oh My OpenCode (release)...'
    Push-Location $repoRoot
    & cargo build --release -p omo-cli -p omo-desktop
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }
    Pop-Location
}

New-Item -ItemType Directory -Force -Path $installDir | Out-Null
foreach ($exe in @('omo-code.exe', 'omo-desktop.exe')) {
    $src = Join-Path $repoRoot "target\release\$exe"
    if (-not (Test-Path $src)) { throw "missing build artifact $src" }
    Copy-Item $src $installDir -Force
}
foreach ($dir in @('plugins', 'skills')) {
    $dst = Join-Path $installDir $dir
    if (Test-Path $dst) { Remove-Item $dst -Recurse -Force }
    Copy-Item (Join-Path $repoRoot $dir) $dst -Recurse -Force
}

$skillRoot = Join-Path $env:USERPROFILE '.omo\code\skills'
New-Item -ItemType Directory -Force -Path $skillRoot | Out-Null
Copy-Item (Join-Path $repoRoot 'skills\*') $skillRoot -Recurse -Force

$binDir = Join-Path $env:USERPROFILE '.local\bin'
New-Item -ItemType Directory -Force -Path $binDir | Out-Null
Copy-Item (Join-Path $installDir 'omo-code.exe') (Join-Path $binDir 'omo-code.exe') -Force
$binPlugins = Join-Path $binDir 'plugins'
if (Test-Path $binPlugins) { Remove-Item $binPlugins -Recurse -Force }
Copy-Item (Join-Path $repoRoot 'plugins') $binPlugins -Recurse -Force
Write-Host "Synced plugins to $binPlugins (set OMO_PLUGINS_DIR to override the plugin directory)."

$codeHome = Join-Path $env:USERPROFILE '.omo\code'
New-Item -ItemType Directory -Force -Path $codeHome | Out-Null
$authPath = Join-Path $env:USERPROFILE '.omo\agent\auth.json'
$settings = [ordered]@{
    schema = 1
    app = 'Oh My OpenCode'
    version = '5.0.0'
    model_id = 'openrouter/deepseek/deepseek-v4.1-flash-1214:tee'
    model_display = 'DeepSeek: V4.1 Flash 1214 {TEE}'
    only_model = $true
    cwd = $Workspace
    installed_at = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    credential_source = $(if (Test-Path $authPath) { $authPath } else { 'OPENROUTER_API_KEY' })
} | ConvertTo-Json -Depth 5
Set-Content -Path (Join-Path $codeHome 'settings.json') -Value $settings -Encoding UTF8

$ws = New-Object -ComObject WScript.Shell
$shortcuts = @(
    (Join-Path ([Environment]::GetFolderPath('Desktop')) 'Oh My OpenCode.lnk'),
    (Join-Path ([Environment]::GetFolderPath('Programs')) 'Oh My OpenCode.lnk')
)
foreach ($lnkPath in $shortcuts) {
    $lnk = $ws.CreateShortcut($lnkPath)
    $lnk.TargetPath = Join-Path $installDir 'omo-desktop.exe'
    $lnk.Arguments = '--cwd "' + $Workspace + '"'
    $lnk.WorkingDirectory = $Workspace
    $lnk.Description = 'Oh My OpenCode (Rust) - DeepSeek: V4.1 Flash 1214 {TEE}'
    $lnk.IconLocation = (Join-Path $installDir 'omo-desktop.exe') + ',0'
    $lnk.Save()
}

Write-Host 'Verifying installed model catalog...'
& (Join-Path $installDir 'omo-code.exe') --list-models
if ($LASTEXITCODE -ne 0) { throw 'installed omo-code --list-models failed' }

Write-Host "Installed to $installDir"
Write-Host "Shortcuts: $($shortcuts -join ', ')"
if (-not $NoLaunch) {
    $argLine = '--cwd "' + $Workspace + '"'
    Start-Process -FilePath (Join-Path $installDir 'omo-desktop.exe') -ArgumentList $argLine -WorkingDirectory $Workspace
    Write-Host 'Launched Oh My OpenCode Desktop.'
}
