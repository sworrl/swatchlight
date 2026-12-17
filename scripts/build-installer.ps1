param(
    [string]$Iscc = "",
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    if (-not $SkipBuild) {
        cargo build --release --locked
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
    }
    New-Item -ItemType Directory -Force -Path "dist" | Out-Null
    if (-not $SkipBuild) {
        Copy-Item "target\release\swatchlight.exe" "dist\Swatchlight.exe" -Force
    }
    if (-not (Test-Path "dist\Swatchlight.exe")) {
        throw "dist\Swatchlight.exe is missing. Run without -SkipBuild first, then sign it before building the installer."
    }
    if (-not $Iscc) {
        $candidates = @(
            "${env:LOCALAPPDATA}\Programs\Inno Setup 6\ISCC.exe",
            "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
            "${env:ProgramFiles}\Inno Setup 6\ISCC.exe"
        )
        $Iscc = $candidates | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
    }
    if (-not $Iscc) { throw "Inno Setup 6 was not found. Install it with: winget install JRSoftware.InnoSetup" }
    & $Iscc (Join-Path $root "installer\swatchlight.iss")
    if ($LASTEXITCODE -ne 0) { throw "ISCC failed with exit code $LASTEXITCODE" }
    "Installer written to dist\Swatchlight-Setup.exe"
}
finally {
    Pop-Location
}
