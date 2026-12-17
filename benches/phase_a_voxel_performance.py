#!/usr/bin/env python3
"""Validate captured P1-27 benchmark output against approved budgets.

This is a result checker, not a workload runner. Invoke it only after a separately approved
benchmark run. Missing evidence or unapproved timing thresholds fail closed.
"""

from __future__ import annotations

import argparse
import json
import math
import sys
from pathlib import Path
from typing import Any


def load_json(path: Path) -> dict[str, Any]:
    with path.open("r", encoding="utf-8") as stream:
        value = json.load(stream)
    if not isinstance(value, dict):
        raise ValueError(f"{path} must contain a JSON object")
    return value


def read_path(document: dict[str, Any], dotted_path: str) -> Any:
    current: Any = document
    for segment in dotted_path.split("."):
        if not isinstance(current, dict) or segment not in current:
            return None
        current = current[segment]
    return current


def valid_number(value: Any) -> bool:
    return (
        isinstance(value, (int, float))
        and not isinstance(value, bool)
        and math.isfinite(value)
        and value >= 0
    )


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("result", type=Path, help="captured benchmark result JSON")
    parser.add_argument(
        "--budgets",
        type=Path,
        default=Path(__file__).with_name("phase_a_voxel_performance_budgets.json"),
    )
    args = parser.parse_args()

    try:
        result = load_json(args.result)
        budgets = load_json(args.budgets)
    except (OSError, json.JSONDecodeError, ValueError) as error:
        print(f"INVALID_INPUT: {error}", file=sys.stderr)
        return 2

    failures: list[str] = []
    blocked: list[str] = []

    if result.get("schema_version") != 1:
        failures.append("result.schema_version must equal 1")

    for field in budgets.get("environment_required", []):
        value = read_path(result, f"environment.{field}")
        if value is None or value == "":
            blocked.append(f"missing environment.{field}")

    for field, policy in budgets.get("structural_budgets", {}).items():
        actual = read_path(result, f"structural.{field}")
        if actual is None:
            blocked.append(f"missing structural.{field}")
            continue

        expected = policy.get("value")
        operator = policy.get("operator")
        if isinstance(expected, str) and expected.startswith("configured_"):
            expected = read_path(result, f"limits.{expected}")
            if expected is None:
                blocked.append(f"missing limits.{policy.get('value')}")
                continue

        try:
            passed = actual == expected if operator == "eq" else actual <= expected if operator == "lte" else False
        except TypeError:
            passed = False
        if not passed:
            failures.append(f"structural.{field}={actual!r} violates {operator} {expected!r}")

    timing_budgets = budgets.get("approval", {}).get("timing_budget_values_ns")
    if not isinstance(timing_budgets, dict):
        timing_budgets = {}
        blocked.append("timing budgets have not been approved from a measured baseline")

    for metric in budgets.get("timing_metrics_required_ns", []):
        actual = read_path(result, f"timings_ns.{metric}")
        if not valid_number(actual):
            blocked.append(f"missing or invalid timings_ns.{metric}")
            continue
        approved = timing_budgets.get(metric)
        if not valid_number(approved) or approved <= 0:
            blocked.append(f"no approved positive timing budget for {metric}")
        elif actual > approved:
            failures.append(f"timings_ns.{metric}={actual} exceeds approved {approved}")

    for metric in budgets.get("memory_metrics_required_bytes", []):
        if not valid_number(read_path(result, f"memory_bytes.{metric}")):
            blocked.append(f"missing or invalid memory_bytes.{metric}")

    for metric in budgets.get("throughput_metrics_required", []):
        if not valid_number(read_path(result, f"throughput.{metric}")):
            blocked.append(f"missing or invalid throughput.{metric}")

    for message in failures:
        print(f"FAIL: {message}")
    for message in blocked:
        print(f"BLOCKED: {message}")

    if failures:
        return 1
    if blocked:
        print("NOT_ACCEPTED: benchmark evidence or approved thresholds are incomplete")
        return 2

    print("ACCEPTED: all structural and approved performance budgets passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
