[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$SourceTextureRoot,
    [switch]$Force,
    [switch]$DryRun
)

$ErrorActionPreference = "Stop"

$ProjectRoot = Split-Path -Parent $PSScriptRoot
$DestinationRoot = Join-Path $ProjectRoot "assets\textures\block"
$ReportPath = Join-Path $DestinationRoot "source-texture-inventory.txt"
$SourceRoot = (Resolve-Path -LiteralPath $SourceTextureRoot).Path
if (-not (Test-Path -LiteralPath $SourceRoot -PathType Container)) {
    throw "SourceTextureRoot must be an existing directory: $SourceTextureRoot"
}

# Explicit project-owned source filenames. The caller supplies the directory containing these files.
$Allowlist = [System.Collections.Generic.List[object]]::new()
function Add-TextureSet(
    [string]$Block,
    [string]$Face,
    [string]$BaseName,
    [bool]$Install = $true
) {
    foreach ($Map in @("diffuse", "normal", "specular")) {
        $Suffix = switch ($Map) {
            "diffuse" { ".png" }
            "normal" { "_n.png" }
            "specular" { "_s.png" }
        }
        $FileName = "$BaseName$Suffix"
        $Allowlist.Add([pscustomobject]@{
            Block = $Block
            Face = $Face
            Map = $Map
            FileName = $FileName
            Install = $Install
        })
    }
}

# Face-specific materials. These names are explicit, not derived from a block ID.
Add-TextureSet "grass_block" "top" "grass_block_top"
Add-TextureSet "grass_block" "side" "grass_block_side"
# The current renderer has no alpha-overlay composition path; inventory but do not install.
Add-TextureSet "grass_block" "side_overlay" "grass_block_side_overlay" $false
Add-TextureSet "podzol" "top" "podzol_top"
Add-TextureSet "podzol" "side" "podzol_side"

# Single-texture materials. Dirt is intentionally excluded.
foreach ($Block in @(
    "coarse_dirt", "mycelium", "sand", "red_sand", "gravel", "clay", "mud",
    "cobblestone", "deepslate", "cobbled_deepslate", "granite", "diorite",
    "andesite", "tuff", "calcite", "obsidian", "bedrock"
)) {
    Add-TextureSet $Block "all" $Block
}

$Seen = @{}
foreach ($Spec in $Allowlist) {
    if ($Seen.ContainsKey($Spec.FileName)) {
        throw "Duplicate texture destination in allowlist: $($Spec.FileName)"
    }
    $Seen[$Spec.FileName] = $true
    if ([IO.Path]::GetFileName($Spec.FileName) -cne $Spec.FileName) {
        throw "Unsafe texture filename in allowlist: '$($Spec.FileName)'"
    }
}

$Inventory = [System.Collections.Generic.List[object]]::new()
$Plan = [System.Collections.Generic.List[object]]::new()
foreach ($Spec in $Allowlist) {
    $SourcePath = Join-Path $SourceRoot $Spec.FileName
    $DestinationPath = Join-Path $DestinationRoot $Spec.FileName
    $Status = "missing (renderer fallback)"

    if (Test-Path -LiteralPath $SourcePath -PathType Leaf) {
        $SourceItem = Get-Item -LiteralPath $SourcePath -Force
        if (($SourceItem.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
            throw "Source texture cannot be a reparse point: '$SourcePath'"
        }
        $ResolvedSource = (Resolve-Path -LiteralPath $SourcePath).Path
        $ResolvedRoot = [IO.Path]::GetFullPath($SourceRoot).TrimEnd('\') + '\'
        if (-not $ResolvedSource.StartsWith($ResolvedRoot, [StringComparison]::OrdinalIgnoreCase)) {
            throw "Resolved source texture escapes SourceTextureRoot: '$SourcePath'"
        }
        if ($SourceItem.Length -le 0) {
            throw "Source texture is empty: '$SourcePath'"
        }

        if (-not $Spec.Install) {
            $Status = "found (renderer overlay unsupported; not installed)"
        }
        else {
            $Status = "ready"
            if (Test-Path -LiteralPath $DestinationPath -PathType Leaf) {
                if ($Force) { $Status = "replace" } else { $Status = "kept existing" }
            }
            elseif (Test-Path -LiteralPath $DestinationPath) {
                throw "Texture destination exists but is not a file: '$DestinationPath'"
            }
            $Plan.Add([pscustomobject]@{
                Spec = $Spec
                Source = $ResolvedSource
                Destination = $DestinationPath
                Status = $Status
            })
        }
    }
    elseif (Test-Path -LiteralPath $DestinationPath -PathType Leaf) {
        $Status = "missing source (existing project map retained)"
    }

    $Inventory.Add([pscustomobject]@{
        Block = $Spec.Block
        Face = $Spec.Face
        Map = $Spec.Map
        File = $Spec.FileName
        Status = $Status
    })
}

$Inventory | Sort-Object Block,Face,Map | Format-Table -AutoSize -Wrap | Out-String -Width 220 | Write-Output
$SourceFound = @($Inventory | Where-Object { $_.Status -notlike "missing*" }).Count
$Missing = @($Inventory | Where-Object { $_.Status -like "missing*" }).Count
$Unsupported = @($Inventory | Where-Object { $_.Status -like "found (renderer*" }).Count
Write-Output ("Source directory: {0}" -f $SourceRoot)
Write-Output ("Inventory: {0} entries, {1} source files found, {2} installable entries, {3} missing source files, {4} unsupported overlays." -f
    $Inventory.Count, $SourceFound, $Plan.Count, $Missing, $Unsupported)

if ($DryRun) {
    Write-Output "Dry run: no source or destination files were modified."
    return
}

[System.IO.Directory]::CreateDirectory($DestinationRoot) | Out-Null
foreach ($Item in $Plan) {
    if ($Item.Status -eq "kept existing") {
        Write-Output "Kept existing: $($Item.Spec.FileName)"
        continue
    }

    $TemporaryPath = Join-Path $DestinationRoot (".import-" + [Guid]::NewGuid().ToString("N") + ".tmp")
    try {
        [IO.File]::Copy($Item.Source, $TemporaryPath, $false)
        if ($Item.Status -eq "replace") {
            [IO.File]::Copy($TemporaryPath, $Item.Destination, $true)
            Remove-Item -LiteralPath $TemporaryPath -Force
        }
        else {
            [IO.File]::Move($TemporaryPath, $Item.Destination)
        }
    }
    finally {
        if (Test-Path -LiteralPath $TemporaryPath) {
            Remove-Item -LiteralPath $TemporaryPath -Force
        }
    }
    if ($Item.Status -eq "replace") {
        $FinalStatus = "replaced"
    }
    else {
        $FinalStatus = "installed"
    }
    $InventoryItem = $Inventory | Where-Object { $_.File -eq $Item.Spec.FileName }
    $InventoryItem.Status = $FinalStatus
    Write-Output "$FinalStatus project-owned source map: $($Item.Spec.FileName)"
}

$Report = @(
    "Project-owned terrain source texture inventory"
    "Source directory: $SourceRoot"
    "Generated: $([DateTime]::Now.ToString('o'))"
    "Only the explicit allowlist in scripts/install-source-block-textures.ps1 was considered."
    "Missing files are reported against this source directory only; no ownership/licensing inference is made."
    ""
    ($Inventory | Sort-Object Block,Face,Map | Format-Table -AutoSize | Out-String -Width 200)
) -join [Environment]::NewLine
[IO.File]::WriteAllText($ReportPath, $Report, [Text.UTF8Encoding]::new($false))
Write-Output "Inventory report: $ReportPath"
