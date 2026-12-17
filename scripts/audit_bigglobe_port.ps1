param(
    [string]$SourceRoot = $env:BIG_GLOBE_SOURCE_ROOT,
    [string]$ProjectRoot = (Split-Path -Parent $PSScriptRoot),
    [switch]$Check
)
$ErrorActionPreference = 'Stop'
if ([string]::IsNullOrWhiteSpace($SourceRoot)) {
    throw 'Provide -SourceRoot <path> or set BIG_GLOBE_SOURCE_ROOT to the extracted Big Globe 3.12.0 tree.'
}
function Get-StringEntries {
    param($Value, [string]$JsonPath = '$')
    if ($null -eq $Value) { return }
    if ($Value -is [string]) {
        [PSCustomObject]@{ Path = $JsonPath; Value = $Value }
        return
    }
    if ($Value -is [System.Collections.IDictionary]) {
        foreach ($key in $Value.Keys) {
            Get-StringEntries -Value $Value[$key] -JsonPath ($JsonPath + '.' + [string]$key)
        }
        return
    }
    if ($Value -is [System.Array]) {
        for ($i = 0; $i -lt $Value.Count; $i++) {
            Get-StringEntries -Value $Value[$i] -JsonPath ($JsonPath + '[' + $i + ']')
        }
        return
    }
    if ($Value -is [System.Collections.IEnumerable] -and $Value -isnot [string]) {
        $i = 0
        foreach ($item in $Value) {
            Get-StringEntries -Value $item -JsonPath ($JsonPath + '[' + $i + ']')
            $i++
        }
        return
    }
    foreach ($property in $Value.PSObject.Properties) {
        Get-StringEntries -Value $property.Value -JsonPath ($JsonPath + '.' + $property.Name)
    }
}
function Get-ResourceLocation {
    param([string]$RelativePath)
    $normalized = $RelativePath.Replace('/', '\')
    $segments = $normalized -split '\\'
    if ($segments.Count -lt 3) { return $null }
    $namespace = $segments[0]
    $kind = 'resource'
    $registry = $null
    $tail = @()
    $tagsIndex = [Array]::IndexOf($segments, 'tags')
    $worldgenIndex = [Array]::IndexOf($segments, 'worldgen')
    $dimensionIndex = [Array]::IndexOf($segments, 'dimension_type')
    $paletteIndex = [Array]::IndexOf($segments, 'bigglobe_wood_palettes')
    if ($tagsIndex -ge 0 -and $worldgenIndex -gt $tagsIndex) {
        $kind = 'tag'
        if ($worldgenIndex + 2 -gt $segments.Count) { return $null }
        $registry = $segments[$worldgenIndex + 1]
        $tail = @($segments[($worldgenIndex + 2)..($segments.Count - 1)])
    }
    elseif ($tagsIndex -ge 0) {
        $kind = 'tag'
        if ($tagsIndex + 2 -gt $segments.Count) { return $null }
        $registry = 'tag_' + $segments[$tagsIndex + 1]
        $tail = @($segments[($tagsIndex + 2)..($segments.Count - 1)])
    }
    elseif ($worldgenIndex -ge 0 -and $worldgenIndex + 2 -le $segments.Count) {
        $registry = $segments[$worldgenIndex + 1]
        $tail = @($segments[($worldgenIndex + 2)..($segments.Count - 1)])
    }
    elseif ($segments -contains 'script_templates') {
        $templateIndex = [Array]::IndexOf($segments, 'script_templates')
        $registry = 'script_templates'
        $tail = @($segments[($templateIndex + 1)..($segments.Count - 1)])
    }
    elseif ($dimensionIndex -ge 0) {
        $registry = 'dimension_type'
        $tail = @($segments[($dimensionIndex + 1)..($segments.Count - 1)])
    }
    elseif ($paletteIndex -ge 0) {
        $registry = 'bigglobe_wood_palettes'
        $tail = @($segments[($paletteIndex + 1)..($segments.Count - 1)])
    }
    else { return $null }
    $resourcePath = ($tail -join '/')
    if ($resourcePath.EndsWith('.json')) { $resourcePath = $resourcePath.Substring(0, $resourcePath.Length - 5) }
    [PSCustomObject]@{
        Namespace = $namespace
        Registry = $registry
        ResourceId = ($namespace + ':' + $resourcePath)
        Kind = $kind
    }
}
function Get-SourceClass {
    param([string]$Registry, [string]$TypeId)
    $typeMap = @{
        'bigglobe:script' = 'builderb0y.bigglobe.features.ScriptedFeature'
        'bigglobe:natural_tree' = 'builderb0y.bigglobe.features.NaturalTreeFeature'
        'bigglobe:artificial_tree' = 'builderb0y.bigglobe.features.ArtificialTreeFeature'
        'bigglobe:overworld_flower_entry' = 'builderb0y.bigglobe.features.flowers.FlowerEntryFeature'
        'bigglobe:overworld_flower_group' = 'builderb0y.bigglobe.features.flowers.FlowerGroupFeature'
        'bigglobe:nether_flower' = 'builderb0y.bigglobe.features.flowers.NetherFlowerFeature'
        'bigglobe:overworld_ore' = 'builderb0y.bigglobe.features.ores.OverworldOreFeature'
        'bigglobe:nether_ore' = 'builderb0y.bigglobe.features.ores.NetherOreFeature'
        'bigglobe:overworld_rock_layer_entry' = 'builderb0y.bigglobe.features.rockLayers.OverworldRockLayerEntryFeature'
        'bigglobe:nether_rock_layer_entry' = 'builderb0y.bigglobe.features.rockLayers.NetherRockLayerEntryFeature'
        'bigglobe:overworld_rock_layer_group' = 'builderb0y.bigglobe.features.rockLayers.RockLayerGroupFeature'
        'bigglobe:nether_rock_layer_group' = 'builderb0y.bigglobe.features.rockLayers.RockLayerGroupFeature'
        'bigglobe:overworld_height_overrider' = 'builderb0y.bigglobe.features.OverrideFeature'
        'bigglobe:overworld_foliage_overrider' = 'builderb0y.bigglobe.features.OverrideFeature'
        'bigglobe:overworld_cave_overrider' = 'builderb0y.bigglobe.features.OverrideFeature'
        'bigglobe:overworld_cavern_overrider' = 'builderb0y.bigglobe.features.OverrideFeature'
        'bigglobe:overworld_structure_overrider' = 'builderb0y.bigglobe.features.OverrideFeature'
        'bigglobe:nether_cave_overrider' = 'builderb0y.bigglobe.features.OverrideFeature'
        'bigglobe:nether_cavern_overrider' = 'builderb0y.bigglobe.features.OverrideFeature'
        'bigglobe:nether_structure_overrider' = 'builderb0y.bigglobe.features.OverrideFeature'
        'bigglobe:end_height_overrider' = 'builderb0y.bigglobe.features.OverrideFeature'
        'bigglobe:lake' = 'builderb0y.bigglobe.structures.LakeStructure'
        'bigglobe:mega_tree' = 'builderb0y.bigglobe.structures.megaTree.MegaTreeStructure'
        'bigglobe:underground_pocket' = 'builderb0y.bigglobe.structures.UndergroundPocketStructure'
        'bigglobe:geode' = 'builderb0y.bigglobe.structures.GeodeStructure'
        'bigglobe:bigger_desert_pyramid' = 'builderb0y.bigglobe.structures.BiggerDesertPyramidStructure'
        'bigglobe:delegating' = 'builderb0y.bigglobe.structures.DelegatingStructure'
        'bigglobe:large_dungeon' = 'builderb0y.bigglobe.structures.dungeons.LargeDungeonStructure'
        'bigglobe:medium_dungeon' = 'builderb0y.bigglobe.structures.dungeons.MediumDungeonStructure'
        'bigglobe:small_dungeon' = 'builderb0y.bigglobe.structures.dungeons.SmallDungeonStructure'
        'bigglobe:nether_pillar' = 'builderb0y.bigglobe.structures.NetherPillarStructure'
        'bigglobe:portal_temple' = 'builderb0y.bigglobe.structures.PortalTempleStructure'
        'bigglobe:scripted' = 'builderb0y.bigglobe.structures.scripted.ScriptedStructure'
        'minecraft:tree' = 'net.minecraft.world.gen.feature.TreeFeature'
        'minecraft:end_gateway' = 'net.minecraft.world.gen.feature.EndGatewayFeature'
        'minecraft:random_patch' = 'net.minecraft.world.gen.feature.RandomPatchFeature'
    }
    $registryMap = @{
        'world_preset' = 'builderb0y.bigglobe.chunkgen.BigGlobeOverworldChunkGenerator'
        'bigglobe_overworld_biome_layout' = 'builderb0y.bigglobe.settings.BiomeLayout$OverworldBiomeLayout'
        'bigglobe_end_biome_layout' = 'builderb0y.bigglobe.settings.BiomeLayout$EndBiomeLayout'
        'bigglobe_nether_biome' = 'builderb0y.bigglobe.settings.NetherSettings'
        'bigglobe_overworld_caves' = 'builderb0y.bigglobe.settings.OverworldCaveSettings'
        'bigglobe_overworld_caverns' = 'builderb0y.bigglobe.settings.OverworldCavernSettings'
        'bigglobe_skylands' = 'builderb0y.bigglobe.settings.OverworldSkylandSettings'
        'bigglobe_script_structure_placement' = 'builderb0y.bigglobe.structures.scripted.StructurePlacementScript'
        'bigglobe_wood_palettes' = 'builderb0y.bigglobe.dynamicRegistries.WoodPalette'
        'biome' = 'net.minecraft.world.biome.Biome'
        'dimension_type' = 'net.minecraft.world.dimension.DimensionType'
        'structure_set' = 'net.minecraft.world.gen.structure.StructureSet'
        'structure' = 'builderb0y.bigglobe.structures.BigGlobeStructure'
    }
    if ($typeMap.ContainsKey($TypeId)) { return $typeMap[$TypeId] }
    if ($registryMap.ContainsKey($Registry)) { return $registryMap[$Registry] }
    return $null
}
function Get-TargetSubsystem {
    param([string]$Registry, [string]$Path, [string]$Kind)
    $p = $Path.ToLowerInvariant()
    if ($Kind -eq 'tag') {
        if ($Registry -eq 'configured_feature') { return 'feature-membership-and-ordering' }
        if ($Registry -eq 'structure' -or $Registry -eq 'structure_set' -or $Registry -eq 'structure_type') { return 'structure-eligibility-and-ordering' }
        if ($Registry -eq 'biome') { return 'biome-tags-and-feature-eligibility' }
        if ($Registry -in @('block', 'blocks', 'tag_blocks')) { return 'material-registry-capabilities' }
        if ($Registry -in @('fluid', 'fluids', 'tag_fluids')) { return 'fluid-material-capabilities' }
        return 'registry-tag-consumer'
    }
    switch ($Registry) {
        'world_preset' { return 'world-recipe-and-field-graph' }
        'dimension_type' { return 'dimension-generation-runtime' }
        'biome' { return 'biome-registry-and-properties' }
        'bigglobe_overworld_biome_layout' { return 'overworld-biome-layout-resolver' }
        'bigglobe_end_biome_layout' { return 'end-biome-layout-resolver' }
        'bigglobe_nether_biome' { return 'nether-biome-profiles' }
        'bigglobe_overworld_caves' { return 'overworld-cave-volume-generation' }
        'bigglobe_overworld_caverns' { return 'overworld-cavern-volume-generation' }
        'bigglobe_skylands' { return 'skylands-dimension-generation' }
        'bigglobe_script_structure_placement' { return 'scripted-structure-placement' }
        'bigglobe_wood_palettes' { return 'wood-palette-selection' }
        'structure_set' { return 'structure-placement-and-ownership' }
        'structure' { return 'structure-geometry-and-ownership' }
        'configured_feature' {
            if ($p -match '/lakes/' -or $p -match 'waterfall' -or $p -match '(^|/)ice\.json$') { return 'water-and-surface-decorators' }
            if ($p -match '/trees/') { return 'natural-and-constructed-trees' }
            if ($p -match '/flowers/' -or $p -match 'mushroom') { return 'ground-cover-and-flowers' }
            if ($p -match '/ore') { return 'ore-generation' }
            if ($p -match 'rock_layer') { return 'geological-strata' }
            if ($p -match 'cave|cavern|geode|pocket') { return 'underground-3d-generation' }
            if ($p -match 'overrider') { return 'dimension-and-column-overriders' }
            return 'configured-feature-scheduler'
        }
        default { return $Registry + '-resource' }
    }
}
function Get-Classification {
    param([string]$Registry, [string]$Path, [string]$Kind)
    $p = $Path.ToLowerInvariant().Replace('\', '/')
    $status = 'Missing'
    $reason = 'No source-equivalent target producer or scheduler was verified for this resource.'
    $tests = @()
    if ($Registry -eq 'world_preset' -and $Kind -eq 'tag') {
        $status = 'Blocked'
        $reason = 'The source Minecraft default-world-preset tag points at Big Globe, but the target does not register or consume the source WorldPreset registry.'
    }
    elseif ($Kind -eq 'tag') {
        if ($p -match 'surface_decorators' -or $p -match 'water_lake_surface') {
            $status = 'Adapted'
            $reason = 'Tag membership is inventoried; only selected decorators execute and SortedFeatureTag ordering/write arbitration is incomplete.'
            $tests = @('terrain::generation::big_globe_lake_tests::*')
        }
        else {
            $reason = 'Tag membership is inventoried, but no general target tag/feature/structure eligibility resolver consumes this tag.'
        }
    }
    elseif ($Registry -eq 'world_preset') {
        $status = 'Adapted'
        $reason = 'The 87-layer Overworld field adjunct includes hilliness, cliffiness, shelf, erosion/snow, temperature, foliage and magicalness, with source glacier crack threshold; the 21-node/17-biome Overworld layout selector now emits per-face source biome indices. The target heightfield, source primary/secondary surfaces and complete dimension graph remain separate or incomplete.'
        $tests = @('terrain::generation::big_globe_fields::tests::*', 'terrain::generation::biome_layout::tests::*')
    }
    elseif ($Registry -eq 'dimension_type') {
        $status = 'Blocked'
        $reason = 'The target runtime has no multi-dimension generator adapter or source-compatible dimension lifecycle.'
    }
    elseif ($Registry -eq 'biome') {
        $reason = 'The active target world recipe has three generic climate profiles, not the 28 source biome definitions.'
    }
    elseif ($Registry -eq 'bigglobe_overworld_biome_layout') {
        $status = 'Adapted'
        $reason = 'All 21 source Overworld layout resources and both water/lava lake surface recipe resources are embedded verbatim. The validated parent/negation decision tree, probabilistic range/AND/OR/NOT semantics, source-seeded selectors, 17 biome outputs, deduplicated biome surfaces and seeded water-lake mud/clay override are evaluated per face. Primary/secondary depth scripts use source slope and random ordering. Lava recipe data is retained but current lake starts filter lava; block writes and downstream material/render consumers remain incomplete.'
        $tests = @('terrain::generation::biome_layout::tests::*', 'terrain::generation::tests::generated_chunk_persists_source_overworld_biome_selection_per_face')
    }
    elseif ($Registry -match 'biome_layout$' -or $Registry -eq 'bigglobe_nether_biome') {
        $reason = 'The inherited source layout tree, parent exclusions, AND/OR/NOT restrictions, selector precedence and surface overrides are absent for this dimension.'
    }
    elseif ($Registry -in @('bigglobe_overworld_caves', 'bigglobe_overworld_caverns')) {
        $reason = 'No deterministic 3D cave/cavern volume producer is integrated into TerrainChunkData.'
    }
    elseif ($Registry -eq 'bigglobe_skylands') {
        $reason = 'No Skylands generator exists; reachability is separately inventoried and not inferred as implementation.'
    }
    elseif ($Registry -eq 'bigglobe_wood_palettes') {
        $reason = 'The target emits Oak-only geometry and does not resolve source biome tags through WoodPalette.'
    }
    elseif ($Registry -eq 'bigglobe_script_structure_placement') {
        $reason = 'The source scripted structure placement interpreter and global structure-start ownership are absent.'
    }
    elseif ($Registry -eq 'structure_set' -and $p -match 'lake') {
        $status = 'Adapted'
        $reason = 'Random-spread lake placement is integrated; source overlap/start ordering is not proven equivalent.'
        $tests = @('terrain::generation::big_globe_lake_tests::*')
    }
    elseif ($Registry -eq 'structure' -and $p -match 'lake') {
        $status = 'Adapted'
        $reason = 'Lake basin and water payload exist in the shared chunk worker; complete structure-piece and overlap parity is absent.'
        $tests = @('terrain::generation::big_globe_lake_tests::*')
    }
    elseif ($Registry -eq 'configured_feature' -and ($p -match 'water_lake' -or $p -match 'occasional_waterfall' -or $p -match '/overworld/ice\.json$')) {
        $status = 'Adapted'
        $reason = 'Selected lake/water feature seeds, invocation and render/source records exist; persistent block-state, vertical volume and complete ordering parity are absent.'
        $tests = @('terrain::generation::big_globe_lake_tests::*')
    }
    elseif ($Registry -eq 'configured_feature' -and ($p -match 'trees/natural/oak' -or $p -match '/oak\.json$')) {
        $status = 'Adapted'
        $reason = 'Oak-only deterministic geometry exists; source palette selection and other tree profiles are absent.'
        $tests = @('terrain::generation::vegetation::tests::*', 'terrain::vegetation_render::tests::*')
    }
    elseif ($Registry -eq 'configured_feature' -and ($p -match 'vanilla_flower_entries' -or $p -match 'vanilla_mushroom_entries')) {
        $status = 'Adapted'
        $reason = 'Flower and mushroom approximations exist; source weighted entry groups and full predicates are absent.'
        $tests = @('terrain::generation::vegetation::tests::*')
    }
    elseif ($Registry -eq 'configured_feature' -and ($p -match 'rock_layers/vanilla_rocks_entries' -or $p -match 'rock_layers/vanilla_deepslate_entries' -or $p -match 'rock_layers/bedrock')) {
        $status = 'Adapted'
        $reason = 'Data-driven target depth profiles exist; source rock center/thickness grids and variation weighting are not equivalent.'
        $tests = @('terrain::generation::tests::rock_profiles_select_each_geological_material_by_depth_and_preserve_bedrock_boundary')
    }
    [PSCustomObject]@{ Status = $status; Reason = $reason; Tests = $tests }
}
$source = [IO.Path]::GetFullPath($SourceRoot)
$project = [IO.Path]::GetFullPath($ProjectRoot)
$dataRoot = Join-Path $source 'data'
$manifestPath = Join-Path $project 'data\bigglobe_port_manifest.json'
$reportPath = Join-Path $project 'docs\bigglobe-port-audit.md'
if (-not (Test-Path $dataRoot)) { throw "Source data path not found: $dataRoot" }
$blockCatalog = Get-Content (Join-Path $project 'data\blocks.json') -Raw | ConvertFrom-Json
$targetBlockIds = @($blockCatalog.blocks.PSObject.Properties | ForEach-Object { $_.Name })
$files = @(Get-ChildItem $dataRoot -Recurse -File -Filter '*.json' | ForEach-Object {
    $loc = Get-ResourceLocation -RelativePath $_.FullName.Substring($dataRoot.Length + 1)
    if ($null -ne $loc) {
        [PSCustomObject]@{ File = $_; Location = $loc }
    }
})
$records = New-Object 'System.Collections.Generic.List[object]'
$parsed = @{}
$rawIndex = @{}
foreach ($item in $files) {
    $loc = $item.Location
    $key = $loc.Registry + '|' + $loc.Kind + '|' + $loc.ResourceId
    $obj = Get-Content $item.File.FullName -Raw | ConvertFrom-Json
    $parsed[$key] = $obj
    if (-not $rawIndex.ContainsKey($loc.ResourceId)) { $rawIndex[$loc.ResourceId] = New-Object 'System.Collections.Generic.List[string]' }
    $rawIndex[$loc.ResourceId].Add($key)
    $typeId = if ($obj.PSObject.Properties['type']) { [string]$obj.type } else { $null }
    $className = $null
    $classResolution = 'unmapped'
    if ($loc.Kind -eq 'tag') {
        $classResolution = 'tag_definition_no_executable_implementation'
    }
    else {
        $className = Get-SourceClass -Registry $loc.Registry -TypeId $typeId
    }
    if ($className) {
        if ($className.StartsWith('net.minecraft.')) {
            $classResolution = 'external_minecraft_runtime_class_not_in_mod_archive'
        }
        else {
            $classPath = Join-Path $source (($className.Replace('.', '\')) + '.class')
            if (Test-Path $classPath) { $classResolution = 'classfile_present' }
            else { $classResolution = 'candidate_classfile_missing' }
        }
    }
    $relative = $item.File.FullName.Substring($dataRoot.Length + 1).Replace('\', '/')
    $records.Add([PSCustomObject]@{
        resource_key = $key
        resource_id = $loc.ResourceId
        namespace = $loc.Namespace
        registry = $loc.Registry
        kind = $loc.Kind
        source_path = $relative
        source_sha256 = (Get-FileHash $item.File.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        source_type_id = $typeId
        implementation_class = $className
        implementation_class_resolution = $classResolution
        target_subsystem = (Get-TargetSubsystem -Registry $loc.Registry -Path $relative -Kind $loc.Kind)
        source_reachable_from_default_preset = $false
        reachability_method = 'literal JSON identifier graph; dynamic script/class lookups may add edges'
        dependency_ids = @()
        dependency_resource_keys = @()
        tag_memberships = @()
        invocation_order = @()
        material_dependencies = @()
        validation_status = 'Missing'
        status_reason = ''
        validation_tests = @()
    })
}
$recordMap = @{}
foreach ($r in $records) { $recordMap[$r.resource_key] = $r }
$edges = @{}
$materials = @{}
foreach ($r in $records) {
    $obj = $parsed[$r.resource_key]
    $deps = New-Object 'System.Collections.Generic.HashSet[string]'
    $recordMaterialKeys = New-Object 'System.Collections.Generic.HashSet[string]'
    if ($r.kind -eq 'tag' -and $obj.values) {
        for ($i = 0; $i -lt $obj.values.Count; $i++) {
            $value = if ($obj.values[$i] -is [string]) { $obj.values[$i] } elseif ($obj.values[$i].id) { [string]$obj.values[$i].id } else { $null }
            if (-not $value) { continue }
            $isTag = $value.StartsWith('#')
            $member = if ($isTag) { $value.Substring(1) } else { $value }
            if ($rawIndex.ContainsKey($member)) {
                foreach ($targetKey in $rawIndex[$member]) {
                    $target = $recordMap[$targetKey]
                    $newMember = @($target.tag_memberships) + @([PSCustomObject]@{
                        tag_resource_key = $r.resource_key
                        declared_index = $i
                        member_id = $value
                        member_is_tag = $isTag
                        ordering_note = 'Declared JSON index only; SortedFeatureTag runtime comparator is not established here.'
                    })
                    $target.tag_memberships = $newMember
                    $target.invocation_order = $newMember
                }
            }
        }
    }
    foreach ($entry in @(Get-StringEntries -Value $obj)) {
        $text = [string]$entry.Value
        $idMatches = [regex]::Matches($text, '(?<tag>#)?(?<id>[a-z0-9_.-]+:[a-z0-9_./-]+)(?:\[(?<state>[^\]]+)\])?')
        foreach ($match in $idMatches) {
            $id = $match.Groups['id'].Value
            if ($rawIndex.ContainsKey($id)) {
                $prefix = if ($match.Groups['tag'].Success) { '#' } else { '' }
                [void]$deps.Add($prefix + $id)
            }
        }
        $materialContext = $entry.Path -match '(?i)block|state|fluid|material|surface|under|filler|ore|host|replace|sediment|palette'
        $scriptBlock = $entry.Path -match '(?i)script' -and ($text.Contains('Block(') -or $text.Contains('BlockState'))
        if (-not ($materialContext -or $scriptBlock)) { continue }
        foreach ($match in $idMatches) {
            if ($match.Groups['tag'].Success) { continue }
            $id = $match.Groups['id'].Value
            if ($rawIndex.ContainsKey($id) -and -not $materialContext) { continue }
            $namespace, $path = $id.Split(':', 2)
            $props = [ordered]@{}
            if ($match.Groups['state'].Success) {
                foreach ($part in $match.Groups['state'].Value.Split(',')) {
                    if ($part -match '^\s*(?<k>[a-z0-9_.-]+)\s*=\s*(?<v>[^,\]]+)\s*$') {
                        $props[$Matches.k] = $Matches.v.Trim()
                    }
                }
            }
            $semantic = $id
            if ($props.Count -gt 0) {
                $pairs = foreach ($name in @($props.Keys | Sort-Object)) { $name + '=' + $props[$name] }
                $semantic += '[' + ($pairs -join ',') + ']'
            }
            $role = 'worldgen_material'
            if ($entry.Path -match '(?i)fluid' -or $path -in @('water','lava')) { $role = 'fluid' }
            elseif ($entry.Path -match '(?i)ore' -or $path -match 'ore') { $role = 'ore' }
            elseif ($path -match 'leaves|leaf|fern|flower|mushroom|grass|sugar_cane|cactus|kelp|vine|bamboo|chorus|fungus') { $role = 'plant_or_foliage' }
            elseif ($path -match 'stone|netherrack|basalt|blackstone|granite|diorite|andesite|calcite|tuff|dripstone|bedrock') { $role = 'rock_or_boundary' }
            elseif ($path -match 'sand|gravel|clay|mud|dirt|podzol|nylium') { $role = 'sediment_or_soil' }
            [void]$recordMaterialKeys.Add($semantic)
            if (-not $materials.ContainsKey($semantic)) {
                $registered = ($namespace -eq 'minecraft' -and $targetBlockIds -contains $path)
                $materials[$semantic] = [PSCustomObject]@{
                    semantic_material_key = $semantic
                    source_block_id = $id
                    source_state_properties = $props
                    role = $role
                    target_block_id = if ($registered) { $path } else { $null }
                    target_registered = [bool]$registered
                    registration_status = if ($registered) { 'registered' } else { 'unresolved' }
                    source_references = @()
                }
            }
            $material = $materials[$semantic]
            $ref = [PSCustomObject]@{ resource_key = $r.resource_key; source_path = $r.source_path; json_path = $entry.Path }
            if (-not (@($material.source_references | Where-Object { $_.resource_key -eq $r.resource_key -and $_.json_path -eq $entry.Path }).Count)) {
                $material.source_references = @($material.source_references) + @($ref)
            }
        }
    }
    $r.dependency_ids = @($deps | Sort-Object)
    $r.material_dependencies = @($recordMaterialKeys | Sort-Object)
    $dependencyKeys = New-Object 'System.Collections.Generic.List[string]'
    foreach ($dep in $deps) {
        $id = $dep.TrimStart('#')
        if ($rawIndex.ContainsKey($id)) {
            foreach ($k in $rawIndex[$id]) { if (-not $dependencyKeys.Contains($k)) { $dependencyKeys.Add($k) } }
        }
    }
    $r.dependency_resource_keys = @($dependencyKeys | Sort-Object)
    $edges[$r.resource_key] = @($dependencyKeys)
}
$roots = @($records | Where-Object { $_.registry -eq 'world_preset' } | ForEach-Object { $_.resource_key })
$reachable = New-Object 'System.Collections.Generic.HashSet[string]'
$queue = New-Object 'System.Collections.Generic.Queue[string]'
foreach ($root in $roots) { if ($reachable.Add($root)) { $queue.Enqueue($root) } }
while ($queue.Count -gt 0) {
    $node = $queue.Dequeue()
    foreach ($dep in @($edges[$node])) {
        if ($reachable.Add($dep)) { $queue.Enqueue($dep) }
    }
}
foreach ($r in $records) {
    $r.source_reachable_from_default_preset = $reachable.Contains($r.resource_key)
    $class = Get-Classification -Registry $r.registry -Path $r.source_path -Kind $r.kind
    $r.validation_status = $class.Status
    $r.status_reason = $class.Reason
    $r.validation_tests = $class.Tests
}
$statusCounts = @{}
$byRegistry = @{}
$kindCounts = @{}
$byRegistryKind = @{}
$classResolutionCounts = @{}
foreach ($r in $records) {
    if (-not $kindCounts.ContainsKey($r.kind)) { $kindCounts[$r.kind] = 0 }
    $kindCounts[$r.kind]++
    if (-not $statusCounts.ContainsKey($r.validation_status)) { $statusCounts[$r.validation_status] = 0 }
    $statusCounts[$r.validation_status]++
    if (-not $classResolutionCounts.ContainsKey($r.implementation_class_resolution)) { $classResolutionCounts[$r.implementation_class_resolution] = 0 }
    $classResolutionCounts[$r.implementation_class_resolution]++
}
foreach ($group in ($records | Group-Object registry)) {
    $counts = @{}
    foreach ($r in $group.Group) {
        if (-not $counts.ContainsKey($r.validation_status)) { $counts[$r.validation_status] = 0 }
        $counts[$r.validation_status]++
    }
    $byRegistry[$group.Name] = $counts
}
foreach ($group in ($records | Group-Object { $_.registry + '|' + $_.kind })) {
    $counts = @{}
    foreach ($r in $group.Group) {
        if (-not $counts.ContainsKey($r.validation_status)) { $counts[$r.validation_status] = 0 }
        $counts[$r.validation_status]++
    }
    $byRegistryKind[$group.Name] = $counts
}
$gitHead = $null
$branch = $null
$gitStatus = @()
$aheadBehind = $null
try {
    $gitHead = (& git -C $project rev-parse HEAD).Trim()
    $branch = (& git -C $project branch --show-current).Trim()
    $gitStatus = @(& git -C $project status --porcelain)
    $upstreamRef = (& git -C $project rev-parse --abbrev-ref --symbolic-full-name '@{upstream}' 2>$null)
    if ($LASTEXITCODE -eq 0 -and -not [string]::IsNullOrWhiteSpace($upstreamRef)) {
        $aheadBehind = (& git -C $project rev-list --left-right --count '@{upstream}...HEAD' 2>$null).Trim()
    }
    if ([string]::IsNullOrWhiteSpace($aheadBehind)) { $aheadBehind = 'not configured' }
} catch { $aheadBehind = 'not configured' }
$metadataPath = Join-Path $source 'fabric.mod.json'
$version = '3.12.0 expected'
if (Test-Path $metadataPath) {
    $metadata = Get-Content $metadataPath -Raw | ConvertFrom-Json
    if ($metadata.version) { $version = [string]$metadata.version }
}
$manifest = [ordered]@{
    schema_version = 1
    manifest_kind = 'source_resource_coverage_and_conservative_parity_ledger'
    generated_by = 'scripts/audit_bigglobe_port.ps1'
    source = [ordered]@{
        product = 'Big Globe'
        version = $version
        minecraft_version = '1.19.2'
        loader = 'Fabric'
        extracted_root = 'external extracted source tree (absolute path omitted)'
        total_json_in_data_tree = @(Get-ChildItem $dataRoot -Recurse -File -Filter '*.json').Count
        selected_worldgen_related_records = $records.Count
        source_inventory_scope = 'All worldgen JSON, all tags, dimension types, Big Globe wood palettes and script templates'
        implementation_surface = '1450 compiled Big Globe .class files; no .java sources in the extracted tree'
    }
    target = [ordered]@{
        head = $gitHead
        branch = $branch
        working_tree_dirty = ($gitStatus.Count -gt 0)
        working_tree_entries = $gitStatus.Count
        ahead_behind_upstream = $aheadBehind
        generation_entrypoint = 'WorldGeneration::NaturalTerrain -> TerrainParameters -> generation::generate_chunk -> TerrainChunkData'
    }
    source_execution_contracts = [ordered]@{
        overworld_field_accessors = [ordered]@{
            source_class = 'builderb0y.bigglobe.columns.OverworldColumn'
            source_methods = @(
                'getTemperature',
                'getHeightAdjustedTemperature(double)',
                'getSurfaceTemperature',
                'getFoliage',
                'getHeightAdjustedFoliage(double)',
                'getSurfaceFoliage',
                'getMagicalness',
                'computeSnowHeight',
                'getSnowChance',
                'getPreCliffHeight',
                'applyCliffs(double)',
                'getFinalTopHeightD'
            )
            base_field_seed = 'Permuter.stafford(worldSeed) for temperature, foliage and magicalness grid stacks'
            height_adjusted_temperature = 'baseTemperature - (y - seaLevel) / 512.0'
            height_adjusted_foliage = 'baseFoliage - abs(y - seaLevel) / 512.0'
            surface_temperature = 'heightAdjustedTemperature(finalTopHeight)'
            surface_foliage = 'heightAdjustedFoliage(finalTopHeight)'
            snow_height = 'applyCliffs(rawSnow * hilliness) then evaluate snow_height script using height-adjusted temperature at that script input Y'
            snow_chance = 'snowHeightBeforeSeaLevelBlend - finalTopHeight'
            magicalness = 'independent source cubic grid stack; no height adjustment in the OverworldColumn accessor'
            source_resource_fields = [ordered]@{
                temperature = 7
                foliage = 7
                magicalness = 6
            }
            target_resource_fields = [ordered]@{
                temperature = 7
                foliage = 7
                magicalness = 6
            }
            evidence = 'BigGlobeOverworldChunkGenerator.java, OverworldColumn.java and data/bigglobe/worldgen/world_preset/bigglobe.json'
            status = 'Adapted: 87-layer source Overworld field adjunct exposes raw and surface-adjusted temperature/foliage, magicalness and glacier crack threshold; the 21-node/17-biome layout tree persists biome and selected primary/secondary surface recipe indices per face. Surface depth scripts/material application and glacier bottom/top fields remain incomplete'
        }
        overworld_biome_layouts = [ordered]@{
            source_classes = @(
                'builderb0y.bigglobe.settings.BiomeLayout',
                'builderb0y.bigglobe.settings.BiomeLayout$Holder',
                'builderb0y.bigglobe.columns.restrictions.ColumnRestriction',
                'builderb0y.bigglobe.columns.restrictions.RangeColumnRestriction',
                'builderb0y.bigglobe.columns.restrictions.AndColumnRestriction',
                'builderb0y.bigglobe.columns.restrictions.OrColumnRestriction',
                'builderb0y.bigglobe.columns.restrictions.NotColumnRestriction'
            )
            source_methods = @(
                'BiomeLayout.Holder.search',
                'OverworldColumn.getBiome(int)',
                'WorldColumn.getSurfaceBiome()',
                'BiomeLayout.Holder.getPrimarySurface(column, finalTopHeightD, worldSeed)',
                'BiomeLayout.Holder.getSecondarySurfaces(column, finalTopHeightD, worldSeed)',
                'BigGlobeOverworldChunkGenerator.generateSurface()',
                'ColumnRestriction.test(column, y, seed)',
                'RangeColumnRestriction.getRestriction(column, y)',
                'AndColumnRestriction.getRestriction(column, y)',
                'OrColumnRestriction.getRestriction(column, y)',
                'NotColumnRestriction.getRestriction(column, y)'
            )
            resource_scope = '21 source Overworld layout JSON nodes; 17 distinct biome identifiers'
            graph_contract = 'Parent identifiers link children to ifMatch; !parent identifiers link children to unlessMatch; traversal retains the last visited non-null output'
            layout_name_hash = 'Permuter.permute(6764902728164766609L, namespaced_layout_identifier)'
            restriction_seed = 'worldSeed XOR layout_name_hash'
            stochastic_test = 'Permuter.toPositiveDouble(Permuter.permute(restriction_seed, x, floorI(y), z)) < combined_probability'
            range_probability = 'min/mid increasing, mid/max decreasing, min/mid/max triangular with default midpoint; smooth defaults true and applies (3 - 2p) * p * p'
            boolean_probability = 'AND multiplies child probabilities; OR uses p + (1 - p) * next; NOT uses 1 - p'
            surface_query_y = 'generateSurface() queries primary and secondary surfaces with unrounded getFinalTopHeightD(); getSurfaceBiome() separately uses ceil(finalTopHeightD())'
            primary_surface_contract = 'PrimarySurface is a top/under block-state pair; 7 distinct recipes among the 21 layout nodes'
            secondary_surface_contract = 'SecondarySurface is an ordered singleton-or-array list of under block-state plus SurfaceDepthWithSlopeScript source expression; 3 distinct recipe lists among the 21 layout nodes'
            surface_recipe_counts = [ordered]@{ biome_primary_surface_recipes = 7; biome_secondary_surface_lists = 3; lake_primary_surface_recipes = 2; lake_secondary_surface_lists = 2; total_primary_surface_recipes = 9; total_secondary_surface_lists = 5 }
            primary_surface_depth = 'floorI(5 + random.nextDouble(-1,1)*4/(slope_squared+2) - slope_squared*3 - (max_y-sea_level)/512 + foliage*2)'
            surface_random_seed = 'Permuter.permute(worldSeed ^ 0x7EF4E9F5C88A2506, x, z); primary-depth and secondary-depth scripts share this advancing column Permuter'
            surface_slope_pairing = 'slope_squared = squareD(height(x XOR 1) - currentHeight, height(z XOR 1) - currentHeight), matching source columns[index XOR 1] and columns[index XOR 0x10] inside each absolute 16x16 source column chunk'
            surface_depth_evaluator = 'Compiled arithmetic AST; source max_y, overworld/sea_level, overworld/foliage and slope_squared variables; RandomGenerator.nextDouble(origin,bound); source Java floorI semantics'
            surface_depth_outputs = 'Per-face primary surface depth integer; flattened ordered secondary depth-boundary integers plus per-face (offset,length) ranges; source slope_squared retained'
            lake_override_gate = 'Interpolator.unmixSmooth(pieceY, pieceY - 4, finalTopHeight); Permuter.toChancedBoolean(Permuter.permute(worldSeed ^ 0x99D9DE3ED6D24D11, x, z), inLakeProbability)'
            lake_surface_resources = 'structure/lakes/water.json -> mud/mud + clay random.nextDouble(3,7); structure/lakes/lava.json -> blackstone/blackstone + basalt[axis=y] random.nextDouble(3,7)'
            lake_structure_set_weights = 'source structure_set/lakes.json weights water=2 and lava=1; target region chooser currently filters the lava branch'
            target_status = 'Adapted: source biome IDs, seven biome primary recipes/three biome secondary lists and both lake structure recipe pairs are loaded; source-seeded water-lake gate substitutes mud/clay recipes per face, then source primary and secondary scripts evaluate with parity-paired slope and shared random stream. Lava lake recipe is retained but lava structure starts are currently filtered. Surface block writes and material/render application remain incomplete.'
            evidence = 'BiomeLayout$Holder.class, BiomeLayout$PrimarySurface.class, BiomeLayout$SecondarySurface.class, ColumnRestriction*.class, OverworldColumn.populateInLake(), BigGlobeOverworldChunkGenerator.generateSurface(), structure/lakes/water.json, structure/lakes/lava.json and 21 verbatim source layout resources'
        }
        overworld_surface_decorators = [ordered]@{
            source_classes = @(
                'builderb0y.bigglobe.chunkgen.BigGlobeOverworldChunkGenerator',
                'builderb0y.bigglobe.chunkgen.BigGlobeChunkGenerator',
                'builderb0y.bigglobe.features.SortedFeatureTag'
            )
            source_methods = @(
                'BigGlobeOverworldChunkGenerator.getFeatures',
                'BigGlobeChunkGenerator.runDecorators(SortedFeatureTag, IntList)',
                'BigGlobeChunkGenerator.runDecorators(SortedFeatureTag, int)'
            )
            schedule = 'For each generated Overworld column and each supplied integer Y level, iterate SortedFeatureTag.getSortedFeatures()'
            column_seed = 'Permuter.permute(worldSeed ^ 0xF9C81CB5E3A312C9, x, z)'
            feature_seed = 'Permuter.permute(Permuter.permute(columnSeed, y), Identifier(feature).hashCode())'
            rng_scope = 'Each feature is invoked after the shared permuter is reseeded to its feature seed; the original column seed is restored after the decorator sequence'
            evidence = 'CFR decompilation of BigGlobeOverworldChunkGenerator.java and BigGlobeChunkGenerator.java'
            comparator_status = 'SortedFeatureTag.getSortedFeatures() is confirmed as the execution source; its internal comparator has not yet been fully audited'
            target_status = 'Adapted: selected source decorators are represented; the complete configured-feature scheduler and block write arbitration are not implemented'
        }
        lake_fluid_surface = [ordered]@{
            source_classes = @(
                'builderb0y.bigglobe.structures.LakeStructure$Piece',
                'builderb0y.bigglobe.chunkgen.BigGlobeChunkGenerator'
            )
            invocation_scope = 'Each integer XZ coordinate in the structure-piece/chunk bounding-box intersection at the lake fluid surface Y'
            feature_seed = 'Permuter.permute(worldSeed ^ 0xA8E28B8E72CA658D, x, z, Identifier(feature).hashCode())'
            evidence = 'Source resource/tag and existing 3.12.0 worldgen decompilation audit'
            caller_method_status = 'The exact lake-piece call site and structure overlap arbitration are not yet fully reconciled to target'
            target_status = 'Adapted: selected ice, lily-pad and sugar-cane attempts are emitted in the existing chunk worker; water lake surfaces also select the source mud/clay recipe per face. Lava structure starts and actual source surface block writes remain incomplete.'
        }
        permuter_conversions = [ordered]@{
            source_class = 'builderb0y.bigglobe.noise.Permuter'
            next_double = 'toPositiveDouble(nextLong()): unsigned right shift by 11, multiply by 2^-53'
            to_uniform_double = 'toUniformDouble(long): signed arithmetic right shift by 10, multiply by 2^-53'
            evidence = 'CFR decompilation of Permuter.java and target positive-double reference test'
            status = 'Source conversion distinction verified; not all feature call sequences have parity fixtures'
        }
    }
    coverage = [ordered]@{
        resource_records = $records.Count
        statically_reachable_from_default_preset = @($records | Where-Object { $_.source_reachable_from_default_preset }).Count
        status_counts = $statusCounts
        record_kind_counts = $kindCounts
        status_counts_by_registry = $byRegistry
        status_counts_by_registry_kind = $byRegistryKind
        implementation_class_resolution_counts = $classResolutionCounts
        reachability_caveat = 'Literal JSON reference graph only; dynamic script/class references may add edges.'
    }
    material_manifest = @($materials.Values | Sort-Object semantic_material_key)
    resources = @($records | Sort-Object registry, resource_id, source_path)
}
if ($Check) {
    if (-not (Test-Path $manifestPath)) { Write-Error "Manifest missing: $manifestPath"; exit 2 }
    $existing = Get-Content $manifestPath -Raw | ConvertFrom-Json
    $expected = @($manifest.resources | ForEach-Object { $_.resource_key })
    $actual = @($existing.resources | ForEach-Object { $_.resource_key })
    $missing = @($expected | Where-Object { $_ -notin $actual })
    $stale = @($actual | Where-Object { $_ -notin $expected })
    $existingByKey = @{}
    foreach ($record in $existing.resources) { $existingByKey[$record.resource_key] = $record }
    $changed = @($manifest.resources | Where-Object {
        -not $existingByKey.ContainsKey($_.resource_key) -or
        $existingByKey[$_.resource_key].source_sha256 -ne $_.source_sha256 -or
        $existingByKey[$_.resource_key].source_path -ne $_.source_path
    })
    if ($missing.Count -or $stale.Count -or $changed.Count) {
        Write-Output ("Source inventory mismatch: {0} missing, {1} stale, {2} changed" -f $missing.Count, $stale.Count, $changed.Count)
        $missing | Select-Object -First 40 | ForEach-Object { Write-Output ('MISSING ' + $_) }
        $stale | Select-Object -First 40 | ForEach-Object { Write-Output ('STALE ' + $_) }
        $changed | Select-Object -First 40 | ForEach-Object { Write-Output ('CHANGED ' + $_.resource_key) }
        exit 1
    }
    Write-Output ("Source inventory and content hashes OK: {0} resource records." -f $expected.Count)
    exit 0
}
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $manifestPath) | Out-Null
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $reportPath) | Out-Null
$manifestJson = $manifest | ConvertTo-Json -Depth 100
[System.IO.File]::WriteAllText(
    $manifestPath,
    $manifestJson + [Environment]::NewLine,
    [System.Text.UTF8Encoding]::new($false)
)
$lines = New-Object 'System.Collections.Generic.List[string]'
$lines.Add('# Big Globe 3.12.0 source audit and parity ledger')
$lines.Add('')
$lines.Add('Generated from the read-only extracted resource tree. This is an inventory and conservative parity classification, not a completion claim.')
$lines.Add('')
$lines.Add('## Snapshot')
$lines.Add('')
$lines.Add('- Source version: ' + $version + ' / Minecraft 1.19.2 / Fabric')
$lines.Add('- JSON files in extracted data tree: ' + $manifest.source.total_json_in_data_tree)
$lines.Add('- Selected worldgen-related records (resources, tags, dimension types, palettes, script templates): ' + $records.Count)
$lines.Add('- Record kinds: ' + (($kindCounts.GetEnumerator() | Sort-Object Name | ForEach-Object { $_.Name + '=' + $_.Value }) -join ', '))
$lines.Add('- Implementation surface: 1450 compiled Big Globe .class files; no .java sources in the extracted tree')
$lines.Add('- Target HEAD: ' + $gitHead + ' (' + $branch + ')')
$lines.Add('- Dirty working tree: ' + $manifest.target.working_tree_dirty + '; status entries: ' + $gitStatus.Count + '; upstream divergence: ' + $aheadBehind)
$lines.Add('')
$lines.Add('## Coverage')
$lines.Add('')
$lines.Add('- Resource records: ' + $records.Count)
$lines.Add('- Statically reachable from the default world preset: ' + $manifest.coverage.statically_reachable_from_default_preset)
$lines.Add('')
$lines.Add('| Status | Count |')
$lines.Add('|---|---:|')
foreach ($status in @('Exact', 'Adapted', 'Blocked', 'Missing')) {
    $count = if ($statusCounts.ContainsKey($status)) { $statusCounts[$status] } else { 0 }
    $lines.Add('| ' + $status + ' | ' + $count + ' |')
}
$lines.Add('')
$lines.Add('### Coverage by registry and record kind')
$lines.Add('')
$lines.Add('| Registry | Kind | Exact | Adapted | Blocked | Missing | Total |')
$lines.Add('|---|---|---:|---:|---:|---:|---:|')
foreach ($registryKind in ($byRegistryKind.Keys | Sort-Object)) {
    $parts = $registryKind.Split('|', 2)
    $registry = $parts[0]
    $kind = $parts[1]
    $c = $byRegistryKind[$registryKind]
    $values = @()
    foreach ($s in @('Exact', 'Adapted', 'Blocked', 'Missing')) { $values += $(if ($c.ContainsKey($s)) { $c[$s] } else { 0 }) }
    $lines.Add('| ' + $registry + ' | ' + $kind + ' | ' + ($values -join ' | ') + ' | ' + (($values | Measure-Object -Sum).Sum) + ' |')
}
$lines.Add('')
$lines.Add('## Current target boundary')
$lines.Add('')
$lines.Add('| Area | Current evidence | Status |')
$lines.Add('|---|---|---|')
$lines.Add('| Terrain grid | 1 m cells, 128 x 128 chunk, continuous heightfield; save-format-7 migration | Preserve; not a source-height parity claim |')
$lines.Add('| Overworld fields | 87-layer adjunct with raw erosion/snow, hilliness, cliffs, shelf, temperature, foliage, magicalness, glacier crack threshold, source final top and snow chance | Adapted; target heightfield is still separate and other dimension/field families remain absent |')
$lines.Add('| Biomes/layouts | 21 Overworld nodes/17 biome outputs, 7 layout recipe pairs plus water/lava structure recipes; per-face water mud/clay override gate and primary/secondary depth outputs implemented | Adapted; lava starts, source block writes and downstream material consumers remain incomplete |')
$lines.Add('| Surface/geology | Data-driven target surface/depth profiles and lake mud/clay | Adapted; full source strata selector absent |')
$lines.Add('| Water | Same-worker lakes/ocean, waterfall source records, render-only ice/lily/sugar-cane attempts | Adapted; overlap, persistent states, vertical volume and solver handoff absent |')
$lines.Add('| Vegetation | Deterministic Oak-only geometry, flowers/mushrooms and chunk ownership | Adapted; source WoodPalette and other profiles absent |')
$lines.Add('| Caves/caverns/ores/structures | No general source-compatible 3D feature/volume channel | Missing |')
$lines.Add('| Nether/End/Skylands | No complete dimension-specific generator/layout/feature runtime | Blocked/Missing per resource |')
$lines.Add('| Canonical material adapter | JSON-derived candidate source keys only; no full semantic adapter | Missing |')
$lines.Add('')
$lines.Add('## Decompiled execution contracts')
$lines.Add('')
$lines.Add('- Overworld source accessors are implemented by `builderb0y.bigglobe.columns.OverworldColumn`: `getTemperature`, `getHeightAdjustedTemperature`, `getSurfaceTemperature`, `getFoliage`, `getHeightAdjustedFoliage`, `getSurfaceFoliage`, `getMagicalness`, `computeSnowHeight`, `getSnowChance`, `applyCliffs` and `getFinalTopHeightD`.')
$lines.Add('- The base temperature, foliage and magicalness stacks use `Permuter.stafford(worldSeed)`. The source preset contains 7 temperature, 7 foliage and 6 magicalness cubic layers; the target configuration now has all 20 with source path-derived salts.')
$lines.Add('- Height-adjusted temperature is `temperature - (y - seaLevel) / 512`; surface temperature evaluates it at final top height. Height-adjusted foliage is `foliage - abs(y - seaLevel) / 512`; surface foliage evaluates it at final top height.')
$lines.Add('- Snow height starts from `applyCliffs(rawSnow * hilliness)`, then evaluates the source snow-height script using height-adjusted temperature at that script input Y. `snowChance` is calculated against final top height before the sea-level blend.')
$lines.Add('- No independent Overworld moisture noise field is defined by this source world preset; this audit does not invent one.')
$lines.Add('- Glacier crack threshold is now evaluated from the source preset as `min(unmixLinear(-0.25, -0.5, temperature), unmixLinear(seaLevel, seaLevel - hilliness * 128, maxY))`; both ramps remain unclamped. Glacier bottom/top-height fields, crack Voronoi output and the vertical ice body remain outstanding.')
$lines.Add('- The source Overworld biome layout has 21 nodes and 17 distinct biome IDs. `BiomeLayout.Holder` links each ordinary parent to `ifMatch` and each `!parent` to `unlessMatch`; search follows the matching branch and returns the last visited non-null biome output.')
$lines.Add('- Layout range restrictions produce probabilities: `min`/`mid` increasing, `mid`/`max` decreasing, and `min`/`mid`/`max` triangular (midpoint defaults to the boundary midpoint). `smooth` defaults true and applies cubic smoothstep. `and` multiplies, `or` performs `p + (1 - p) * next`, and `not` returns `1 - p`; one source-permuted positive-double sample decides the final branch.')
$lines.Add('- The target embeds all 21 source JSON resources, validates their parent graph, evaluates the eight source property keys and records separate per-face biome, primary-surface and secondary-surface recipe indices. Primary top/under and secondary under block-state keys are retained; secondary source depth expressions are compiled once into a typed arithmetic AST.')
$lines.Add('- Source `generateSurface()` asks the layout tree for primary/secondary surfaces at unrounded `getFinalTopHeightD()`, unlike `getSurfaceBiome()` which queries at `ceil(finalTopHeightD())`. Primary and secondary depth expressions are evaluated from compiled source-compatible arithmetic ASTs; the primary script is loaded from `BigGlobeOverworldSurfaceSettings`, and secondary scripts are compiled from layout resources. The primary depth expression uses base depth 5, one bounded random draw, slope-squared attenuation/penalty, elevation adjustment and raw foliage adjustment.')
$lines.Add('- Source slope is `squareD(height(index XOR 1)-currentHeight, height(index XOR 0x10)-currentHeight)`, not a central or forward gradient. In absolute coordinates this selects heights at `(x XOR 1,z)` and `(x,z XOR 1)` within source-aligned 16x16 column chunks. The target samples a one-cell final-height halo, stores `slope_squared`, and evaluates the primary then ordered secondary depths using one Permuter seeded by `worldSeed XOR 0x7EF4E9F5C88A2506` at `(x,z)`.')
$lines.Add('- Evaluated source outputs are separate per-face primary depth integers and flattened ordered secondary depth-boundary integers indexed by per-face offset/length ranges. The source in-lake gate can replace the biome surface recipe with the water structure mud/clay recipe before those scripts run; `water.json` and `lava.json` recipes are both loaded. Lava structure starts remain filtered in the target. These are recipe/depth outputs and do not themselves place surface blocks.')
$lines.Add('- Lake structure set source weights are water=2 and lava=1. The target reproduces `getInLake()` and the separate seeded surface-recipe gate, and swaps the per-face recipe to source mud/clay for water lake columns where the gate succeeds. `water.json` and `lava.json` recipes are retained; the current region chooser still filters lava starts. Source lake-piece block writes and overlap arbitration remain outstanding.')
$lines.Add('')
$lines.Add('- Overworld decorator implementation: `BigGlobeOverworldChunkGenerator.getFeatures` obtains the `OVERWORLD_SURFACE_DECORATORS` tag as a `SortedFeatureTag`; `BigGlobeChunkGenerator.runDecorators` iterates `getSortedFeatures()` for each Y level, derives `permute(columnSeed, y)`, reseeds each feature with `permute(blockSeed, Identifier.hashCode())`, and restores the column seed after the sequence.')
$lines.Add('- Overworld column seed: `permute(worldSeed ^ 0xF9C81CB5E3A312C9, x, z)`; feature seed: `permute(permute(columnSeed, y), Identifier(feature).hashCode())`.')
$lines.Add('- Runtime feature order is the array returned by `SortedFeatureTag.getSortedFeatures()`. The exact comparator used internally by that method is not yet audited; declared JSON tag indices are not claimed to be runtime order.')
$lines.Add('- Lake surface feature seed contract: `permute(worldSeed ^ 0xA8E28B8E72CA658D, x, z, Identifier(feature).hashCode())` for integer XZ positions in the lake-piece/chunk intersection at fluid surface Y. The exact caller method and structure overlap arbitration remain not fully reconciled.')
$lines.Add('- Big Globe `Permuter.nextDouble()` uses `toPositiveDouble` (unsigned shift 11); `toUniformDouble` is a distinct signed-shift-10 conversion. They are not interchangeable.')
$lines.Add('')
$lines.Add('## Implementation class resolution')
$lines.Add('')
$lines.Add('| Resolution | Resources |')
$lines.Add('|---|---:|')
foreach ($resolution in ($classResolutionCounts.Keys | Sort-Object)) {
    $lines.Add('| ' + $resolution + ' | ' + $classResolutionCounts[$resolution] + ' |')
}
$lines.Add('')
$lines.Add('## Resource-level ledger')
$lines.Add('')
$lines.Add('Every selected source resource has a record in data/bigglobe_port_manifest.json with source path/hash, resource ID, registry, implementation class resolution, literal dependencies, declared tag membership index, material dependencies, static reachability, target subsystem, status and rationale.')
$lines.Add('')
$lines.Add('Tag indices reflect declared JSON order only; SortedFeatureTag bytecode ordering is not asserted. Static reachability follows literal JSON references and may miss dynamic script/class lookups.')
$lines.Add('')
$lines.Add('## Material/state candidate manifest')
$lines.Add('')
$lines.Add('Candidate keys are extracted from JSON resource strings and script text, with source references and current target registration checks. This is not compiled-class-constant complete; unresolved keys are preserved, never replaced with an arbitrary fallback.')
$lines.Add('')
$lines.Add('## Determinism and ownership findings')
$lines.Add('')
$lines.Add('- No general 3D feature-volume record exists for caves, caverns, ores and arbitrary structures.')
$lines.Add('- Lake structure overlap/start ordering is not proven equivalent to Big Globe.')
$lines.Add('- Decorator dispatch and per-feature seed reseeding are verified from CFR decompilation. The internal SortedFeatureTag comparator, all nested feature RNG call sequences, and lake/structure overlap arbitration remain incomplete.')
$lines.Add('- Water and vegetation output are not persistent source block states and omit source vertical support/collision rules.')
$lines.Add('- Literal JSON reachability is conservative; compiled classes and dynamic scripts may add dependencies.')
$lines.Add('')
$lines.Add('## Reproduction')
$lines.Add('')
$lines.Add('    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/audit_bigglobe_port.ps1 -SourceRoot "<path-to-extracted-Big-Globe-3.12.0>"')
$lines.Add('    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/audit_bigglobe_port.ps1 -SourceRoot "<path-to-extracted-Big-Globe-3.12.0>" -Check')
$lines.Add('')
$lines.Add('The audit reads the extracted source only and writes these two target deliverables. It does not modify source resources.')
$lines.Add('')
$lines.Add('**Acceptance state: NOT COMPLETE.** All Missing and Blocked resources remain enumerated in the machine-readable manifest.')
[System.IO.File]::WriteAllText(
    $reportPath,
    ($lines -join [Environment]::NewLine) + [Environment]::NewLine,
    [System.Text.UTF8Encoding]::new($false)
)
Write-Output ('Resources: ' + $records.Count)
Write-Output ('Statically reachable: ' + $manifest.coverage.statically_reachable_from_default_preset)
Write-Output ('Statuses: ' + ($statusCounts | ConvertTo-Json -Compress))
Write-Output ('Material/state candidates: ' + $materials.Count)
Write-Output ('Wrote data/bigglobe_port_manifest.json and docs/bigglobe-port-audit.md')
