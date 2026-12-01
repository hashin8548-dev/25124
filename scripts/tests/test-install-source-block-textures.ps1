[CmdletBinding()]
param()

$ErrorActionPreference = "Stop"
$ProjectRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$Installer = Join-Path $ProjectRoot "scripts\install-source-block-textures.ps1"
$Destination = Join-Path $ProjectRoot "assets\textures\block"
$TempRoot = Join-Path ([IO.Path]::GetTempPath()) ("terrain-texture-import-test-" + [Guid]::NewGuid().ToString("N"))

function Assert-True([bool]$Condition, [string]$Message) {
    if (-not $Condition) {
        throw "ASSERTION FAILED: $Message"
    }
}

function Invoke-Installer([string]$Root, [switch]$DryRun) {
    $Arguments = @(
        "-NoProfile",
        "-ExecutionPolicy", "Bypass",
        "-File", $Installer,
        "-SourceTextureRoot", $Root
    )
    if ($DryRun) { $Arguments += "-DryRun" }
    $PreviousPreference = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $Output = & powershell.exe @Arguments 2>&1
        $ExitCode = $LASTEXITCODE
    }
    finally {
        $ErrorActionPreference = $PreviousPreference
    }
    return [pscustomobject]@{
        ExitCode = $ExitCode
        Output = ($Output | Out-String)
    }
}

[IO.Directory]::CreateDirectory($TempRoot) | Out-Null
try {
    # A few named fixtures prove exact-file allowlisting and missing-map reporting.
    foreach ($Name in @(
        "grass_block_top.png",
        "grass_block_top_n.png",
        "grass_block_top_s.png",
        "grass_block_side_overlay.png",
        "dirt.png",
        "unrelated.png"
    )) {
        [IO.File]::WriteAllBytes(
            (Join-Path $TempRoot $Name),
            [byte[]](0x89, 0x50, 0x4E, 0x47)
        )
    }

    $Before = @{}
    if (Test-Path -LiteralPath $Destination -PathType Container) {
        Get-ChildItem -LiteralPath $Destination -File | ForEach-Object {
            $Before[$_.Name] = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash
        }
    }
    $ReportPath = Join-Path $Destination "source-texture-inventory.txt"
    $ReportBefore = if (Test-Path -LiteralPath $ReportPath) {
        (Get-FileHash -LiteralPath $ReportPath -Algorithm SHA256).Hash
    } else { $null }

    $DryRun = Invoke-Installer $TempRoot -DryRun
    Assert-True ($DryRun.ExitCode -eq 0) "valid source directory dry-run must succeed"
    Assert-True ($DryRun.Output.Contains("grass_block_top.png")) "explicit Grass Block top input must be inventoried"
    Assert-True ($DryRun.Output.Contains("kept existing")) "present maps that already exist in the project must be reported as retained"
    Assert-True ($DryRun.Output.Contains("missing (renderer fallback)")) "missing companions must be reported for renderer fallback"
    Assert-True ($DryRun.Output.Contains("found (renderer overlay unsupported; not installed)")) "overlay assets must be inventoried as unsupported"
    Assert-True (-not $DryRun.Output.Contains("unrelated.png")) "unallowlisted source files must not be considered"
    Assert-True ($DryRun.Output -notmatch "(?im)^\s*dirt\.png(?:\s|$)") "existing Dirt source files must remain outside this import allowlist"

    $After = @{}
    if (Test-Path -LiteralPath $Destination -PathType Container) {
        Get-ChildItem -LiteralPath $Destination -File | ForEach-Object {
            $After[$_.Name] = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash
        }
    }
    Assert-True ($Before.Count -eq $After.Count) "dry-run must not create or delete destination files"
    foreach ($Name in $Before.Keys) {
        Assert-True ($After.ContainsKey($Name)) "dry-run must preserve destination file '$Name'"
        Assert-True ($Before[$Name] -eq $After[$Name]) "dry-run must preserve destination file bytes for '$Name'"
    }
    $ReportAfter = if (Test-Path -LiteralPath $ReportPath) {
        (Get-FileHash -LiteralPath $ReportPath -Algorithm SHA256).Hash
    } else { $null }
    Assert-True ($ReportBefore -eq $ReportAfter) "dry-run must not rewrite the inventory report"

    $MissingRoot = Join-Path $TempRoot "does-not-exist"
    $Rejected = Invoke-Installer $MissingRoot -DryRun
    Assert-True ($Rejected.ExitCode -ne 0) "nonexistent source directories must be rejected"

    Write-Output "PASS: explicit allowlist, source map reporting, missing-map fallback, unsupported overlay, Dirt exclusion, dry-run immutability, and invalid-root rejection."
}
finally {
    Remove-Item -LiteralPath $TempRoot -Recurse -Force -ErrorAction SilentlyContinue
}
