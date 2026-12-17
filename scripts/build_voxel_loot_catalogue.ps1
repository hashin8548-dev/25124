param(
    [string]$ProjectRoot = (Split-Path -Parent $PSScriptRoot),
    [string]$ClientJar = (Join-Path $ProjectRoot 'target\voxel-catalogue-reference\minecraft-1.19.2-client.jar'),
    [string]$ItemCatalogue = (Join-Path $ProjectRoot 'data\voxel_item_catalogue.json'),
    [string]$Output = (Join-Path $ProjectRoot 'data\voxel_loot_catalogue.json')
)

$ErrorActionPreference = 'Stop'

$expectedJarSha256 = 'E1AC65DE9B471B6916CC457FDCFF00C1BAFAC17027AA79100C4DF893B3D956DB'
$expectedClientSha1 = '055b30d860ead928cba3849ba920c88b6950b654'
$targetVersion = '1.19.2'

if (-not (Test-Path -LiteralPath $ClientJar -PathType Leaf)) {
    throw "Pinned Minecraft client JAR is missing: $ClientJar"
}
if (-not (Test-Path -LiteralPath $ItemCatalogue -PathType Leaf)) {
    throw "Pinned voxel item catalogue is missing: $ItemCatalogue"
}

$jarHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $ClientJar).Hash
if ($jarHash -ne $expectedJarSha256) {
    throw "Minecraft 1.19.2 client JAR SHA-256 mismatch: $jarHash"
}
$jarSha1 = (Get-FileHash -Algorithm SHA1 -LiteralPath $ClientJar).Hash
if ($jarSha1 -ne $expectedClientSha1) {
    throw "Minecraft 1.19.2 client JAR SHA-1 mismatch: $jarSha1"
}

$itemDocument = Get-Content -Raw -LiteralPath $ItemCatalogue | ConvertFrom-Json
$itemIds = @{}
foreach ($item in $itemDocument.entries) {
    if ($itemIds.ContainsKey($item.id)) {
        throw "Duplicate item identity in voxel item catalogue: $($item.id)"
    }
    $itemIds[$item.id] = $true
}

function Add-Reason(
    [System.Collections.Generic.List[string]]$Reasons,
    [string]$Message
) {
    if (-not $Reasons.Contains($Message)) {
        [void]$Reasons.Add($Message)
    }
}

function Test-Conditions(
    $Conditions,
    [string]$BlockId,
    [System.Collections.Generic.List[string]]$Reasons
) {
    foreach ($condition in @($Conditions)) {
        if ($null -eq $condition) { continue }
        switch ([string]$condition.condition) {
            'minecraft:survives_explosion' {
                continue
            }
            'minecraft:match_tool' {
                $predicate = $condition.predicate
                $supported = $false
                if ($null -eq $predicate) {
                    Add-Reason -Reasons $Reasons -Message 'match_tool predicate is missing'
                } else {
                    $unknownKeys = @($predicate.PSObject.Properties.Name | Where-Object { $_ -notin @('items', 'enchantments') })
                    if ($unknownKeys.Count -gt 0) {
                        Add-Reason -Reasons $Reasons -Message ("match_tool has unsupported predicate keys: " + ($unknownKeys -join ','))
                    }
                    if ($null -ne $predicate.items) {
                        $supported = $true
                        if ($predicate.items -isnot [array]) {
                            Add-Reason -Reasons $Reasons -Message 'match_tool items predicate is not an array'
                            $supported = $false
                        } else {
                            foreach ($itemId in @($predicate.items)) {
                                if ([string]$itemId -notmatch '^[a-z0-9_.-]+:[a-z0-9_./-]+$' -or -not $itemIds.ContainsKey([string]$itemId)) {
                                    Add-Reason -Reasons $Reasons -Message "match_tool references unsupported item or tag '$itemId'"
                                    $supported = $false
                                }
                            }
                        }
                    }
                    if ($null -ne $predicate.enchantments) {
                        $supported = $true
                        if ($predicate.enchantments -isnot [array]) {
                            Add-Reason -Reasons $Reasons -Message 'match_tool enchantments predicate is not an array'
                            $supported = $false
                        } else {
                            foreach ($enchantment in @($predicate.enchantments)) {
                                if ($enchantment.enchantment -ne 'minecraft:silk_touch') {
                                    Add-Reason -Reasons $Reasons -Message "match_tool enchantment '$($enchantment.enchantment)' is not represented by the current item-stack schema"
                                    $supported = $false
                                }
                                $levels = $enchantment.levels
                                if ($null -ne $levels -and $levels -isnot [System.Management.Automation.PSCustomObject]) {
                                    Add-Reason -Reasons $Reasons -Message 'match_tool Silk Touch levels must be an object when present'
                                    $supported = $false
                                } elseif ($null -ne $levels -and
                                    (($null -ne $levels.min -and $levels.min -ne 1) -or
                                     ($null -ne $levels.max -and $levels.max -ne 1))) {
                                    Add-Reason -Reasons $Reasons -Message 'match_tool Silk Touch level range is not supported'
                                    $supported = $false
                                }
                            }
                        }
                    }
                    if ($unknownKeys.Count -gt 0) { $supported = $false }
                }
                if (-not $supported) {
                    Add-Reason -Reasons $Reasons -Message 'match_tool predicate is outside the supported item-ID/Silk-Touch subset'
                }
            }
            'minecraft:block_state_property' {
                if ($condition.block -ne $BlockId -or $null -eq $condition.properties) {
                    Add-Reason -Reasons $Reasons -Message 'block_state_property has an absent or foreign block identity'
                }
                if ($condition.properties -isnot [System.Management.Automation.PSCustomObject]) {
                    Add-Reason -Reasons $Reasons -Message 'block_state_property properties are not an object'
                } else {
                    foreach ($property in @($condition.properties.PSObject.Properties)) {
                        if ($property.Value -isnot [string] -or [string]::IsNullOrWhiteSpace($property.Name) -or [string]::IsNullOrWhiteSpace($property.Value)) {
                            Add-Reason -Reasons $Reasons -Message 'block_state_property contains a non-string or empty property/value'
                        }
                    }
                }
            }
            'minecraft:inverted' {
                if ($null -eq $condition.term) {
                    Add-Reason -Reasons $Reasons -Message 'inverted condition is missing its term'
                } else {
                    Test-Conditions -Conditions @($condition.term) -BlockId $BlockId -Reasons $Reasons
                }
            }
            'minecraft:alternative' {
                if (@($condition.terms).Count -eq 0) {
                    Add-Reason -Reasons $Reasons -Message 'alternative condition has no terms'
                } else {
                    Test-Conditions -Conditions @($condition.terms) -BlockId $BlockId -Reasons $Reasons
                }
            }
            default {
                Add-Reason -Reasons $Reasons -Message "unsupported loot condition '$($condition.condition)'"
            }
        }
    }
}

function Test-Functions(
    $Functions,
    [string]$BlockId,
    [System.Collections.Generic.List[string]]$Reasons
) {
    foreach ($function in @($Functions)) {
        if ($null -eq $function) { continue }
        Test-Conditions -Conditions @($function.conditions) -BlockId $BlockId -Reasons $Reasons
        switch ([string]$function.function) {
            'minecraft:explosion_decay' { continue }
            'minecraft:set_count' {
                if ($function.count -isnot [ValueType] -or [double]::IsNaN([double]$function.count) -or
                    [double]::IsInfinity([double]$function.count) -or $function.count -lt 0 -or $function.count -gt 64 -or
                    ([double]$function.count % 1) -ne 0) {
                    Add-Reason -Reasons $Reasons -Message 'set_count is not a finite constant within the item stack bound'
                }
                if ($null -ne $function.add -and $function.add -isnot [bool]) {
                    Add-Reason -Reasons $Reasons -Message 'set_count add flag is not boolean'
                }
            }
            'minecraft:limit_count' {
                if ($function.limit -isnot [System.Management.Automation.PSCustomObject]) {
                    Add-Reason -Reasons $Reasons -Message 'limit_count has no object-valued limit'
                    continue
                }
                foreach ($bound in @('min', 'max')) {
                    $value = $function.limit.$bound
                    if ($null -ne $value -and ($value -isnot [ValueType] -or
                        [double]::IsNaN([double]$value) -or [double]::IsInfinity([double]$value) -or
                        $value -lt 0 -or $value -gt 64 -or ([double]$value % 1) -ne 0)) {
                        Add-Reason -Reasons $Reasons -Message "limit_count $bound is not a finite constant within the stack bound"
                    }
                }
            }
            default {
                Add-Reason -Reasons $Reasons -Message "unsupported loot function '$($function.function)'"
            }
        }
    }
}

function Test-Entry(
    $Entry,
    [string]$BlockId,
    [System.Collections.Generic.List[string]]$Reasons
) {
    if ($null -ne $Entry.weight -and $Entry.weight -ne 1) {
        Add-Reason -Reasons $Reasons -Message 'weighted loot entry requires a random selection context'
    }
    if ($null -ne $Entry.quality -and $Entry.quality -ne 0) {
        Add-Reason -Reasons $Reasons -Message 'non-zero loot entry quality requires a luck/random selection context'
    }
    Test-Conditions -Conditions @($Entry.conditions) -BlockId $BlockId -Reasons $Reasons
    Test-Functions -Functions @($Entry.functions) -BlockId $BlockId -Reasons $Reasons
    switch ([string]$Entry.type) {
        'minecraft:item' {
            if (-not $Entry.name -or -not $itemIds.ContainsKey([string]$Entry.name)) {
                Add-Reason -Reasons $Reasons -Message "loot item '$($Entry.name)' is absent from the pinned item registry"
            }
        }
        'minecraft:alternatives' {
            if ($null -ne $Entry.functions -and @($Entry.functions).Count -gt 0) {
                Add-Reason -Reasons $Reasons -Message 'alternatives entry-level functions are outside the supported evaluator'
            }
            if (@($Entry.children).Count -eq 0) {
                Add-Reason -Reasons $Reasons -Message 'alternatives entry has no children'
            } else {
                foreach ($child in @($Entry.children)) {
                    Test-Entry -Entry $child -BlockId $BlockId -Reasons $Reasons
                }
            }
        }
        default {
            Add-Reason -Reasons $Reasons -Message "unsupported loot entry type '$($Entry.type)'"
        }
    }
}

Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [System.IO.Compression.ZipFile]::OpenRead($ClientJar)
try {
    $archiveEntries = @($zip.Entries | Where-Object {
        $_.FullName -like 'data/minecraft/loot_tables/blocks/*.json'
    } | Sort-Object FullName)

    $records = [System.Collections.Generic.List[object]]::new()
    $supported = 0
    $blocked = 0
    $itemEntryCount = 0

    foreach ($archiveEntry in $archiveEntries) {
        $relative = $archiveEntry.FullName.Substring('data/minecraft/loot_tables/blocks/'.Length)
        $blockName = $relative.Substring(0, $relative.Length - '.json'.Length)
        $blockId = "minecraft:$blockName"
        $stream = $archiveEntry.Open()
        try {
            $memory = [System.IO.MemoryStream]::new()
            try {
                $stream.CopyTo($memory)
                $bytes = $memory.ToArray()
            } finally {
                $memory.Dispose()
            }
        } finally {
            $stream.Dispose()
        }
        $sha = [System.Security.Cryptography.SHA256]::Create()
        try {
            $digest = $sha.ComputeHash($bytes)
            $tableSha = -join ($digest | ForEach-Object { $_.ToString('x2') })
        } finally {
            $sha.Dispose()
        }
        $raw = [System.Text.Encoding]::UTF8.GetString($bytes)
        $table = $raw | ConvertFrom-Json

        $reasons = [System.Collections.Generic.List[string]]::new()
        if ($table.type -ne 'minecraft:block') {
            Add-Reason $reasons "unsupported top-level loot table type '$($table.type)'"
        }
        Test-Conditions -Conditions @($table.conditions) -BlockId $blockId -Reasons $reasons
        if ($null -ne $table.functions) {
            Add-Reason -Reasons $reasons -Message 'root-level loot functions are outside the supported evaluator'
        }

        if (@($table.pools).Count -eq 0) {
            Add-Reason $reasons 'loot table has no pools'
        }
        foreach ($pool in @($table.pools)) {
            if ($pool.rolls -isnot [ValueType] -or $pool.rolls -ne 1) {
                Add-Reason $reasons 'pool rolls are not the fixed single roll used by the supported evaluator'
            }
            if ($null -ne $pool.bonus_rolls -and $pool.bonus_rolls -ne 0) {
                Add-Reason $reasons 'pool bonus_rolls are not zero'
            }
            Test-Conditions -Conditions @($pool.conditions) -BlockId $blockId -Reasons $reasons
            if (@($pool.entries).Count -ne 1) {
                Add-Reason $reasons 'pool needs a single deterministic entry root'
            }
            foreach ($entry in @($pool.entries)) {
                Test-Entry -Entry $entry -BlockId $blockId -Reasons $reasons
            }
            Test-Functions -Functions @($pool.functions) -BlockId $blockId -Reasons $reasons
        }

        $status = if ($reasons.Count -eq 0) { 'supported_subset' } else { 'blocked' }
        if ($status -eq 'supported_subset') {
            $supported++
            $itemEntryCount++
        } else {
            $blocked++
        }

        $record = [ordered]@{
            block_id = $blockId
            source_path = $archiveEntry.FullName
            source_sha256 = $tableSha
            status = $status
        }
        if ($status -eq 'supported_subset') {
            $record['table'] = $table
        } else {
            $record['blocking_reasons'] = @($reasons | Select-Object -Unique)
        }
        $records.Add([pscustomobject]$record)
    }

    $document = [ordered]@{
        schema_version = 1
        target_minecraft_version = $targetVersion
        source = [ordered]@{
            type = 'pinned_official_client_jar'
            version = $targetVersion
            client_jar_sha256 = $expectedJarSha256
            client_download_sha1 = $expectedClientSha1
            entry_root = 'data/minecraft/loot_tables/blocks/'
            evaluation_context = 'player_mining_without_explosion; deterministic Silk Touch is supported by persisted item stacks; Fortune and stochastic bonus contexts remain blocked'
        }
        summary = [ordered]@{
            block_loot_table_count = $records.Count
            supported_subset_count = $supported
            blocked_count = $blocked
            numeric_item_ids_used_as_runtime_handles = $false
        }
        entries = @($records)
    }
    $json = $document | ConvertTo-Json -Depth 80
    [System.IO.File]::WriteAllText(
        $Output,
        $json + [Environment]::NewLine,
        [System.Text.UTF8Encoding]::new($false)
    )
    "Wrote $($records.Count) block loot records ($supported supported subset, $blocked blocked) to $Output"
} finally {
    $zip.Dispose()
}
