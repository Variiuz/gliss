$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    Write-Host "Building gliss.exe (release)..." -ForegroundColor Cyan
    cargo build --release -p gliss
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Host "Building gliss-setup.exe (release)..." -ForegroundColor Cyan
    cargo build --release -p gliss-setup
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    New-Item -ItemType Directory -Force -Path "$PSScriptRoot\dist" | Out-Null
    Copy-Item -Force "$PSScriptRoot\target\release\gliss.exe" "$PSScriptRoot\dist\gliss.exe"
    Copy-Item -Force "$PSScriptRoot\target\release\gliss-setup.exe" "$PSScriptRoot\dist\gliss-setup.exe"

    Write-Host "`nBuild complete:" -ForegroundColor Green
    Get-Item "$PSScriptRoot\dist\gliss.exe", "$PSScriptRoot\dist\gliss-setup.exe" | ForEach-Object {
        $kb = [math]::Round($_.Length / 1KB, 1)
        Write-Host ("  {0,-18} {1,8} KB  ({2})" -f $_.Name, $kb, $_.FullName)
    }
}
finally {
    Pop-Location
}
