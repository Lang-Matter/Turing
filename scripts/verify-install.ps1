$ErrorActionPreference = 'Stop'
$installDir = Join-Path $env:LOCALAPPDATA 'Programs\oh-my-opencode'
$code = Join-Path $installDir 'omo-code.exe'
$desktop = Join-Path $installDir 'omo-desktop.exe'
foreach ($f in @($code, $desktop)) {
    if (-not (Test-Path $f)) { throw "missing $f" }
    Write-Host "PASS installed: $f"
}
$models = & $code --list-models
$models | ForEach-Object { Write-Host "MODEL: $_" }
if (-not (($models -join " ") -match 'DeepSeek: V4.1 Flash 1214 \{TEE\}')) { throw 'expected DeepSeek model not listed' }
$modelLines = @($models | Where-Object { $_ -match '^\s+\S' -and $_ -match '\[' })
if ($modelLines.Count -ne 1) { throw "expected exactly 1 model, found $($modelLines.Count)" }
Write-Host 'PASS single model exposed: DeepSeek: V4.1 Flash 1214 {TEE}'
$doctor = & $code --doctor
$doctor | ForEach-Object { Write-Host $_ }
if (-not (($doctor -join " ") -match 'PASS openrouter key')) { throw 'openrouter key not resolved' }
if (-not (($doctor -join " ") -match 'PASS model lock')) { throw 'model lock check failed' }
$selftest = & $code --selftest
$selftest | Select-Object -Last 3 | ForEach-Object { Write-Host $_ }
if ($LASTEXITCODE -ne 0) { throw 'selftest failed' }
Write-Host 'PASS install verification complete'
