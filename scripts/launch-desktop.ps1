param([string]$Workspace = (Get-Location).Path)
$installDir = Join-Path $env:LOCALAPPDATA 'Programs\oh-my-opencode'
$exe = Join-Path $installDir 'omo-desktop.exe'
if (-not (Test-Path $exe)) { throw "Oh My OpenCode Desktop is not installed at $exe. Run scripts/install-windows.ps1 first." }
$argLine = '--cwd "' + $Workspace + '"'
Start-Process -FilePath $exe -ArgumentList $argLine -WorkingDirectory $Workspace
