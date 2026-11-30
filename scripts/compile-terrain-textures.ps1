[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [ValidateNotNullOrEmpty()]
    [string]$SourceRoot,

    [string]$Config = "data/blocks.json",

    [string]$AssetRoot = "assets"
)

$ErrorActionPreference = "Stop"
$ProjectRoot = Split-Path -Parent $PSScriptRoot
Push-Location $ProjectRoot
try {
    $Arguments = @(
        "run",
        "--locked",
        "--profile", "ci",
        "-j", "1",
        "--bin", "compile_terrain_textures",
        "--",
        "--source-root", $SourceRoot,
        "--config", $Config,
        "--asset-root", $AssetRoot
    )
    & cargo @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "Texture compilation failed with exit code $LASTEXITCODE."
    }
}
finally {
    Pop-Location
}
