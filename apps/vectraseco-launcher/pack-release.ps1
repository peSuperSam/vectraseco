# Builds the release assets under target\release-pack:
#   vectraseco-windows.zip        update package the launcher installs
#   vectraseco-zen3.zip        the same for AMD Zen 3 and newer, with -Zen3
#   checksums.sha256[.sig]     manifest, signed when -KeyFile is given
#   VectraSeco-Setup.exe          per-user installer, when makensis is found
#
#   pwsh -File apps/vectraseco-launcher/pack-release.ps1 -RuntimeDir <VectraSeco folder> (-KeyFile <key> | -AllowUnsigned)
#
# -RuntimeDir gives the third-party DLLs, which are not in git: bin\D3D12, bin\fsr
# and the VC++ runtime. bin\dlss goes in only with -IncludeDlss: check NVIDIA's
# redistribution terms first.

[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$RuntimeDir,
    [string]$KeyFile,
    # Without -KeyFile the launchers refuse the update package: ask for that on purpose.
    [switch]$AllowUnsigned,
    [switch]$IncludeDlss,
    # Also builds vectraseco-zen3.zip. The installer always has the generic build.
    [switch]$Zen3,
    # For a build that stays on this PC, such as znver3. Leave empty for a release.
    [string]$TargetCpu,
    # What the compiler learned from a lap (.profdata, docs/architecture/overview.md), for vectraseco.exe.
    [string]$PgoProfile,
    # Where the assets go, under target\.
    [string]$OutName = "release-pack"
)

$ErrorActionPreference = "Stop"

function Invoke-Checked([scriptblock]$Command) {
    & $Command
    if ($LASTEXITCODE -ne 0) { throw "failed ($LASTEXITCODE): $Command" }
}

$repo = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$out = Join-Path $repo "target\$OutName"
$version = [regex]::Match((Get-Content -Raw (Join-Path $repo "Cargo.toml")), '(?m)^version = "([^"]+)"').Groups[1].Value
if (-not $version) { throw "no version in Cargo.toml" }

# Everything the package needs, before the long build.
if ($Zen3 -and $TargetCpu) { throw "-Zen3 is for a release, -TargetCpu for a local build: give one" }
if (-not $KeyFile -and -not $AllowUnsigned) { throw "no -KeyFile: give one, or -AllowUnsigned for a local build" }
if ($KeyFile -and -not (Test-Path -LiteralPath $KeyFile)) { throw "key file not found: $KeyFile" }
if ($PgoProfile) {
    if (-not (Test-Path -LiteralPath $PgoProfile)) { throw "profile not found: $PgoProfile" }
    $PgoProfile = (Resolve-Path -LiteralPath $PgoProfile).Path
    if ($PgoProfile -match "\s") { throw "RUSTFLAGS cannot hold a path with spaces: $PgoProfile" }
}
$needed = @("bin\D3D12", "bin\fsr", "bin\msvcp140.dll", "bin\vcruntime140.dll", "bin\vcruntime140_1.dll")
if ($IncludeDlss) { $needed += "bin\dlss" }
$missing = @($needed | ForEach-Object { Join-Path $RuntimeDir $_ }) +
    @("LICENSE", "NOTICE.md" | ForEach-Object { Join-Path $repo $_ }) |
    Where-Object { -not (Test-Path -LiteralPath $_) }
if ($missing) { throw "missing: $($missing -join ', ')" }

# A release never sets -TargetCpu: znver3 code does not run on CPUs without Zen 3.
# The game's program is built for x86-64-v3 (AVX2, FMA, BMI): the game's own code
# uses these everywhere, so no processor that runs it is left out. The launcher is
# built for any x86-64, so that it can say so (`processor_runs_game`).
# Each set of flags has its own folder, so no build evicts another.
$learned = if ($PgoProfile) { " -C profile-use=$PgoProfile" } else { "" }
$gameCpu = if ($TargetCpu) { $TargetCpu } else { "x86-64-v3" }
$savedFlags = $env:RUSTFLAGS
$savedBuild = $env:VSECO_BUILD
$env:RUSTFLAGS = if ($TargetCpu) { "-C target-cpu=$TargetCpu" } else { $null }
# The name in the log's first line; without it the launcher calls the game's program a development build.
if (-not $TargetCpu) { $env:VSECO_BUILD = "v$version" }
Push-Location $repo
try {
    Invoke-Checked { npm --prefix apps/vectraseco-launcher/ui run build }
    Invoke-Checked { cargo build --profile local -p vectraseco-launcher }
    $env:RUSTFLAGS = "-C target-cpu=$gameCpu$learned"
    Invoke-Checked { cargo build --profile local --target-dir target\game -p vectraseco }
    if ($Zen3) {
        $env:RUSTFLAGS = "-C target-cpu=znver3$learned"
        $env:VSECO_BUILD = "v$version-zen3"
        Invoke-Checked { cargo build --profile local --target-dir target\zen3 -p vectraseco -p vectraseco-launcher }
    }
} finally {
    $env:RUSTFLAGS = $savedFlags
    $env:VSECO_BUILD = $savedBuild
    Pop-Location
}

if (Test-Path -LiteralPath $out) { Remove-Item -LiteralPath $out -Recurse -Force }
$update = Join-Path $out "update"
New-Item -ItemType Directory -Force -Path (Join-Path $update "bin") | Out-Null
Copy-Item (Join-Path $repo "target\local\vectraseco-launcher.exe") $update
Copy-Item (Join-Path $repo "target\game\local\vectraseco.exe") (Join-Path $update "bin")
Copy-Item (Join-Path $repo "target\shader-replace") (Join-Path $update "bin\shader-replace") -Recurse
foreach ($name in "LICENSE", "NOTICE.md") { Copy-Item (Join-Path $repo $name) $update }

$zipName = "vectraseco-windows.zip"
$zip = Join-Path $out $zipName
Compress-Archive -Path (Join-Path $update "*") -DestinationPath $zip -CompressionLevel Optimal

$zips = @($zipName)
if ($Zen3) {
    # No "windows" in the name: launchers install the first zip that has it.
    $zenName = "vectraseco-zen3.zip"
    $zen = Join-Path $out "zen3"
    Copy-Item -LiteralPath $update -Destination $zen -Recurse
    Copy-Item (Join-Path $repo "target\zen3\local\vectraseco-launcher.exe") $zen
    Copy-Item (Join-Path $repo "target\zen3\local\vectraseco.exe") (Join-Path $zen "bin")
    Compress-Archive -Path (Join-Path $zen "*") -DestinationPath (Join-Path $out $zenName) -CompressionLevel Optimal
    $zips += $zenName
}

$manifest = Join-Path $out "checksums.sha256"
$lines = @("version v$version") + @($zips | ForEach-Object {
    "$((Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $out $_)).Hash.ToLowerInvariant())  $_"
})
[IO.File]::WriteAllText($manifest, ($lines -join "`n") + "`n")
if ($KeyFile) {
    $key = (Resolve-Path -LiteralPath $KeyFile).Path
    Push-Location $repo
    try { Invoke-Checked { cargo run -q -p vectraseco-launcher --example sign_release -- sign $key $manifest } }
    finally { Pop-Location }
} else {
    Write-Warning "no -KeyFile: the manifest is not signed, so launchers will refuse this release"
}

# The installer is the update package plus the third-party DLLs.
$setup = Join-Path $out "setup"
Copy-Item -LiteralPath $update -Destination $setup -Recurse
$bin = Join-Path $RuntimeDir "bin"
$folders = @("D3D12", "fsr")
if ($IncludeDlss) { $folders += "dlss" }
foreach ($folder in $folders) {
    Copy-Item -LiteralPath (Join-Path $bin $folder) -Destination (Join-Path $setup "bin\$folder") -Recurse
}
foreach ($dll in "msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll") {
    Copy-Item -LiteralPath (Join-Path $bin $dll) -Destination (Join-Path $setup "bin")
}
# The launcher sits at the root and needs these beside it.
foreach ($dll in "vcruntime140.dll", "vcruntime140_1.dll") {
    Copy-Item -LiteralPath (Join-Path $bin $dll) -Destination $setup
}

$makensis = (Get-Command makensis -ErrorAction SilentlyContinue).Source
if (-not $makensis) {
    # The NSIS installer does not add itself to PATH.
    $makensis = "${env:ProgramFiles(x86)}\NSIS\makensis.exe"
    if (-not (Test-Path -LiteralPath $makensis)) { $makensis = $null }
}
if ($makensis) {
    Invoke-Checked {
        & $makensis /INPUTCHARSET UTF8 "/DSTAGE=$setup" "/DVERSION=$version" "/DOUTFILE=$(Join-Path $out 'VectraSeco-Setup.exe')" (Join-Path $PSScriptRoot "installer.nsi")
    }
} else {
    Write-Warning "makensis not found: no installer. The staged tree is in $setup"
}

Get-ChildItem -LiteralPath $out -File | Format-Table Name, Length
