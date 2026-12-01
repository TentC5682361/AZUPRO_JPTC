$ErrorActionPreference = "Stop"

Write-Host "此為預覽版，無法實際操作。" -ForegroundColor Yellow
$confirmation = Read-Host "輸入 Y 確認編譯，直接按 Enter 取消"
if ($confirmation -ne "Y") {
    Write-Host "已取消編譯。"
    return
}

Push-Location $PSScriptRoot
try {
    function Check-Exit([string]$Step) {
        if ($LASTEXITCODE -ne 0) { throw "$Step failed ($LASTEXITCODE)" }
    }
    npm.cmd ci --no-audit --no-fund
    Check-Exit "Frontend dependencies"
    npm.cmd run tauri -- build --no-bundle
    Check-Exit "Tauri build"
    New-Item -ItemType Directory -Force release | Out-Null
    $metadata = cargo metadata --manifest-path src-tauri/Cargo.toml --format-version 1 --no-deps
    Check-Exit "Cargo metadata"
    $binary = Join-Path (($metadata | ConvertFrom-Json).target_directory) "release/aptext-jptc.exe"
    Copy-Item -LiteralPath $binary -Destination release/APText-JPTC.exe -Force
    Compress-Archive -LiteralPath release/APText-JPTC.exe -DestinationPath release/APText-JPTC.zip -Force
    Get-Item release/APText-JPTC.exe, release/APText-JPTC.zip | Select-Object FullName, Length
} finally {
    Pop-Location
}
