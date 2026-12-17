[CmdletBinding()]
param(
    [Parameter(Mandatory=$true)][string]$ArchivePath,
    [Parameter(Mandatory=$true)][string]$AuditReportPath,
    [Parameter(Mandatory=$true)][string]$OutputPath,
    [int]$MaxImages = 0
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Linq;
using System.Security.Cryptography;
using System.Text;

namespace ImageAudit {
    public sealed class Result {
        public string PixelHash { get; set; }
        public int AlphaMin { get; set; }
        public int AlphaMax { get; set; }
        public long TransparentPixels { get; set; }
        public long PartialAlphaPixels { get; set; }
        public long OpaquePixels { get; set; }
        public string DHash64 { get; set; }
        public byte[] RgbSample { get; set; }
        public byte[] AlphaSample { get; set; }
        public byte[] RgbSample32 { get; set; }
        public byte[] AlphaSample32 { get; set; }
    }
    public sealed class ImageInfo {
        public string Path { get; set; }
        public string Category { get; set; }
        public int Width { get; set; }
        public int Height { get; set; }
        public string DHash64 { get; set; }
        public byte[] RgbSample { get; set; }
        public byte[] AlphaSample { get; set; }
        public byte[] RgbSample32 { get; set; }
        public byte[] AlphaSample32 { get; set; }
    }
    public sealed class NearPair {
        public string PathA { get; set; }
        public string PathB { get; set; }
        public int HammingDistance { get; set; }
        public int RgbMeanAbsoluteError { get; set; }
        public int AlphaMeanAbsoluteError { get; set; }
    }
    public static class Analyzer {
        public static Result Analyze(byte[] bgra, int width, int height, int stride) {
            long transparent = 0, partial = 0, opaque = 0;
            int min = 255, max = 0;
            for (int y = 0; y < height; y++) {
                int row = y * stride;
                for (int x = 0; x < width; x++) {
                    int a = bgra[row + x * 4 + 3];
                    if (a < min) min = a;
                    if (a > max) max = a;
                    if (a == 0) transparent++;
                    else if (a == 255) opaque++;
                    else partial++;
                }
            }
            string pixelHash;
            using (SHA256 sha = SHA256.Create()) {
                pixelHash = BitConverter.ToString(sha.ComputeHash(bgra)).Replace("-", "").ToLowerInvariant();
            }
            byte[] rgb = new byte[9 * 8 * 3];
            byte[] alpha = new byte[9 * 8];
            byte[] luminance = new byte[9 * 8];
            for (int y = 0; y < 8; y++) {
                int sy = Math.Min(height - 1, (int)Math.Floor((y + 0.5) * height / 8.0));
                for (int x = 0; x < 9; x++) {
                    int sx = Math.Min(width - 1, (int)Math.Floor((x + 0.5) * width / 9.0));
                    int offset = sy * stride + sx * 4;
                    int a = bgra[offset + 3];
                    int b = (int)Math.Round(bgra[offset] * (a / 255.0) + 127.0 * (1.0 - a / 255.0));
                    int g = (int)Math.Round(bgra[offset + 1] * (a / 255.0) + 127.0 * (1.0 - a / 255.0));
                    int r = (int)Math.Round(bgra[offset + 2] * (a / 255.0) + 127.0 * (1.0 - a / 255.0));
                    int sample = y * 9 + x;
                    rgb[sample * 3] = (byte)r;
                    rgb[sample * 3 + 1] = (byte)g;
                    rgb[sample * 3 + 2] = (byte)b;
                    alpha[sample] = (byte)a;
                    luminance[sample] = (byte)Math.Round(0.299 * r + 0.587 * g + 0.114 * b);
                }
            }
            StringBuilder hash = new StringBuilder(64);
            for (int y = 0; y < 8; y++) {
                for (int x = 0; x < 8; x++) {
                    hash.Append(luminance[y * 9 + x] > luminance[y * 9 + x + 1] ? '1' : '0');
                }
            }
            byte[] rgb32 = new byte[32 * 32 * 3];
            byte[] alpha32 = new byte[32 * 32];
            for (int y = 0; y < 32; y++) {
                int sy = Math.Min(height - 1, (int)Math.Floor((y + 0.5) * height / 32.0));
                for (int x = 0; x < 32; x++) {
                    int sx = Math.Min(width - 1, (int)Math.Floor((x + 0.5) * width / 32.0));
                    int offset = sy * stride + sx * 4;
                    int a = bgra[offset + 3];
                    double opacity = a / 255.0;
                    int b = (int)Math.Round(bgra[offset] * opacity + 127.0 * (1.0 - opacity));
                    int g = (int)Math.Round(bgra[offset + 1] * opacity + 127.0 * (1.0 - opacity));
                    int r = (int)Math.Round(bgra[offset + 2] * opacity + 127.0 * (1.0 - opacity));
                    int sample = y * 32 + x;
                    rgb32[sample * 3] = (byte)r;
                    rgb32[sample * 3 + 1] = (byte)g;
                    rgb32[sample * 3 + 2] = (byte)b;
                    alpha32[sample] = (byte)a;
                }
            }
            return new Result {
                PixelHash = pixelHash, AlphaMin = min, AlphaMax = max,
                TransparentPixels = transparent, PartialAlphaPixels = partial, OpaquePixels = opaque,
                DHash64 = hash.ToString(), RgbSample = rgb, AlphaSample = alpha,
                RgbSample32 = rgb32, AlphaSample32 = alpha32
            };
        }
        private static int Hamming(string a, string b) {
            int distance = 0;
            for (int i = 0; i < 64; i++) if (a[i] != b[i]) distance++;
            return distance;
        }
        public static List<NearPair> FindNearDuplicates(ImageInfo[] images, int maxHamming, int maxRgbMae, int maxAlphaMae) {
            List<NearPair> result = new List<NearPair>();
            foreach (var group in images.GroupBy(i => i.Category + "|" + i.Width + "x" + i.Height)) {
                var items = group.ToArray();
                for (int i = 0; i < items.Length; i++) {
                    for (int j = i + 1; j < items.Length; j++) {
                        int h = Hamming(items[i].DHash64, items[j].DHash64);
                        if (h > maxHamming) continue;
                        int rgbDiff = 0, alphaDiff = 0;
                        for (int k = 0; k < items[i].RgbSample.Length; k++)
                            rgbDiff += Math.Abs(items[i].RgbSample[k] - items[j].RgbSample[k]);
                        for (int k = 0; k < items[i].AlphaSample.Length; k++)
                            alphaDiff += Math.Abs(items[i].AlphaSample[k] - items[j].AlphaSample[k]);
                        int rgbMae = rgbDiff / items[i].RgbSample.Length;
                        int alphaMae = alphaDiff / items[i].AlphaSample.Length;
                        if (rgbMae <= maxRgbMae && alphaMae <= maxAlphaMae) {
                            result.Add(new NearPair {
                                PathA = items[i].Path, PathB = items[j].Path,
                                HammingDistance = h, RgbMeanAbsoluteError = rgbMae,
                                AlphaMeanAbsoluteError = alphaMae
                            });
                        }
                    }
                }
            }
            return result;
        }
    }
}
"@
function Read-U32BE([byte[]]$Bytes, [int]$Offset) {
    return [uint64]$Bytes[$Offset] * 16777216 + [uint64]$Bytes[$Offset + 1] * 65536 + [uint64]$Bytes[$Offset + 2] * 256 + [uint64]$Bytes[$Offset + 3]
}
function Get-PngChunkMetadata([byte[]]$Bytes) {
    $result = [ordered]@{
        chunk_types = @()
        has_srgb = $false
        srgb_intent = $null
        gamma = $null
        icc_profile_name = $null
        icc_compression_method = $null
        chromaticities = $null
        has_trns = $false
        palette_entries = $null
        physical_pixels_per_unit = $null
    }
    $cursor = 8
    while ($cursor + 12 -le $Bytes.Length) {
        $length = [int](Read-U32BE $Bytes $cursor)
        if ($length -lt 0 -or $cursor + 12 + $length -gt $Bytes.Length) { break }
        $kind = [Text.Encoding]::ASCII.GetString($Bytes, $cursor + 4, 4)
        $result.chunk_types += $kind
        $dataOffset = $cursor + 8
        switch ($kind) {
            'sRGB' { $result.has_srgb = $true; if ($length -ge 1) { $result.srgb_intent = [int]$Bytes[$dataOffset] } }
            'gAMA' { if ($length -eq 4) { $result.gamma = [double](Read-U32BE $Bytes $dataOffset) / 100000.0 } }
            'iCCP' {
                if ($length -ge 3) {
                    $end = $dataOffset
                    while ($end -lt $dataOffset + $length -and $Bytes[$end] -ne 0) { $end++ }
                    if ($end -gt $dataOffset) { $result.icc_profile_name = [Text.Encoding]::GetEncoding(28591).GetString($Bytes, $dataOffset, $end - $dataOffset) }
                    if ($end + 1 -lt $dataOffset + $length) { $result.icc_compression_method = [int]$Bytes[$end + 1] }
                }
            }
            'cHRM' {
                if ($length -eq 32) {
                    $values = @()
                    for ($i = 0; $i -lt 8; $i++) { $values += [double](Read-U32BE $Bytes ($dataOffset + $i * 4)) / 100000.0 }
                    $result.chromaticities = $values
                }
            }
            'tRNS' { $result.has_trns = $true }
            'PLTE' { if ($length % 3 -eq 0) { $result.palette_entries = [int]($length / 3) } }
            'pHYs' {
                if ($length -eq 9) {
                    $result.physical_pixels_per_unit = @{
                        x = Read-U32BE $Bytes $dataOffset
                        y = Read-U32BE $Bytes ($dataOffset + 4)
                        unit = [int]$Bytes[$dataOffset + 8]
                    }
                }
            }
        }
        $cursor += 12 + $length
        if ($kind -eq 'IEND') { break }
    }
    $space = 'untagged'
    if ($result.has_srgb) { $space = 'explicit_srgb' }
    elseif ($result.icc_profile_name) { $space = 'embedded_icc_profile' }
    elseif ($null -ne $result.gamma) { $space = 'gamma_tagged_without_srgb' }
    elseif ($result.chromaticities) { $space = 'chromaticities_tagged' }
    $result['color_space_status'] = $space
    return $result
}
function Get-ImageCategory([string]$Path) {
    if ($Path -match '^assets/textures/block/') { return 'block_texture' }
    if ($Path -match '^assets/optifine/ctm/') { return 'connected_texture' }
    if ($Path -match '^assets/textures/item/') { return 'item_texture' }
    if ($Path -match '^assets/textures/gui/') { return 'gui_texture' }
    if ($Path -match '^assets/textures/particle/') { return 'particle_texture' }
    if ($Path -match '^assets/textures/entity/') { return 'entity_texture' }
    if ($Path -match '^assets/textures/models/') { return 'model_texture' }
    if ($Path -match '^assets/textures/colormap/') { return 'colormap' }
    return 'other_image'
}
$report = Get-Content -LiteralPath $AuditReportPath -Raw | ConvertFrom-Json
$zipHash = (Get-FileHash -LiteralPath $ArchivePath -Algorithm SHA256).Hash.ToLowerInvariant()
$expectedHash = [string]$report.source_archive.sha256
if ($zipHash -ne $expectedHash) { throw "Source archive SHA-256 changed: expected $expectedHash, got $zipHash" }
$zipFile = [IO.File]::OpenRead($ArchivePath)
$zip = [IO.Compression.ZipArchive]::new($zipFile, [IO.Compression.ZipArchiveMode]::Read, $false)
$images = New-Object System.Collections.Generic.List[object]
$nearInput = New-Object 'System.Collections.Generic.List[ImageAudit.ImageInfo]'
$failures = New-Object System.Collections.Generic.List[object]
try {
    $imageEntries = @($report.archive_entries | Where-Object { $_.source_role -eq 'image' -and $_.image.valid_png -eq $true })
    if ($MaxImages -gt 0) { $imageEntries = @($imageEntries | Select-Object -First $MaxImages) }
    foreach ($asset in $imageEntries) {
        $entry = $zip.GetEntry([string]$asset.archive_path)
        if ($null -eq $entry) {
            $failures.Add([pscustomobject]@{ archive_path = $asset.archive_path; error = 'ZIP entry missing' })
            continue
        }
        $sourceStream = $entry.Open()
        $memory = New-Object IO.MemoryStream
        $image = $null
        $bitmap = $null
        $graphics = $null
        $locked = $null
        try {
            $sourceStream.CopyTo($memory)
            $bytes = $memory.ToArray()
            $pngChunks = Get-PngChunkMetadata $bytes
            $memory.Position = 0
            $image = [Drawing.Image]::FromStream($memory, $true, $true)
            $bitmap = New-Object Drawing.Bitmap($image.Width, $image.Height, [Drawing.Imaging.PixelFormat]::Format32bppArgb)
            $graphics = [Drawing.Graphics]::FromImage($bitmap)
            $graphics.CompositingMode = [Drawing.Drawing2D.CompositingMode]::SourceCopy
            $graphics.DrawImage($image, 0, 0, $image.Width, $image.Height)
            $graphics.Dispose()
            $graphics = $null
            $rect = New-Object Drawing.Rectangle(0, 0, $bitmap.Width, $bitmap.Height)
            $locked = $bitmap.LockBits($rect, [Drawing.Imaging.ImageLockMode]::ReadOnly, [Drawing.Imaging.PixelFormat]::Format32bppArgb)
            if ($locked.Stride -le 0) { throw "Unexpected non-positive bitmap stride: $($locked.Stride)" }
            $stride = $locked.Stride
            $pixelBytes = New-Object byte[] ($stride * $locked.Height)
            [Runtime.InteropServices.Marshal]::Copy($locked.Scan0, $pixelBytes, 0, $pixelBytes.Length)
            $stats = [ImageAudit.Analyzer]::Analyze($pixelBytes, $bitmap.Width, $bitmap.Height, $stride)
            $category = Get-ImageCategory ([string]$asset.archive_path)
            $hasAlphaChannel = [bool]$asset.image.has_alpha_channel
            $hasTransparency = ($stats.AlphaMin -lt 255) -or [bool]$pngChunks.has_trns
            $decoded = [pscustomobject][ordered]@{
                archive_path = [string]$asset.archive_path
                sha256 = [string]$asset.sha256
                byte_size = [long]$asset.byte_size
                category = $category
                actual_format = [string]$image.RawFormat.ToString()
                decoded_width = [int]$image.Width
                decoded_height = [int]$image.Height
                decoded_pixel_format = [string]$image.PixelFormat.ToString()
                source_bit_depth = [int]$asset.image.bit_depth
                source_color_type = [int]$asset.image.color_type
                source_has_alpha_channel = $hasAlphaChannel
                source_has_trns_chunk = [bool]$pngChunks.has_trns
                alpha_has_transparency = $hasTransparency
                alpha_min_decoded_8bit = [int]$stats.AlphaMin
                alpha_max_decoded_8bit = [int]$stats.AlphaMax
                transparent_pixel_count = [long]$stats.TransparentPixels
                partial_alpha_pixel_count = [long]$stats.PartialAlphaPixels
                opaque_pixel_count = [long]$stats.OpaquePixels
                decoded_pixel_hash_bgra8 = [string]$stats.PixelHash
                perceptual_dhash64 = [string]$stats.DHash64
                perceptual_sample_rgb_base64 = [Convert]::ToBase64String($stats.RgbSample)
                perceptual_sample_alpha_base64 = [Convert]::ToBase64String($stats.AlphaSample)
                perceptual_sample_rgb32_base64 = [Convert]::ToBase64String($stats.RgbSample32)
                perceptual_sample_alpha32_base64 = [Convert]::ToBase64String($stats.AlphaSample32)
                color_metadata = $pngChunks
                decode_status = 'decoded'
            }
            $images.Add($decoded)
            $near = [ImageAudit.ImageInfo]::new()
            $near.Path = [string]$asset.archive_path
            $near.Category = $category
            $near.Width = [int]$image.Width
            $near.Height = [int]$image.Height
            $near.DHash64 = [string]$stats.DHash64
            $near.RgbSample = $stats.RgbSample
            $near.AlphaSample = $stats.AlphaSample
            $nearInput.Add($near)
        }
        catch {
            Write-Output ('IMAGE FAILURE: ' + $asset.archive_path + ' :: ' + $_.Exception.ToString())
            $failures.Add([pscustomobject]@{ archive_path = $asset.archive_path; error = $_.Exception.Message })
        }
        finally {
            if ($null -ne $locked -and $null -ne $bitmap) { $bitmap.UnlockBits($locked) }
            if ($null -ne $graphics) { $graphics.Dispose() }
            if ($null -ne $bitmap) { $bitmap.Dispose() }
            if ($null -ne $image) { $image.Dispose() }
            $memory.Dispose()
            $sourceStream.Dispose()
        }
    }
}
finally {
    $zip.Dispose()
    $zipFile.Dispose()
}
$imageArray = $images.ToArray()
$failureArray = $failures.ToArray()
$duplicateMap = @{}
foreach ($img in $imageArray) {
    $hash = [string]$img.decoded_pixel_hash_bgra8
    if (-not $duplicateMap.ContainsKey($hash)) { $duplicateMap[$hash] = New-Object 'System.Collections.Generic.List[string]' }
    $duplicateMap[$hash].Add([string]$img.archive_path)
}
$duplicates = @()
foreach ($hash in $duplicateMap.Keys) {
    if ($duplicateMap[$hash].Count -gt 1) {
        $duplicates += [pscustomobject]@{ decoded_pixel_hash_bgra8 = $hash; paths = $duplicateMap[$hash].ToArray() }
    }
}
$categoryMap = @{}
$colorMap = @{}
$transparentCount = 0
$opaqueAlphaCount = 0
foreach ($img in $imageArray) {
    $category = [string]$img.category
    if (-not $categoryMap.ContainsKey($category)) { $categoryMap[$category] = 0 }
    $categoryMap[$category]++
    $colorStatus = [string]$img.color_metadata.color_space_status
    if (-not $colorMap.ContainsKey($colorStatus)) { $colorMap[$colorStatus] = 0 }
    $colorMap[$colorStatus]++
    if ($img.alpha_has_transparency) { $transparentCount++ }
    elseif ($img.source_has_alpha_channel) { $opaqueAlphaCount++ }
}
$categorySummary = @($categoryMap.GetEnumerator() | Sort-Object Name | ForEach-Object { [pscustomobject]@{ category = $_.Name; count = $_.Value } })
$colorSummary = @($colorMap.GetEnumerator() | Sort-Object Name | ForEach-Object { [pscustomobject]@{ status = $_.Name; count = $_.Value } })
$nearDuplicates = @()
$summary = [ordered]@{
    archive_images_expected = $imageEntries.Count
    images_decoded = $imageArray.Count
    decode_failures = $failureArray.Count
    decoded_pixel_duplicate_groups = $duplicates.Count
    near_duplicate_candidates = $nearDuplicates.Count
    categories = $categorySummary
    color_space_status = $colorSummary
    images_with_alpha_transparency = $transparentCount
    images_with_alpha_channel_but_opaque = $opaqueAlphaCount
}
$output = [ordered]@{
    schema_version = 1
    source_archive_path = $ArchivePath
    source_archive_sha256 = $zipHash
    decoder = @{
        engine = 'System.Drawing / GDI+'
        canonical_pixel_format = 'BGRA8'
        pixel_hash = 'SHA-256 over decoded BGRA8 pixel buffer'
        perceptual_hash = '64-bit difference hash over 9x8 luminance samples; alpha composited over neutral gray'
        color_management = 'No ICC color transform applied by this audit; original PNG color-space chunks are retained'
        near_duplicate_threshold = @{ max_dhash_hamming = 2; max_rgb_mean_absolute_error = 6; max_alpha_mean_absolute_error = 6; same_category_and_dimensions = $true }
    }
    summary = $summary
    images = $imageArray
    decoded_pixel_duplicate_groups = $duplicates
    near_duplicate_candidates = $nearDuplicates
    decode_failures = $failureArray
}
$directory = Split-Path -Parent $OutputPath
if (-not (Test-Path -LiteralPath $directory)) { New-Item -ItemType Directory -Path $directory -Force | Out-Null }
$output | ConvertTo-Json -Depth 12 | Set-Content -LiteralPath $OutputPath -Encoding UTF8
Write-Output ($summary | ConvertTo-Json -Depth 6)










