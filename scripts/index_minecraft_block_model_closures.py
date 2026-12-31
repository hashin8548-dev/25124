#!/usr/bin/env python3
"""Build a deterministic, fail-closed Minecraft 1.19.2 block model closure index.

This tool records source blockstate/model/texture dependencies only. It does not
infer collision, selection, physics, behavior, runtime registration or admission.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
import zipfile
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any


FORMAT_NAME = "minecraft-block-model-closure-index"
FORMAT_VERSION = 2
EXPECTED_MINECRAFT_VERSION = "1.19.2"
SOURCE_CANONICAL_SOURCE = "pinned_minecraft_1_19_2_block_index"
DEFAULT_CATALOGUE = "data/voxel_block_catalogue.json"
DEFAULT_OUTPUT_RELATIVE = "target/voxel-catalogue-reference"
DEFAULT_MANIFEST_NAME = "minecraft_block_model_closures.json"
PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"
TEXTURE_MATERIAL_USAGE_POLICY = "reference_only_owner_material_required"

_NAMESPACE_RE = re.compile(r"^[a-z0-9_.-]+$")
_PATH_RE = re.compile(r"^[a-z0-9/._-]+$")


class IndexerError(Exception):
    """A fatal input or safety error that prevents index generation."""


class DuplicateJsonKeyError(IndexerError):
    pass


@dataclass(frozen=True)
class ResourceLocation:
    namespace: str
    path: str

    @property
    def identifier(self) -> str:
        return f"{self.namespace}:{self.path}"


@dataclass
class ModelRecord:
    model_id: str
    resource_path: str
    sha256: str
    parent_model_id: str | None
    textures: dict[str, Any]
    has_elements: bool
    elements: Any
    unsupported_constructs: list[dict[str, Any]] = field(default_factory=list)


@dataclass
class BlockDiagnostics:
    missing_resources: list[dict[str, Any]] = field(default_factory=list)
    parent_cycles: list[dict[str, Any]] = field(default_factory=list)
    texture_variable_errors: list[dict[str, Any]] = field(default_factory=list)
    unsupported_constructs: list[dict[str, Any]] = field(default_factory=list)

    def add_unique(self, field_name: str, item: dict[str, Any]) -> None:
        items = getattr(self, field_name)
        if item not in items:
            items.append(item)

    @staticmethod
    def _is_blocking_unsupported_construct(construct: str) -> bool:
        """Return whether a construct can hide or invalidate source dependencies."""
        blocking_exact = {
            "variants_not_object", "multipart_not_array", "empty_variant_application_list",
            "multipart_part_not_object", "multipart_missing_apply", "empty_multipart_application_list",
            "model_application_not_object", "model_application_missing_model",
            "model.elements_not_array", "element_not_object", "element.faces_not_object",
            "element.missing_faces", "face_not_object", "face.missing_texture",
            "model.overrides", "model.overrides_not_array", "model.invalid_texture_variable_key",
            "texture_not_png_signature", "no_model_applications",
        }
        non_blocking_application = {
            "model_application.invalid_x_rotation", "model_application.invalid_y_rotation",
            "model_application.uvlock_not_boolean", "model_application.invalid_weight",
        }
        if construct in blocking_exact or construct.startswith("blockstate."):
            return True
        if construct.startswith("model.") and construct not in {
            "model.ambientocclusion_not_boolean", "model.invalid_gui_light"
        }:
            return True
        if construct.startswith("model_application.") and construct not in non_blocking_application:
            return True
        return False

    def blockers(self) -> list[dict[str, Any]]:
        """Return only source-closure blockers, excluding retained visual metadata warnings."""
        blockers: list[dict[str, Any]] = []
        for category, items in (
            ("missing_resource", self.missing_resources),
            ("parent_cycle", self.parent_cycles),
            ("texture_variable_error", self.texture_variable_errors),
        ):
            blockers.extend({**item, "category": category} for item in items)
        blockers.extend(
            {**item, "category": "unsupported_construct"}
            for item in self.unsupported_constructs
            if self._is_blocking_unsupported_construct(item.get("construct", ""))
        )
        return sorted(
            blockers,
            key=lambda item: json.dumps(item, sort_keys=True, separators=(",", ":")),
        )

    def has_closure_blockers(self) -> bool:
        return bool(self.blockers())

    def to_json(self) -> dict[str, list[dict[str, Any]]]:
        return {
            name: sorted(
                getattr(self, name),
                key=lambda item: json.dumps(item, sort_keys=True, separators=(",", ":")),
            )
            for name in (
                "missing_resources",
                "parent_cycles",
                "texture_variable_errors",
                "unsupported_constructs",
            )
        }


class MinecraftBlockModelClosureIndexer:
    def __init__(self, project_root: Path, jar_path: Path, catalogue_path: Path):
        self.project_root = project_root.resolve()
        self.jar_path = jar_path.resolve()
        self.catalogue_path = catalogue_path.resolve()
        self.catalogue_raw = b""
        self.catalogue: dict[str, Any] = {}
        self.catalogue_digest: dict[str, str] = {}
        self.jar_digests: dict[str, str] = {}
        self.zip_file: zipfile.ZipFile | None = None
        self.zip_entries: dict[str, zipfile.ZipInfo] = {}
        self.model_cache: dict[str, ModelRecord | None] = {}
        self.texture_cache: dict[str, dict[str, Any] | None] = {}
        self.models_used: dict[str, dict[str, Any]] = {}
        self.textures_used: dict[str, dict[str, Any]] = {}

    def build(self) -> dict[str, Any]:
        self._read_and_validate_catalogue()
        self._verify_jar_pin()
        self._open_and_validate_archive()
        try:
            blocks = self._index_source_blocks()
        finally:
            if self.zip_file is not None:
                self.zip_file.close()
                self.zip_file = None

        catalogue_status_counts: dict[str, int] = {}
        for entry in self.catalogue["entries"]:
            status = entry["status"]
            catalogue_status_counts[status] = catalogue_status_counts.get(status, 0) + 1

        source_identity_status_counts: dict[str, int] = {}
        closure_status_counts = {"complete": 0, "incomplete": 0}
        for block in blocks:
            status = block["catalogue_status"]
            source_identity_status_counts[status] = (
                source_identity_status_counts.get(status, 0) + 1
            )
            closure_status_counts[block["closure_status"]] += 1

        return {
            "format": FORMAT_NAME,
            "format_version": FORMAT_VERSION,
            "minecraft_version": EXPECTED_MINECRAFT_VERSION,
            "canonical_source_filter": SOURCE_CANONICAL_SOURCE,
            "vanilla_texture_usage_policy": TEXTURE_MATERIAL_USAGE_POLICY,
            "provenance": {
                "catalogue": {
                    "schema_version": self.catalogue["schema_version"],
                    "sha256": self.catalogue_digest["sha256"],
                    "git_blob_sha1": self.catalogue_digest["git_blob_sha1"],
                },
                "client_jar": {
                    "sha1": self.jar_digests["sha1"],
                    "sha256": self.jar_digests["sha256"],
                },
            },
            "coverage": {
                "catalogue_entry_count": len(self.catalogue["entries"]),
                "source_identity_count": len(blocks),
                "unique_model_count": len(self.models_used),
                "unique_texture_count": len(self.textures_used),
                "closure_status_counts": closure_status_counts,
                "catalogue_status_counts": dict(sorted(catalogue_status_counts.items())),
                "source_identity_status_counts": dict(sorted(source_identity_status_counts.items())),
                "admission": {
                    "evaluated": False,
                    "eligibility_evaluated": False,
                    "runtime_support_evaluated": False,
                    "meaning": (
                        "Source blockstate/model/texture closure only; this index does not "
                        "evaluate candidate eligibility, admission, collision, selection, "
                        "physics, behavior, or runtime registration."
                    ),
                },
            },
            "blocks": blocks,
            "models": [self.models_used[key] for key in sorted(self.models_used)],
            "textures": [self.textures_used[key] for key in sorted(self.textures_used)],
        }

    def _read_and_validate_catalogue(self) -> None:
        if not self.catalogue_path.is_file():
            raise IndexerError(f"catalogue file does not exist: {self.catalogue_path}")
        self.catalogue_raw = self.catalogue_path.read_bytes()
        parsed = _decode_json(self.catalogue_raw, str(self.catalogue_path))
        if not isinstance(parsed, dict):
            raise IndexerError("catalogue root must be a JSON object")
        if parsed.get("schema_version") != 4:
            raise IndexerError(
                f"catalogue schema_version must be 4, got {parsed.get('schema_version')!r}"
            )
        target = parsed.get("target")
        if not isinstance(target, dict):
            raise IndexerError("catalogue target must be a JSON object")
        version = target.get("minecraft_version")
        if version != EXPECTED_MINECRAFT_VERSION:
            raise IndexerError(
                f"unexpected Minecraft version {version!r}; expected {EXPECTED_MINECRAFT_VERSION}"
            )
        for key in ("client_jar_sha1", "client_jar_sha256"):
            value = target.get(key)
            expected_length = 40 if key.endswith("sha1") else 64
            if not isinstance(value, str) or not re.fullmatch(
                rf"[0-9a-fA-F]{{{expected_length}}}", value
            ):
                raise IndexerError(f"catalogue target.{key} is missing or malformed")

        entries = parsed.get("entries")
        if not isinstance(entries, list):
            raise IndexerError("catalogue entries must be an array")
        seen_ids: set[str] = set()
        for index, entry in enumerate(entries):
            if not isinstance(entry, dict):
                raise IndexerError(f"catalogue entries[{index}] must be an object")
            block_id = entry.get("block_id")
            _parse_resource_location(block_id, f"catalogue entries[{index}].block_id")
            if block_id in seen_ids:
                raise IndexerError(f"duplicate catalogue block_id: {block_id}")
            seen_ids.add(block_id)
            status = entry.get("status")
            if not isinstance(status, str) or not status:
                raise IndexerError(f"catalogue entries[{index}].status must be a non-empty string")

        self.catalogue = parsed
        self.catalogue_digest = {
            "sha256": hashlib.sha256(self.catalogue_raw).hexdigest(),
            "git_blob_sha1": _git_blob_sha1(self.catalogue_raw),
        }

    def _verify_jar_pin(self) -> None:
        if not self.jar_path.is_file():
            raise IndexerError(f"client JAR does not exist: {self.jar_path}")
        sha1 = hashlib.sha1()
        sha256 = hashlib.sha256()
        try:
            with self.jar_path.open("rb") as stream:
                while True:
                    chunk = stream.read(1024 * 1024)
                    if not chunk:
                        break
                    sha1.update(chunk)
                    sha256.update(chunk)
        except OSError as exc:
            raise IndexerError(f"cannot read client JAR: {exc}") from exc
        actual = {"sha1": sha1.hexdigest(), "sha256": sha256.hexdigest()}
        target = self.catalogue["target"]
        expected = {
            "sha1": target["client_jar_sha1"].lower(),
            "sha256": target["client_jar_sha256"].lower(),
        }
        for algorithm in ("sha1", "sha256"):
            if actual[algorithm] != expected[algorithm]:
                raise IndexerError(
                    f"client JAR {algorithm.upper()} mismatch: "
                    f"expected {expected[algorithm]}, got {actual[algorithm]}"
                )
        self.jar_digests = actual

    def _open_and_validate_archive(self) -> None:
        try:
            self.zip_file = zipfile.ZipFile(self.jar_path, "r")
        except (OSError, zipfile.BadZipFile) as exc:
            raise IndexerError(f"client JAR is not a readable ZIP archive: {exc}") from exc

        names: set[str] = set()
        for info in self.zip_file.infolist():
            name = info.filename
            original_name = getattr(info, "orig_filename", name)
            _validate_archive_path(original_name)
            if name in names:
                raise IndexerError(f"duplicate ZIP entry: {name}")
            names.add(name)
            if not info.is_dir():
                self.zip_entries[name] = info
        try:
            corrupt = self.zip_file.testzip()
        except (OSError, RuntimeError, zipfile.BadZipFile) as exc:
            raise IndexerError(f"ZIP integrity check failed: {exc}") from exc
        if corrupt is not None:
            raise IndexerError(f"ZIP CRC failure in entry: {corrupt}")

    def _index_source_blocks(self) -> list[dict[str, Any]]:
        source_entries = [
            entry
            for entry in self.catalogue["entries"]
            if entry.get("canonical_source") == SOURCE_CANONICAL_SOURCE
        ]
        source_entries.sort(key=lambda entry: entry["block_id"])
        if not source_entries:
            raise IndexerError(
                f"catalogue has no entries with canonical_source={SOURCE_CANONICAL_SOURCE!r}"
            )
        blocks = []
        for entry in source_entries:
            blocks.append(self._index_one_block(entry))
        return blocks

    def _index_one_block(self, entry: dict[str, Any]) -> dict[str, Any]:
        block_id = entry["block_id"]
        location = _parse_resource_location(block_id, f"block identity {block_id}")
        blockstate_path = _blockstate_resource_path(location)
        diagnostics = BlockDiagnostics()
        applications: list[dict[str, Any]] = []
        root_ids: set[str] = set()
        blockstate_sha256: str | None = None

        raw_state = self._read_archive_resource(blockstate_path)
        if raw_state is None:
            diagnostics.add_unique(
                "missing_resources",
                {"kind": "blockstate", "resource_path": blockstate_path},
            )
        else:
            blockstate_sha256 = hashlib.sha256(raw_state).hexdigest()
            blockstate = _decode_json(raw_state, blockstate_path)
            if not isinstance(blockstate, dict):
                raise IndexerError(f"blockstate JSON root must be an object: {blockstate_path}")
            self._record_blockstate_unsupported(blockstate, blockstate_path, diagnostics)
            self._parse_variants(
                blockstate, blockstate_path, applications, root_ids, diagnostics
            )
            self._parse_multipart(
                blockstate, blockstate_path, applications, root_ids, diagnostics
            )
            if not applications:
                diagnostics.add_unique(
                    "unsupported_constructs",
                    {
                        "resource_path": blockstate_path,
                        "construct": "no_model_applications",
                        "detail": "blockstate contains no resolvable model applications",
                    },
                )

        root_closures: list[dict[str, Any]] = []
        for root_id in sorted(root_ids):
            root_closures.append(
                self._resolve_root_model(root_id, diagnostics)
            )
        closure_by_root = {closure["root_model_id"]: closure for closure in root_closures}
        for application in applications:
            application["root_model_closure"] = (
                application["model_id"] if application["model_id"] in closure_by_root else None
            )

        blockers = diagnostics.blockers()
        closure_status = "incomplete" if blockers else "complete"
        return {
            "block_id": block_id,
            "catalogue_status": entry["status"],
            "canonical_source": SOURCE_CANONICAL_SOURCE,
            "blockstate": {
                "resource_path": blockstate_path,
                "sha256": blockstate_sha256,
            },
            "model_applications": applications,
            "root_model_closures": root_closures,
            "closure_status": closure_status,
            "blockers": blockers,
            "diagnostics": diagnostics.to_json(),
        }

    def _read_archive_resource(self, resource_path: str) -> bytes | None:
        info = self.zip_entries.get(resource_path)
        if info is None:
            return None
        assert self.zip_file is not None
        try:
            return self.zip_file.read(info)
        except (OSError, RuntimeError, zipfile.BadZipFile) as exc:
            raise IndexerError(f"cannot read ZIP entry {resource_path}: {exc}") from exc

    def _record_blockstate_unsupported(
        self, blockstate: dict[str, Any], resource_path: str, diagnostics: BlockDiagnostics
    ) -> None:
        allowed = {"variants", "multipart"}
        for key in sorted(set(blockstate) - allowed):
            diagnostics.add_unique(
                "unsupported_constructs",
                {"resource_path": resource_path, "construct": f"blockstate.{key}"},
            )
        if "variants" in blockstate and not isinstance(blockstate["variants"], dict):
            diagnostics.add_unique(
                "unsupported_constructs",
                {"resource_path": resource_path, "construct": "variants_not_object"},
            )
        if "multipart" in blockstate and not isinstance(blockstate["multipart"], list):
            diagnostics.add_unique(
                "unsupported_constructs",
                {"resource_path": resource_path, "construct": "multipart_not_array"},
            )

    def _parse_variants(
        self,
        blockstate: dict[str, Any],
        resource_path: str,
        applications: list[dict[str, Any]],
        root_ids: set[str],
        diagnostics: BlockDiagnostics,
    ) -> None:
        variants = blockstate.get("variants")
        if not isinstance(variants, dict):
            return
        for selector in sorted(variants):
            value = variants[selector]
            apply_items = value if isinstance(value, list) else [value]
            if not apply_items:
                diagnostics.add_unique(
                    "unsupported_constructs",
                    {
                        "resource_path": resource_path,
                        "construct": "empty_variant_application_list",
                        "selector": selector,
                    },
                )
                continue
            for apply_index, apply_value in enumerate(apply_items):
                application = self._parse_application(
                    apply_value,
                    resource_path,
                    diagnostics,
                    selector_type="variant",
                    selector=selector,
                    apply_index=apply_index,
                )
                if application is not None:
                    applications.append(application)
                    root_ids.add(application["model_id"])

    def _parse_multipart(
        self,
        blockstate: dict[str, Any],
        resource_path: str,
        applications: list[dict[str, Any]],
        root_ids: set[str],
        diagnostics: BlockDiagnostics,
    ) -> None:
        multipart = blockstate.get("multipart")
        if not isinstance(multipart, list):
            return
        for part_index, part in enumerate(multipart):
            if not isinstance(part, dict):
                diagnostics.add_unique(
                    "unsupported_constructs",
                    {
                        "resource_path": resource_path,
                        "construct": "multipart_part_not_object",
                        "part_index": part_index,
                    },
                )
                continue
            for key in sorted(set(part) - {"when", "apply"}):
                diagnostics.add_unique(
                    "unsupported_constructs",
                    {
                        "resource_path": resource_path,
                        "construct": f"multipart.{key}",
                        "part_index": part_index,
                    },
                )
            if "when" in part:
                self._validate_when(
                    part["when"], resource_path, diagnostics, [part_index]
                )
            if "apply" not in part:
                diagnostics.add_unique(
                    "unsupported_constructs",
                    {
                        "resource_path": resource_path,
                        "construct": "multipart_missing_apply",
                        "part_index": part_index,
                    },
                )
                continue
            value = part["apply"]
            apply_items = value if isinstance(value, list) else [value]
            if not apply_items:
                diagnostics.add_unique(
                    "unsupported_constructs",
                    {
                        "resource_path": resource_path,
                        "construct": "empty_multipart_application_list",
                        "part_index": part_index,
                    },
                )
                continue
            for apply_index, apply_value in enumerate(apply_items):
                application = self._parse_application(
                    apply_value,
                    resource_path,
                    diagnostics,
                    selector_type="multipart",
                    selector={"part_index": part_index, "when": part.get("when")},
                    apply_index=apply_index,
                )
                if application is not None:
                    applications.append(application)
                    root_ids.add(application["model_id"])

    def _validate_when(
        self,
        when: Any,
        resource_path: str,
        diagnostics: BlockDiagnostics,
        path: list[int | str],
    ) -> None:
        if when is None:
            return
        if not isinstance(when, dict):
            diagnostics.add_unique(
                "unsupported_constructs",
                {
                    "resource_path": resource_path,
                    "construct": "multipart_when_not_object",
                    "selector_path": path,
                },
            )
            return
        for key in sorted(when):
            value = when[key]
            if key in ("OR", "AND"):
                if not isinstance(value, list):
                    diagnostics.add_unique(
                        "unsupported_constructs",
                        {
                            "resource_path": resource_path,
                            "construct": f"multipart_when_{key.lower()}_not_array",
                            "selector_path": path + [key],
                        },
                    )
                else:
                    for index, child in enumerate(value):
                        self._validate_when(
                            child, resource_path, diagnostics, path + [key, index]
                        )
            elif not isinstance(value, (str, int, bool)):
                diagnostics.add_unique(
                    "unsupported_constructs",
                    {
                        "resource_path": resource_path,
                        "construct": "multipart_when_property_value_type",
                        "selector_path": path + [key],
                    },
                )

    def _parse_application(
        self,
        value: Any,
        resource_path: str,
        diagnostics: BlockDiagnostics,
        selector_type: str,
        selector: Any,
        apply_index: int,
    ) -> dict[str, Any] | None:
        if not isinstance(value, dict):
            diagnostics.add_unique(
                "unsupported_constructs",
                {
                    "resource_path": resource_path,
                    "construct": "model_application_not_object",
                    "selector_type": selector_type,
                    "selector": selector,
                    "apply_index": apply_index,
                },
            )
            return None
        model_raw = value.get("model")
        if not isinstance(model_raw, str):
            diagnostics.add_unique(
                "unsupported_constructs",
                {
                    "resource_path": resource_path,
                    "construct": "model_application_missing_model",
                    "selector_type": selector_type,
                    "selector": selector,
                    "apply_index": apply_index,
                },
            )
            return None
        model_location = _parse_resource_location(
            model_raw, f"{resource_path} model application", default_namespace="minecraft"
        )
        allowed = {"model", "x", "y", "uvlock", "weight"}
        for key in sorted(set(value) - allowed):
            diagnostics.add_unique(
                "unsupported_constructs",
                {
                    "resource_path": resource_path,
                    "construct": f"model_application.{key}",
                    "selector_type": selector_type,
                    "selector": selector,
                    "apply_index": apply_index,
                },
            )
        for rotation_key in ("x", "y"):
            if rotation_key in value and (
                isinstance(value[rotation_key], bool)
                or not isinstance(value[rotation_key], int)
                or value[rotation_key] not in (0, 90, 180, 270)
            ):
                diagnostics.add_unique(
                    "unsupported_constructs",
                    {
                        "resource_path": resource_path,
                        "construct": f"model_application.invalid_{rotation_key}_rotation",
                        "selector_type": selector_type,
                        "selector": selector,
                        "apply_index": apply_index,
                    },
                )
        if "uvlock" in value and not isinstance(value["uvlock"], bool):
            diagnostics.add_unique(
                "unsupported_constructs",
                {
                    "resource_path": resource_path,
                    "construct": "model_application.uvlock_not_boolean",
                    "selector_type": selector_type,
                    "selector": selector,
                    "apply_index": apply_index,
                },
            )
        if "weight" in value and (
            isinstance(value["weight"], bool)
            or not isinstance(value["weight"], int)
            or value["weight"] <= 0
        ):
            diagnostics.add_unique(
                "unsupported_constructs",
                {
                    "resource_path": resource_path,
                    "construct": "model_application.invalid_weight",
                    "selector_type": selector_type,
                    "selector": selector,
                    "apply_index": apply_index,
                },
            )
        return {
            "selector_type": selector_type,
            "selector": selector,
            "apply_index": apply_index,
            "model_id": model_location.identifier,
            "application": value,
        }

    def _resolve_root_model(
        self, root_model_id: str, diagnostics: BlockDiagnostics
    ) -> dict[str, Any]:
        chain: list[ModelRecord] = []
        visited: dict[str, int] = {}
        current = root_model_id
        while current:
            if current in visited:
                cycle = [record.model_id for record in chain[visited[current] :]] + [current]
                diagnostics.add_unique(
                    "parent_cycles",
                    {"root_model_id": root_model_id, "cycle": cycle},
                )
                break
            visited[current] = len(chain)
            model = self._load_model(current, diagnostics)
            if model is None:
                break
            chain.append(model)
            current = model.parent_model_id or ""

        effective_textures: dict[str, Any] = {}
        for model in reversed(chain):
            effective_textures.update(model.textures)
        resolved_texture_bindings: list[dict[str, Any]] = []
        for key in sorted(effective_textures):
            resolved = self._resolve_texture_value(
                effective_textures[key],
                effective_textures,
                diagnostics,
                root_model_id,
                [key],
            )
            resolved_texture_bindings.append(
                {"key": key, "source_value": effective_textures[key], "resolved": resolved}
            )

        effective_elements_model: ModelRecord | None = None
        for model in chain:
            if model.has_elements:
                effective_elements_model = model
                break
        face_bindings = []
        if effective_elements_model is not None and isinstance(
            effective_elements_model.elements, list
        ):
            for element_index, element in enumerate(effective_elements_model.elements):
                if not isinstance(element, dict):
                    continue
                faces = element.get("faces")
                if not isinstance(faces, dict):
                    continue
                for face_name in sorted(faces):
                    face = faces[face_name]
                    if not isinstance(face, dict) or "texture" not in face:
                        continue
                    resolved = self._resolve_texture_value(
                        face["texture"],
                        effective_textures,
                        diagnostics,
                        root_model_id,
                        [],
                    )
                    face_bindings.append(
                        {
                            "element_index": element_index,
                            "face": face_name,
                            "face_metadata": face,
                            "texture_reference": face["texture"],
                            "resolved_texture": resolved,
                        }
                    )

        return {
            "root_model_id": root_model_id,
            "parent_chain": [model.model_id for model in chain],
            "effective_elements_model_id": (
                effective_elements_model.model_id if effective_elements_model else None
            ),
            "effective_texture_bindings": resolved_texture_bindings,
            "face_texture_bindings": face_bindings,
        }

    def _load_model(
        self, model_id: str, diagnostics: BlockDiagnostics
    ) -> ModelRecord | None:
        if model_id in self.model_cache:
            model = self.model_cache[model_id]
            if model is None:
                location = _parse_resource_location(model_id, "model cache id")
                diagnostics.add_unique(
                    "missing_resources",
                    {
                        "kind": "model",
                        "resource_id": model_id,
                        "resource_path": _model_resource_path(location),
                    },
                )
            else:
                for item in model.unsupported_constructs:
                    diagnostics.add_unique("unsupported_constructs", item)
            return model
        location = _parse_resource_location(model_id, "model id")
        resource_path = _model_resource_path(location)
        raw = self._read_archive_resource(resource_path)
        if raw is None:
            self.model_cache[model_id] = None
            diagnostics.add_unique(
                "missing_resources",
                {"kind": "model", "resource_id": model_id, "resource_path": resource_path},
            )
            return None
        document = _decode_json(raw, resource_path)
        if not isinstance(document, dict):
            raise IndexerError(f"model JSON root must be an object: {resource_path}")
        parent = document.get("parent")
        parent_id = None
        if parent is not None:
            if not isinstance(parent, str):
                raise IndexerError(f"model parent must be a resource identifier: {resource_path}")
            parent_id = _parse_resource_location(
                parent, f"{resource_path} parent", default_namespace="minecraft"
            ).identifier
        textures = document.get("textures", {})
        if not isinstance(textures, dict):
            raise IndexerError(f"model textures must be an object: {resource_path}")
        for key, value in textures.items():
            if not isinstance(key, str) or not key:
                raise IndexerError(f"model texture variable key is malformed: {resource_path}")
            if not re.fullmatch(r"[A-Za-z0-9_.-]+", key):
                # Preserve malformed keys as metadata, but do not silently treat them as aliases.
                continue
            if not isinstance(value, str):
                # Keep malformed values in the record, but they make closure incomplete.
                continue
            if value.startswith("#"):
                if not re.fullmatch(r"#[A-Za-z0-9_.-]+", value):
                    raise IndexerError(f"malformed texture variable {value!r} in {resource_path}")
            else:
                _parse_resource_location(
                    value, f"{resource_path} texture {key}", default_namespace="minecraft"
                )
        record = ModelRecord(
            model_id=model_id,
            resource_path=resource_path,
            sha256=hashlib.sha256(raw).hexdigest(),
            parent_model_id=parent_id,
            textures=textures,
            has_elements="elements" in document,
            elements=document.get("elements"),
        )
        allowed = {
            "parent",
            "textures",
            "elements",
            "ambientocclusion",
            "gui_light",
            "display",
            "overrides",
            "credit",
        }
        for key in sorted(set(document) - allowed):
            record.unsupported_constructs.append(
                {"resource_path": resource_path, "construct": f"model.{key}"}
            )
        for key, variable in textures.items():
            if not re.fullmatch(r"[A-Za-z0-9_.-]+", key):
                record.unsupported_constructs.append(
                    {
                        "resource_path": resource_path,
                        "construct": "model.invalid_texture_variable_key",
                        "key": key,
                    }
                )
        if "ambientocclusion" in document and not isinstance(document["ambientocclusion"], bool):
            record.unsupported_constructs.append(
                {"resource_path": resource_path, "construct": "model.ambientocclusion_not_boolean"}
            )
        if "gui_light" in document and document["gui_light"] not in ("front", "side"):
            record.unsupported_constructs.append(
                {"resource_path": resource_path, "construct": "model.invalid_gui_light"}
            )
        self._inspect_model_geometry(record)
        if "overrides" in document and document["overrides"] not in ([], None):
            record.unsupported_constructs.append(
                {"resource_path": resource_path, "construct": "model.overrides"}
            )
        if "overrides" in document and not isinstance(document["overrides"], list):
            record.unsupported_constructs.append(
                {"resource_path": resource_path, "construct": "model.overrides_not_array"}
            )
        self.model_cache[model_id] = record
        self.models_used[model_id] = {
            "model_id": model_id,
            "resource_path": resource_path,
            "sha256": record.sha256,
            "parent_model_id": parent_id,
            "textures": dict(sorted(textures.items())),
            "has_elements": record.has_elements,
            "elements": record.elements,
            "model_metadata": {
                key: document[key]
                for key in ("ambientocclusion", "gui_light", "display", "overrides", "credit")
                if key in document
            },
            "unsupported_constructs": record.unsupported_constructs,
        }
        for item in record.unsupported_constructs:
            diagnostics.add_unique("unsupported_constructs", item)
        return record

    def _inspect_model_geometry(self, model: ModelRecord) -> None:
        if not model.has_elements:
            return
        if not isinstance(model.elements, list):
            model.unsupported_constructs.append(
                {"resource_path": model.resource_path, "construct": "model.elements_not_array"}
            )
            return
        for element_index, element in enumerate(model.elements):
            if not isinstance(element, dict):
                model.unsupported_constructs.append(
                    {
                        "resource_path": model.resource_path,
                        "construct": "element_not_object",
                        "element_index": element_index,
                    }
                )
                continue
            for key in sorted(set(element) - {"from", "to", "rotation", "shade", "faces"}):
                model.unsupported_constructs.append(
                    {
                        "resource_path": model.resource_path,
                        "construct": f"element.{key}",
                        "element_index": element_index,
                    }
                )
            if "shade" in element and not isinstance(element["shade"], bool):
                model.unsupported_constructs.append(
                    {
                        "resource_path": model.resource_path,
                        "construct": "element.shade_not_boolean",
                        "element_index": element_index,
                    }
                )
            if element.get("shade", True) is False:
                model.unsupported_constructs.append(
                    {
                        "resource_path": model.resource_path,
                        "construct": "element.shade_false",
                        "element_index": element_index,
                    }
                )
            faces = element.get("faces")
            if faces is None:
                model.unsupported_constructs.append(
                    {
                        "resource_path": model.resource_path,
                        "construct": "element.missing_faces",
                        "element_index": element_index,
                    }
                )
                continue
            if not isinstance(faces, dict):
                model.unsupported_constructs.append(
                    {
                        "resource_path": model.resource_path,
                        "construct": "element.faces_not_object",
                        "element_index": element_index,
                    }
                )
                continue
            for face_name, face in faces.items():
                if face_name not in {"down", "up", "north", "south", "west", "east"}:
                    model.unsupported_constructs.append(
                        {
                            "resource_path": model.resource_path,
                            "construct": "element.unknown_face",
                            "element_index": element_index,
                            "face": face_name,
                        }
                    )
                if not isinstance(face, dict):
                    model.unsupported_constructs.append(
                        {
                            "resource_path": model.resource_path,
                            "construct": "face_not_object",
                            "element_index": element_index,
                            "face": face_name,
                        }
                    )
                    continue
                if "texture" not in face:
                    model.unsupported_constructs.append(
                        {
                            "resource_path": model.resource_path,
                            "construct": "face.missing_texture",
                            "element_index": element_index,
                            "face": face_name,
                        }
                    )
                allowed_face_keys = {"uv", "texture", "cullface", "rotation", "tintindex"}
                for key in sorted(set(face) - allowed_face_keys):
                    model.unsupported_constructs.append(
                        {
                            "resource_path": model.resource_path,
                            "construct": f"face.{key}",
                            "element_index": element_index,
                            "face": face_name,
                        }
                    )
                if "rotation" in face and (
                    isinstance(face["rotation"], bool)
                    or not isinstance(face["rotation"], int)
                    or face["rotation"] not in (0, 90, 180, 270)
                ):
                    model.unsupported_constructs.append(
                        {
                            "resource_path": model.resource_path,
                            "construct": "face.invalid_rotation",
                            "element_index": element_index,
                            "face": face_name,
                        }
                    )
                if "cullface" in face and face["cullface"] not in {
                    "down", "up", "north", "south", "west", "east"
                }:
                    model.unsupported_constructs.append(
                        {
                            "resource_path": model.resource_path,
                            "construct": "face.invalid_cullface",
                            "element_index": element_index,
                            "face": face_name,
                        }
                    )
                if "tintindex" in face:
                    model.unsupported_constructs.append(
                        {
                            "resource_path": model.resource_path,
                            "construct": "face.tintindex",
                            "element_index": element_index,
                            "face": face_name,
                        }
                    )

    def _resolve_texture_value(
        self,
        value: Any,
        textures: dict[str, Any],
        diagnostics: BlockDiagnostics,
        root_model_id: str,
        chain: list[str],
    ) -> dict[str, Any] | None:
        if not isinstance(value, str) or not value:
            diagnostics.add_unique(
                "texture_variable_errors",
                {
                    "root_model_id": root_model_id,
                    "kind": "invalid_texture_reference",
                    "reference_chain": chain,
                    "value": value,
                },
            )
            return None
        if value.startswith("#"):
            variable = value[1:]
            if not re.fullmatch(r"[A-Za-z0-9_.-]+", variable):
                raise IndexerError(f"malformed texture variable reference: {value!r}")
            if variable in chain:
                diagnostics.add_unique(
                    "texture_variable_errors",
                    {
                        "root_model_id": root_model_id,
                        "kind": "texture_variable_cycle",
                        "reference_chain": chain + [variable],
                    },
                )
                return None
            if variable not in textures:
                diagnostics.add_unique(
                    "texture_variable_errors",
                    {
                        "root_model_id": root_model_id,
                        "kind": "unknown_texture_variable",
                        "reference_chain": chain + [variable],
                    },
                )
                return None
            return self._resolve_texture_value(
                textures[variable], textures, diagnostics, root_model_id, chain + [variable]
            )

        location = _parse_resource_location(
            value, f"texture reference from model {root_model_id}", default_namespace="minecraft"
        )
        texture = self._load_texture(location, diagnostics)
        if texture is None:
            return {
                "texture_id": location.identifier,
                "resource_path": _texture_resource_path(location),
                "texture_variable_chain": chain,
                "material_usage_policy": TEXTURE_MATERIAL_USAGE_POLICY,
                "resolved": False,
            }
        return {
            "texture_id": location.identifier,
            "resource_path": texture["resource_path"],
            "sha256": texture["sha256"],
            "texture_variable_chain": chain,
            "material_usage_policy": TEXTURE_MATERIAL_USAGE_POLICY,
            "resolved": texture["png_signature_valid"],
        }

    def _load_texture(
        self, location: ResourceLocation, diagnostics: BlockDiagnostics
    ) -> dict[str, Any] | None:
        texture_id = location.identifier
        if texture_id in self.texture_cache:
            texture = self.texture_cache[texture_id]
            if texture is None:
                diagnostics.add_unique(
                    "missing_resources",
                    {
                        "kind": "texture",
                        "resource_id": texture_id,
                        "resource_path": _texture_resource_path(location),
                    },
                )
            return texture
        resource_path = _texture_resource_path(location)
        raw = self._read_archive_resource(resource_path)
        if raw is None:
            self.texture_cache[texture_id] = None
            diagnostics.add_unique(
                "missing_resources",
                {"kind": "texture", "resource_id": texture_id, "resource_path": resource_path},
            )
            return None
        signature_valid = raw.startswith(PNG_SIGNATURE)
        if not signature_valid:
            diagnostics.add_unique(
                "unsupported_constructs",
                {
                    "resource_path": resource_path,
                    "construct": "texture_not_png_signature",
                    "texture_id": texture_id,
                },
            )
        texture = {
            "texture_id": texture_id,
            "resource_path": resource_path,
            "sha256": hashlib.sha256(raw).hexdigest(),
            "material_usage_policy": TEXTURE_MATERIAL_USAGE_POLICY,
            "byte_length": len(raw),
            "png_signature_valid": signature_valid,
        }
        self.texture_cache[texture_id] = texture
        self.textures_used[texture_id] = texture
        return texture


def _decode_json(raw: bytes, source_label: str) -> Any:
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError as exc:
        raise IndexerError(f"invalid UTF-8 JSON resource {source_label}: {exc}") from exc

    def object_pairs(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
        result: dict[str, Any] = {}
        for key, value in pairs:
            if key in result:
                raise DuplicateJsonKeyError(
                    f"duplicate JSON object key {key!r} in {source_label}"
                )
            result[key] = value
        return result

    def reject_nonstandard_constant(value: str) -> None:
        raise IndexerError(f"non-standard JSON numeric constant {value!r} in {source_label}")

    try:
        return json.loads(
            text,
            object_pairs_hook=object_pairs,
            parse_constant=reject_nonstandard_constant,
        )
    except DuplicateJsonKeyError:
        raise
    except (json.JSONDecodeError, RecursionError, ValueError) as exc:
        raise IndexerError(f"invalid JSON resource {source_label}: {exc}") from exc


def _parse_resource_location(
    raw: Any, context: str, default_namespace: str | None = None
) -> ResourceLocation:
    if not isinstance(raw, str) or not raw:
        raise IndexerError(f"malformed namespace/path in {context}: {raw!r}")
    if raw.count(":") > 1:
        raise IndexerError(f"malformed namespace/path in {context}: {raw!r}")
    if ":" in raw:
        namespace, path = raw.split(":", 1)
    else:
        if default_namespace is None:
            raise IndexerError(f"namespaced identity required in {context}: {raw!r}")
        namespace, path = default_namespace, raw
    if not namespace or not _NAMESPACE_RE.fullmatch(namespace):
        raise IndexerError(f"malformed namespace in {context}: {raw!r}")
    if (
        not path
        or not _PATH_RE.fullmatch(path)
        or path.startswith("/")
        or path.endswith("/")
        or "//" in path
        or any(part in ("", ".", "..") for part in path.split("/"))
        or path.lower().endswith((".json", ".png"))
    ):
        raise IndexerError(f"malformed resource path in {context}: {raw!r}")
    return ResourceLocation(namespace, path)


def _blockstate_resource_path(location: ResourceLocation) -> str:
    return f"assets/{location.namespace}/blockstates/{location.path}.json"


def _model_resource_path(location: ResourceLocation) -> str:
    return f"assets/{location.namespace}/models/{location.path}.json"


def _texture_resource_path(location: ResourceLocation) -> str:
    return f"assets/{location.namespace}/textures/{location.path}.png"


def _validate_archive_path(name: str) -> None:
    if (
        not name
        or "\x00" in name
        or "\\" in name
        or any(char in name for char in (":", "<", ">", "|", "?", "*", '"'))
        or name.startswith("/")
        or any(ord(char) < 32 or ord(char) == 127 for char in name)
    ):
        raise IndexerError(f"unsafe ZIP entry path: {name!r}")
    path_text = name[:-1] if name.endswith("/") else name
    parts = path_text.split("/")
    if not path_text or any(part in ("", ".", "..") for part in parts):
        raise IndexerError(f"unsafe ZIP entry path: {name!r}")


def _git_blob_sha1(raw: bytes) -> str:
    header = b"blob " + str(len(raw)).encode("ascii") + b"\0"
    return hashlib.sha1(header + raw).hexdigest()


def deterministic_json_bytes(value: Any) -> bytes:
    return (
        json.dumps(value, ensure_ascii=False, sort_keys=True, indent=2, separators=(",", ": "))
        + "\n"
    ).encode("utf-8")


def _resolve_cli_path(root: Path, value: str) -> Path:
    path = Path(value)
    return path if path.is_absolute() else root / path


def _validate_output_root(project_root: Path, output_root: Path) -> Path:
    root = project_root.resolve()
    allowed = (root / DEFAULT_OUTPUT_RELATIVE).resolve()
    selected = output_root.resolve()
    try:
        allowed.relative_to(root)
    except ValueError as exc:
        raise IndexerError(
            f"target/voxel-catalogue-reference resolves outside project root: {allowed}"
        ) from exc
    try:
        selected.relative_to(allowed)
    except ValueError as exc:
        raise IndexerError(
            f"output root must remain under {allowed}; refusing write to {selected}"
        ) from exc
    return selected


def _render_report(manifest: dict[str, Any], output_path: Path, mode: str) -> str:
    coverage = manifest["coverage"]
    closure_status = coverage["closure_status_counts"]
    catalogue_statuses = coverage["catalogue_status_counts"]
    source_identity_statuses = coverage["source_identity_status_counts"]
    lines = [
        f"mode: {mode}",
        f"manifest: {output_path}",
        f"catalogue entries: {coverage['catalogue_entry_count']}",
        f"source identities: {coverage['source_identity_count']}",
        "source closure: "
        f"complete={closure_status['complete']} incomplete={closure_status['incomplete']}",
        "catalogue status counts (all entries; not admission):",
    ]
    lines.extend(f"  {status}: {count}" for status, count in catalogue_statuses.items())
    lines.append("source identity status counts (source subset):")
    lines.extend(f"  {status}: {count}" for status, count in source_identity_statuses.items())
    lines.append("admission/eligibility/runtime support: not evaluated")
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description=(
            "Index source-supported Minecraft 1.19.2 blockstate/model/texture closures. "
            "The report does not evaluate candidate admission or runtime behavior."
        )
    )
    parser.add_argument("--project-root", type=Path, default=Path.cwd())
    parser.add_argument(
        "--jar", type=Path, required=True, help="hash-pinned Minecraft 1.19.2 client JAR"
    )
    parser.add_argument("--catalogue", default=DEFAULT_CATALOGUE, help="schema-v4 catalogue path")
    parser.add_argument(
        "--output-root",
        default=DEFAULT_OUTPUT_RELATIVE,
        help="must be below target/voxel-catalogue-reference",
    )
    parser.add_argument("--manifest-name", default=DEFAULT_MANIFEST_NAME)
    parser.add_argument(
        "--check",
        action="store_true",
        help="compare generated bytes to the existing manifest; do not write",
    )
    parser.add_argument("--dry-run", action="store_true", help="build and report without writing")
    args = parser.parse_args(argv)

    try:
        root = args.project_root.resolve()
        catalogue_path = _resolve_cli_path(root, args.catalogue)
        jar_path = _resolve_cli_path(root, str(args.jar))
        output_root = _validate_output_root(root, _resolve_cli_path(root, args.output_root))
        if (
            not args.manifest_name
            or Path(args.manifest_name).name != args.manifest_name
            or args.manifest_name in (".", "..")
            or not args.manifest_name.endswith(".json")
        ):
            raise IndexerError("manifest-name must be a plain .json filename")
        if args.check and args.dry_run:
            raise IndexerError("--check and --dry-run are mutually exclusive")
        output_path = (output_root / args.manifest_name).resolve()
        try:
            output_path.relative_to((root / DEFAULT_OUTPUT_RELATIVE).resolve())
        except ValueError as exc:
            raise IndexerError(
                "manifest path resolves outside target/voxel-catalogue-reference"
            ) from exc
        indexer = MinecraftBlockModelClosureIndexer(root, jar_path, catalogue_path)
        manifest = indexer.build()
        output_bytes = deterministic_json_bytes(manifest)

        if args.check:
            if not output_path.is_file():
                raise IndexerError(f"--check failed: manifest does not exist: {output_path}")
            existing = output_path.read_bytes()
            if existing != output_bytes:
                raise IndexerError(f"--check failed: manifest differs: {output_path}")
            mode = "check: identical"
        elif args.dry_run:
            mode = "dry-run: no files written"
        else:
            output_root.mkdir(parents=True, exist_ok=True)
            output_path.write_bytes(output_bytes)
            mode = "written"
        print(_render_report(manifest, output_path, mode))
        print(f"manifest bytes: {len(output_bytes)}")
        return 0
    except (IndexerError, OSError, zipfile.BadZipFile) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
