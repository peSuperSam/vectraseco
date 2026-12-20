# Copy the local launcher (and optionally vectraseco.exe) over the desktop VectraSeco folder.
# Never writes versioned names. Fails if vectraseco-launcher.exe is running.
#
#   pwsh -File apps/vectraseco-launcher/deploy-desktop.ps1
#   pwsh -File apps/vectraseco-launcher/deploy-desktop.ps1 -Runtime

[CmdletBinding()]
param(
    [switch]$Runtime
)

$ErrorActionPreference = "Stop"

$repo = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$launcherSrc = Join-Path $repo "target\local\vectraseco-launcher.exe"
$runtimeSrc = Join-Path $repo "target\local\vectraseco.exe"

$candidates = @(
    (Join-Path $env:USERPROFILE "OneDrive\Área de Trabalho\VectraSeco"),
    (Join-Path $env:USERPROFILE "OneDrive\Desktop\VectraSeco"),
    (Join-Path $env:USERPROFILE "Desktop\VectraSeco"),
    (Join-Path $env:USERPROFILE "OneDrive\Área de Trabalho\OlyPort"),
    (Join-Path $env:USERPROFILE "OneDrive\Desktop\OlyPort"),
    (Join-Path $env:USERPROFILE "Desktop\OlyPort")
)
$root = $candidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if (-not $root) {
    throw "Desktop VectraSeco folder not found. Looked in: $($candidates -join '; ')"
}

if (Get-Process -Name "vectraseco-launcher" -ErrorAction SilentlyContinue) {
    throw "vectraseco-launcher.exe is running in $root — close it, then run this script again. Do not copy to a second filename."
}

if (-not (Test-Path -LiteralPath $launcherSrc)) {
    throw "Missing $launcherSrc — build first: RUSTFLAGS='-C target-cpu=znver3' cargo build --profile local -p vectraseco-launcher"
}

$destLauncher = Join-Path $root "vectraseco-launcher.exe"
Copy-Item -LiteralPath $launcherSrc -Destination $destLauncher -Force
Write-Host "launcher -> $destLauncher"

if ($Runtime) {
    if (Get-Process -Name "vectraseco" -ErrorAction SilentlyContinue) {
        throw "vectraseco.exe is running — close the game first."
    }
    if (-not (Test-Path -LiteralPath $runtimeSrc)) {
        throw "Missing $runtimeSrc — build first: RUSTFLAGS='-C target-cpu=znver3' cargo build --profile local -p vectraseco"
    }
    $bin = Join-Path $root "bin"
    New-Item -ItemType Directory -Force -Path $bin | Out-Null
    $destRuntime = Join-Path $bin "vectraseco.exe"
    Copy-Item -LiteralPath $runtimeSrc -Destination $destRuntime -Force
    Write-Host "runtime  -> $destRuntime"
}
