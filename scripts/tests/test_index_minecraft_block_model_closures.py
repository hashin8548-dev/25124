from __future__ import annotations

import hashlib
import json
import sys
import tempfile
import unittest
import warnings
import zipfile
from pathlib import Path
from typing import Any

SCRIPT_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPT_ROOT))

from index_minecraft_block_model_closures import (  # noqa: E402
    DEFAULT_MANIFEST_NAME,
    DEFAULT_OUTPUT_RELATIVE,
    IndexerError,
    MinecraftBlockModelClosureIndexer,
    deterministic_json_bytes,
    main,
)

PNG = b"\x89PNG\r\n\x1a\n" + b"synthetic-png-payload"


def json_bytes(value: Any) -> bytes:
    return json.dumps(value, separators=(",", ":")).encode("utf-8")


class ClosureIndexerFixture(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        self.jar = self.root / "client.jar"
        self.catalogue_path = self.root / "catalogue.json"
        self.output_root = self.root / DEFAULT_OUTPUT_RELATIVE

    def tearDown(self) -> None:
        self.temp.cleanup()

    def write_fixture(
        self,
        resources: dict[str, bytes | dict[str, Any] | list[Any]],
        block_ids: list[str] | None = None,
        statuses: list[str] | None = None,
        canonical_sources: list[str] | None = None,
        duplicate_entries: list[tuple[str, bytes]] | None = None,
    ) -> None:
        with warnings.catch_warnings():
            warnings.simplefilter("ignore", UserWarning)
            with zipfile.ZipFile(self.jar, "w", compression=zipfile.ZIP_STORED) as archive:
                for name, content in resources.items():
                    payload = content if isinstance(content, bytes) else json_bytes(content)
                    archive.writestr(name, payload)
                for name, payload in duplicate_entries or []:
                    archive.writestr(name, payload)

        block_ids = block_ids or ["minecraft:test_block"]
        statuses = statuses or ["unresolved"] * len(block_ids)
        canonical_sources = canonical_sources or [
            "pinned_minecraft_1_19_2_block_index"
        ] * len(block_ids)
        entries = []
        for block_id, status, canonical_source in zip(
            block_ids, statuses, canonical_sources, strict=True
        ):
            entries.append(
                {
                    "block_id": block_id,
                    "status": status,
                    "canonical_source": canonical_source,
                }
            )
        raw_jar = self.jar.read_bytes()
        catalogue = {
            "schema_version": 4,
            "catalogue_id": "test:catalogue",
            "target": {
                "minecraft_version": "1.19.2",
                "client_jar_sha1": hashlib.sha1(raw_jar).hexdigest(),
                "client_jar_sha256": hashlib.sha256(raw_jar).hexdigest(),
            },
            "entries": entries,
        }
        self.catalogue_path.write_bytes(json_bytes(catalogue))

    def index(self) -> dict[str, Any]:
        return MinecraftBlockModelClosureIndexer(
            self.root, self.jar, self.catalogue_path
        ).build()

    @staticmethod
    def block(manifest: dict[str, Any], block_id: str = "minecraft:test_block") -> dict[str, Any]:
        return next(item for item in manifest["blocks"] if item["block_id"] == block_id)

    def test_worker15_schema_matches_c79_closure_contract_and_output_name(self) -> None:
        self.assertEqual(DEFAULT_MANIFEST_NAME, "minecraft_block_model_closures.json")
        resources = {
            "assets/minecraft/blockstates/test_block.json": {
                "variants": {"": {"model": "block/a"}}
            },
            "assets/minecraft/models/block/a.json": {
                "textures": {"all": "block/tex"},
                "elements": [
                    {
                        "from": [0, 0, 0],
                        "to": [16, 16, 16],
                        "faces": {"up": {"texture": "#all"}},
                    }
                ],
            },
            "assets/minecraft/textures/block/tex.png": PNG,
        }
        self.write_fixture(resources)
        manifest = self.index()
        block = self.block(manifest)
        self.assertEqual(manifest["format_version"], 2)
        self.assertEqual(
            manifest["vanilla_texture_usage_policy"],
            "reference_only_owner_material_required",
        )
        self.assertEqual(block["closure_status"], "complete")
        self.assertEqual(block["blockers"], [])
        self.assertNotIn("disposition", block)
        resolved = block["root_model_closures"][0]["face_texture_bindings"][0]["resolved_texture"]
        self.assertEqual(
            resolved["material_usage_policy"],
            "reference_only_owner_material_required",
        )
        self.assertEqual(
            manifest["textures"][0]["material_usage_policy"],
            "reference_only_owner_material_required",
        )
        self.assertEqual(
            manifest["coverage"]["closure_status_counts"],
            {"complete": 1, "incomplete": 0},
        )
        self.assertEqual(manifest["coverage"]["catalogue_entry_count"], 1)
        self.assertEqual(manifest["coverage"]["source_identity_count"], 1)
        self.assertEqual(manifest["coverage"]["catalogue_status_counts"], {"unresolved": 1})
        self.assertEqual(manifest["coverage"]["source_identity_status_counts"], {"unresolved": 1})

    def test_sha_pin_mismatch_fails_closed(self) -> None:
        self.write_fixture({})
        catalogue = json.loads(self.catalogue_path.read_text("utf-8"))
        catalogue["target"]["client_jar_sha256"] = "0" * 64
        self.catalogue_path.write_bytes(json_bytes(catalogue))
        with self.assertRaisesRegex(IndexerError, "SHA256 mismatch"):
            self.index()

    def test_sha1_pin_mismatch_fails_closed(self) -> None:
        self.write_fixture({})
        catalogue = json.loads(self.catalogue_path.read_text("utf-8"))
        catalogue["target"]["client_jar_sha1"] = "0" * 40
        self.catalogue_path.write_bytes(json_bytes(catalogue))
        with self.assertRaisesRegex(IndexerError, "SHA1 mismatch"):
            self.index()

    def test_minecraft_version_mismatch_fails_closed(self) -> None:
        self.write_fixture({})
        catalogue = json.loads(self.catalogue_path.read_text("utf-8"))
        catalogue["target"]["minecraft_version"] = "1.20.1"
        self.catalogue_path.write_bytes(json_bytes(catalogue))
        with self.assertRaisesRegex(IndexerError, "unexpected Minecraft version"):
            self.index()

    def test_blockstate_missing_is_incomplete_not_fabricated(self) -> None:
        self.write_fixture({})
        manifest = self.index()
        block = self.block(manifest)
        self.assertEqual(block["closure_status"], "incomplete")
        self.assertIsNone(block["blockstate"]["sha256"])
        self.assertEqual(block["closure_status"], "incomplete")
        self.assertEqual(
            block["blockers"],
            [{
                "category": "missing_resource",
                "kind": "blockstate",
                "resource_path": "assets/minecraft/blockstates/test_block.json",
            }],
        )
        self.assertEqual(
            block["diagnostics"]["missing_resources"],
            [
                {
                    "kind": "blockstate",
                    "resource_path": "assets/minecraft/blockstates/test_block.json",
                }
            ],
        )

    def test_variants_preserve_selectors_weights_rotations_and_uvlock(self) -> None:
        resources = {
            "assets/minecraft/blockstates/test_block.json": {
                "variants": {
                    "axis=x": {
                        "model": "minecraft:block/cuboid",
                        "x": 90,
                        "y": 90,
                        "uvlock": True,
                        "weight": 3,
                    },
                    "axis=y": [
                        {"model": "block/cuboid", "weight": 2},
                        {"model": "block/cuboid", "y": 180, "weight": 5},
                    ],
                }
            },
            "assets/minecraft/models/block/cuboid.json": {"elements": []},
        }
        self.write_fixture(resources)
        block = self.block(self.index())
        self.assertEqual(block["closure_status"], "complete")
        applications = block["model_applications"]
        self.assertEqual(len(applications), 3)
        self.assertEqual(applications[0]["selector"], "axis=x")
        self.assertEqual(applications[0]["application"]["x"], 90)
        self.assertEqual(applications[0]["application"]["y"], 90)
        self.assertTrue(applications[0]["application"]["uvlock"])
        self.assertEqual(applications[0]["application"]["weight"], 3)
        self.assertEqual(applications[1]["selector"], "axis=y")
        self.assertEqual(applications[1]["application"]["weight"], 2)
        self.assertEqual(applications[2]["application"]["y"], 180)
        self.assertEqual(applications[2]["application"]["weight"], 5)

    def test_multipart_preserves_nested_when_and_all_applications(self) -> None:
        resources = {
            "assets/minecraft/blockstates/test_block.json": {
                "multipart": [
                    {
                        "when": {
                            "OR": [
                                {"facing": "north", "powered": "false"},
                                {"AND": [{"facing": "south"}, {"powered": "true"}]},
                            ]
                        },
                        "apply": [
                            {"model": "block/part_a", "y": 90, "weight": 4},
                            {"model": "block/part_b", "x": 180, "uvlock": False},
                        ],
                    }
                ]
            },
            "assets/minecraft/models/block/part_a.json": {"elements": []},
            "assets/minecraft/models/block/part_b.json": {"elements": []},
        }
        self.write_fixture(resources)
        block = self.block(self.index())
        self.assertEqual(block["closure_status"], "complete")
        self.assertEqual(len(block["model_applications"]), 2)
        self.assertEqual(block["model_applications"][0]["selector_type"], "multipart")
        when = block["model_applications"][0]["selector"]["when"]
        self.assertEqual(when["OR"][1]["AND"][1]["powered"], "true")
        self.assertEqual(block["model_applications"][0]["application"]["y"], 90)
        self.assertEqual(block["model_applications"][0]["application"]["weight"], 4)
        self.assertFalse(block["model_applications"][1]["application"]["uvlock"])

    def test_parent_chain_inherits_texture_variables_and_non_cube_elements(self) -> None:
        geometry = [
            {
                "from": [1, 0, 2],
                "to": [9, 13, 14],
                "rotation": {"origin": [8, 8, 8], "axis": "y", "angle": 22.5},
                "faces": {"north": {"texture": "#alias", "uv": [1, 2, 9, 13], "rotation": 90}},
            }
        ]
        resources = {
            "assets/minecraft/blockstates/test_block.json": {
                "variants": {"": {"model": "block/root"}}
            },
            "assets/minecraft/models/block/root.json": {
                "parent": "block/middle",
                "textures": {"alias": "#mid_alias"},
            },
            "assets/minecraft/models/block/middle.json": {
                "parent": "block/base",
                "textures": {"mid_alias": "#base_tex"},
                "elements": geometry,
            },
            "assets/minecraft/models/block/base.json": {
                "textures": {"base_tex": "block/inherited"},
            },
            "assets/minecraft/textures/block/inherited.png": PNG,
        }
        self.write_fixture(resources)
        manifest = self.index()
        block = self.block(manifest)
        closure = block["root_model_closures"][0]
        self.assertEqual(block["closure_status"], "complete")
        self.assertEqual(
            closure["parent_chain"],
            ["minecraft:block/root", "minecraft:block/middle", "minecraft:block/base"],
        )
        self.assertEqual(closure["effective_elements_model_id"], "minecraft:block/middle")
        self.assertEqual(closure["face_texture_bindings"][0]["texture_reference"], "#alias")
        resolved = closure["face_texture_bindings"][0]["resolved_texture"]
        self.assertEqual(resolved["texture_id"], "minecraft:block/inherited")
        self.assertEqual(resolved["sha256"], hashlib.sha256(PNG).hexdigest())
        self.assertEqual(resolved["texture_variable_chain"], ["alias", "mid_alias", "base_tex"])
        self.assertEqual(
            block["blockstate"]["sha256"],
            hashlib.sha256(
                json_bytes(resources["assets/minecraft/blockstates/test_block.json"])
            ).hexdigest(),
        )
        middle = next(
            model
            for model in manifest["models"]
            if model["model_id"] == "minecraft:block/middle"
        )
        self.assertEqual(middle["elements"], geometry)
        self.assertEqual(middle["elements"][0]["to"], [9, 13, 14])
        self.assertEqual(len(manifest["textures"]), 1)

    def test_missing_model_and_texture_both_fail_closed(self) -> None:
        resources = {
            "assets/minecraft/blockstates/test_block.json": {
                "variants": {
                    "": {"model": "block/missing_model"},
                    "powered=true": {"model": "block/present"},
                }
            },
            "assets/minecraft/models/block/present.json": {
                "textures": {"all": "block/missing_texture"},
                "elements": [
                    {"from": [0, 0, 0], "to": [16, 16, 16], "faces": {"up": {"texture": "#all"}}}
                ],
            },
        }
        self.write_fixture(resources)
        block = self.block(self.index())
        self.assertEqual(block["closure_status"], "incomplete")
        missing = block["diagnostics"]["missing_resources"]
        self.assertEqual({item["kind"] for item in missing}, {"model", "texture"})

    def test_unsupported_model_constructs_are_recorded_and_incomplete(self) -> None:
        resources = {
            "assets/minecraft/blockstates/test_block.json": {
                "variants": {"": {"model": "block/a"}}
            },
            "assets/minecraft/models/block/a.json": {
                "elements": [
                    {
                        "from": [0, 0, 0],
                        "to": [16, 16, 16],
                        "shade": False,
                        "faces": {"up": {"texture": "block/tex", "tintindex": 0}},
                    }
                ],
                "overrides": [{"predicate": {"custom_model_data": 1}, "model": "block/b"}],
            },
            "assets/minecraft/textures/block/tex.png": PNG,
        }
        self.write_fixture(resources)
        block = self.block(self.index())
        self.assertEqual(block["closure_status"], "incomplete")
        constructs = {item["construct"] for item in block["diagnostics"]["unsupported_constructs"]}
        self.assertIn("element.shade_false", constructs)
        self.assertIn("face.tintindex", constructs)
        self.assertIn("model.overrides", constructs)

    def test_known_source_visual_metadata_is_preserved_without_blocking_closure(self) -> None:
        resources = {
            "assets/minecraft/blockstates/test_block.json": {"variants": {"": {"model": "block/a"}}},
            "assets/minecraft/models/block/a.json": {
                "elements": [{
                    "from": [0, 0, 0], "to": [16, 16, 16], "shade": False,
                    "name": "source-tag", "__comment": "authored metadata",
                    "faces": {"up": {"texture": "block/tex", "tintindex": 0}},
                }]
            },
            "assets/minecraft/textures/block/tex.png": PNG,
        }
        self.write_fixture(resources)
        manifest = self.index()
        block = self.block(manifest)
        self.assertEqual(block["closure_status"], "complete")
        self.assertEqual(block["blockers"], [])
        constructs = {item["construct"] for item in block["diagnostics"]["unsupported_constructs"]}
        self.assertTrue({"element.shade_false", "element.name", "element.__comment", "face.tintindex"}.issubset(constructs))
        model = next(item for item in manifest["models"] if item["model_id"] == "minecraft:block/a")
        self.assertEqual(model["elements"][0]["name"], "source-tag")
        self.assertEqual(model["elements"][0]["faces"]["up"]["tintindex"], 0)

    def test_unknown_blockstate_root_construct_blocks_closure(self) -> None:
        resources = {
            "assets/minecraft/blockstates/test_block.json": {
                "variants": {"": {"model": "block/a"}}, "custom_loader": {"model": "block/hidden"}
            },
            "assets/minecraft/models/block/a.json": {"textures": {"all": "block/tex"}},
            "assets/minecraft/textures/block/tex.png": PNG,
        }
        self.write_fixture(resources)
        block = self.block(self.index())
        self.assertEqual(block["closure_status"], "incomplete")
        self.assertIn("blockstate.custom_loader", {
            item["construct"] for item in block["diagnostics"]["unsupported_constructs"]
        })
        self.assertIn(
            "blockstate.custom_loader",
            {item["construct"] for item in block["blockers"]},
        )

    def test_parent_cycle_is_recorded_and_incomplete(self) -> None:
        resources = {
            "assets/minecraft/blockstates/test_block.json": {
                "variants": {"": {"model": "block/a"}}
            },
            "assets/minecraft/models/block/a.json": {"parent": "block/b"},
            "assets/minecraft/models/block/b.json": {"parent": "block/a"},
        }
        self.write_fixture(resources)
        block = self.block(self.index())
        self.assertEqual(block["closure_status"], "incomplete")
        self.assertEqual(
            block["diagnostics"]["parent_cycles"],
            [
                {
                    "root_model_id": "minecraft:block/a",
                    "cycle": ["minecraft:block/a", "minecraft:block/b", "minecraft:block/a"],
                }
            ],
        )

    def test_texture_variable_cycle_and_unknown_variable_are_recorded(self) -> None:
        resources = {
            "assets/minecraft/blockstates/test_block.json": {
                "variants": {"": {"model": "block/a"}}
            },
            "assets/minecraft/models/block/a.json": {
                "textures": {"first": "#second", "second": "#first", "particle": "#missing"},
            },
        }
        self.write_fixture(resources)
        block = self.block(self.index())
        self.assertEqual(block["closure_status"], "incomplete")
        kinds = {item["kind"] for item in block["diagnostics"]["texture_variable_errors"]}
        self.assertEqual(kinds, {"texture_variable_cycle", "unknown_texture_variable"})

    def test_duplicate_catalogue_ids_fail_closed(self) -> None:
        resources = {}
        self.write_fixture(
            resources,
            block_ids=["minecraft:test_block", "minecraft:test_block"],
            statuses=["unresolved", "unsupported"],
        )
        with self.assertRaisesRegex(IndexerError, "duplicate catalogue block_id"):
            self.index()

    def test_duplicate_zip_entries_fail_closed(self) -> None:
        self.write_fixture(
            {},
            duplicate_entries=[
                ("assets/minecraft/blockstates/test_block.json", b"{}"),
                ("assets/minecraft/blockstates/test_block.json", b"{}"),
            ],
        )
        with self.assertRaisesRegex(IndexerError, "duplicate ZIP entry"):
            self.index()

    def test_unsafe_zip_paths_fail_closed(self) -> None:
        self.write_fixture({"../escape.txt": b"no"})
        with self.assertRaisesRegex(IndexerError, "unsafe ZIP entry path"):
            self.index()

    def test_invalid_json_and_duplicate_model_keys_fail_closed(self) -> None:
        self.write_fixture(
            {
                "assets/minecraft/blockstates/test_block.json": {
                    "variants": {"": {"model": "block/a"}}
                },
                "assets/minecraft/models/block/a.json": (
                    b'{"textures":{"all":"block/a"},"textures":{"all":"block/b"}}'
                ),
            }
        )
        with self.assertRaisesRegex(IndexerError, "duplicate JSON object key"):
            self.index()

    def test_invalid_blockstate_json_fails_closed(self) -> None:
        self.write_fixture({"assets/minecraft/blockstates/test_block.json": b"{broken"})
        with self.assertRaisesRegex(IndexerError, "invalid JSON"):
            self.index()

    def test_malformed_namespace_or_model_path_fails_closed(self) -> None:
        self.write_fixture(
            {
                "assets/minecraft/blockstates/test_block.json": {
                    "variants": {"": {"model": "minecraft:../outside"}}
                }
            }
        )
        with self.assertRaisesRegex(IndexerError, "malformed resource path"):
            self.index()

    def test_catalogue_source_filter_status_and_admission_are_separate(self) -> None:
        resources = {
            "assets/minecraft/blockstates/test_block.json": {
                "variants": {"": {"model": "block/a"}}
            },
            "assets/minecraft/models/block/a.json": {"elements": []},
        }
        self.write_fixture(
            resources,
            block_ids=["minecraft:test_block", "other:custom_block"],
            statuses=["unresolved", "available"],
            canonical_sources=[
                "pinned_minecraft_1_19_2_block_index",
                "project_material_provenance_audit",
            ],
        )
        manifest = self.index()
        self.assertEqual(manifest["coverage"]["catalogue_entry_count"], 2)
        self.assertEqual(manifest["coverage"]["source_identity_count"], 1)
        self.assertEqual(manifest["coverage"]["unique_model_count"], 1)
        self.assertEqual(manifest["coverage"]["unique_texture_count"], 0)
        self.assertEqual(
            manifest["coverage"]["catalogue_status_counts"],
            {"available": 1, "unresolved": 1},
        )
        self.assertEqual(
            manifest["coverage"]["source_identity_status_counts"], {"unresolved": 1}
        )
        self.assertEqual(
            manifest["coverage"]["closure_status_counts"],
            {"complete": 1, "incomplete": 0},
        )
        self.assertFalse(manifest["coverage"]["admission"]["evaluated"])
        self.assertEqual(manifest["blocks"][0]["catalogue_status"], "unresolved")

    def test_deterministic_manifest_bytes_across_repeated_builds(self) -> None:
        resources = {
            "assets/minecraft/blockstates/test_block.json": {
                "variants": {
                    "powered=true": {"model": "block/a", "weight": 2},
                    "": {"model": "block/a"},
                }
            },
            "assets/minecraft/models/block/a.json": {"textures": {"all": "block/tex"}},
            "assets/minecraft/textures/block/tex.png": PNG,
        }
        self.write_fixture(resources)
        first = deterministic_json_bytes(self.index())
        second = deterministic_json_bytes(self.index())
        self.assertEqual(first, second)

    def test_cli_dry_run_check_and_output_path_guard(self) -> None:
        resources = {
            "assets/minecraft/blockstates/test_block.json": {
                "variants": {"": {"model": "block/a"}}
            },
            "assets/minecraft/models/block/a.json": {"elements": []},
        }
        self.write_fixture(resources)
        common = [
            "--project-root", str(self.root),
            "--jar", str(self.jar),
            "--catalogue", str(self.catalogue_path),
        ]
        self.assertEqual(main(common + ["--dry-run"]), 0)
        self.assertFalse((self.output_root / DEFAULT_MANIFEST_NAME).exists())
        self.assertEqual(main(common), 0)
        self.assertEqual(main(common + ["--check"]), 0)
        self.assertEqual(
            main(common + ["--dry-run", "--output-root", str(self.root / "elsewhere")]),
            2,
        )


if __name__ == "__main__":
    unittest.main()
