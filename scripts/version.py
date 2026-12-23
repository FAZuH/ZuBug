#!/usr/bin/env python3
"""Workspace version bump and guard helpers (stdlib only)."""

from __future__ import annotations

import argparse
import collections
import copy
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

import tomllib

WORKSPACE_TOML = "Cargo.toml"
ROOT_LOCK = "Cargo.lock"
TEAR_TOML = "crates/cli/tear-model/Cargo.toml"
TEAR_LOCK = "crates/cli/tear-model/Cargo.lock"
TEAR_REQUIRED_PACKAGE = "zb-core"
ALLOWLIST = {WORKSPACE_TOML, ROOT_LOCK, TEAR_LOCK, "CHANGELOG.md"}
SEMVER_RE = re.compile(r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$")


class VersionError(Exception):
    pass


def _fail(message: str):
    raise VersionError(message)


def _read_text(path: Path, label: str | None = None) -> str:
    try:
        return path.read_text(encoding="utf-8")
    except FileNotFoundError:
        _fail(f"missing file: {label or path}")
    except OSError as error:
        _fail(f"cannot read {label or path}: {error}")


def _read_toml(path: Path) -> dict:
    try:
        with path.open("rb") as handle:
            return tomllib.load(handle)
    except FileNotFoundError:
        _fail(f"missing file: {path}")
    except OSError as error:
        _fail(f"cannot read {path}: {error}")
    except tomllib.TOMLDecodeError as error:
        _fail(f"invalid TOML in {path}: {error}")


def _load_toml_text(text: str, label: str) -> dict:
    try:
        return tomllib.loads(text)
    except tomllib.TOMLDecodeError as error:
        _fail(f"invalid TOML in {label}: {error}")


def _workspace_version_from_data(data: dict, label: str) -> str:
    workspace = data.get("workspace")
    package = workspace.get("package") if isinstance(workspace, dict) else None
    version = package.get("version") if isinstance(package, dict) else None
    if not isinstance(version, str) or not SEMVER_RE.fullmatch(version):
        _fail(f"{label}: [workspace.package].version is missing or not semver")
    return version


def workspace_version(root: Path) -> str:
    return _workspace_version_from_data(_read_toml(root / WORKSPACE_TOML), WORKSPACE_TOML)


def workspace_members(root: Path) -> list[str]:
    data = _read_toml(root / WORKSPACE_TOML)
    workspace = data.get("workspace")
    members = workspace.get("members") if isinstance(workspace, dict) else None
    if not isinstance(members, list) or not all(isinstance(member, str) for member in members):
        _fail(f"{WORKSPACE_TOML}: [workspace].members is missing or invalid")
    names: list[str] = []
    seen: set[str] = set()
    for member in members:
        member_toml = root / member / "Cargo.toml"
        member_data = _read_toml(member_toml)
        package = member_data.get("package")
        name = package.get("name") if isinstance(package, dict) else None
        if not isinstance(name, str) or not name:
            _fail(f"{member}/Cargo.toml: [package].name is missing")
        if name in seen:
            _fail(f"{member}/Cargo.toml: duplicate workspace package name {name}")
        seen.add(name)
        names.append(name)
    return names


def _lock_packages(data: dict, label: str) -> list[dict]:
    packages = data.get("package")
    if not isinstance(packages, list) or not all(
        isinstance(pkg, dict)
        and isinstance(pkg.get("name"), str)
        and isinstance(pkg.get("version"), str)
        for pkg in packages
    ):
        _fail(f"{label}: missing or invalid [[package]] entries")
    return packages


def _split_ending(line: str) -> tuple[str, str]:
    ending = ""
    body = line
    if body.endswith("\n"):
        body = body[:-1]
        ending = "\n"
    if body.endswith("\r"):
        body = body[:-1]
        ending = "\r" + ending
    return body, ending


def _split_lock_blocks(text: str) -> list[tuple[str | None, list[str]]]:
    lines = text.splitlines(keepends=True)
    blocks: list[tuple[str | None, list[str]]] = []
    current_kind: str | None = None
    current: list[str] = []
    for line in lines:
        stripped = line.strip()
        if line.startswith("[") and stripped.startswith("["):
            if current:
                blocks.append((current_kind, current))
                current = []
            current_kind = "package" if stripped == "[[package]]" else "other"
            current.append(line)
            continue
        current.append(line)
    if current:
        blocks.append((current_kind, current))
    return blocks


def _replace_lock_versions(text: str, targets: dict[str, str], label: str) -> str:
    blocks = _split_lock_blocks(text)
    out_lines: list[str] = []
    updated = 0
    for kind, lines in blocks:
        if kind != "package":
            out_lines.extend(lines)
            continue
        name = None
        for line in lines:
            body, _ = _split_ending(line)
            match = re.match(r'^\s*name\s*=\s*"([^"]+)"\s*$', body)
            if match:
                name = match.group(1)
                break
        replaced = False
        for line in lines:
            body, ending = _split_ending(line)
            if name in targets and not replaced:
                match = re.match(r'^(\s*version\s*=\s*")([^"]*)(".*)$', body)
                if match:
                    body = f"{match.group(1)}{targets[name]}{match.group(3)}"
                    replaced = True
                    updated += 1
            out_lines.append(body + ending)
        if name in targets and not replaced:
            _fail(f"{label}: package {name!r} has no version line")
    if updated == 0:
        _fail(f"{label}: no target package entries found")
    return "".join(out_lines)


def _replace_workspace_version(text: str, new_version: str, label: str) -> str:
    lines = text.splitlines(keepends=True)
    out_lines: list[str] = []
    in_section = False
    replaced = False
    for line in lines:
        body, ending = _split_ending(line)
        stripped = body.strip()
        if stripped.startswith("["):
            in_section = bool(re.fullmatch(r"\[workspace\.package\]\s*(?:#.*)?", stripped))
            out_lines.append(body + ending)
            continue
        if in_section and not replaced:
            match = re.match(r'^(\s*version\s*=\s*")([^"]*)(".*)$', body)
            if match:
                body = f"{match.group(1)}{new_version}{match.group(3)}"
                replaced = True
        out_lines.append(body + ending)
    if not replaced:
        _fail(f"{label}: missing version key under [workspace.package]")
    return "".join(out_lines)


def _validate_lock_update(
    before_pkgs: list[dict],
    after_pkgs: list[dict],
    targets: dict[str, str],
    new_version: str,
    label: str,
) -> None:
    if len(before_pkgs) != len(after_pkgs):
        _fail(f"{label}: package entry count changed ({len(before_pkgs)} -> {len(after_pkgs)})")
    for before, after in zip(before_pkgs, after_pkgs):
        expected = copy.deepcopy(before)
        if expected["name"] in targets:
            expected["version"] = new_version
        if after != expected:
            fields = sorted(
                key
                for key in set(before) | set(after)
                if before.get(key) != after.get(key)
            )
            _fail(
                f"{label}: package {before.get('name')!r} changed unexpectedly"
                f" (fields: {', '.join(fields)})"
            )


def bump(root: Path, new_version: str) -> str:
    if not SEMVER_RE.fullmatch(new_version):
        _fail(f"version {new_version!r} is not semver X.Y.Z")

    toml_path = root / WORKSPACE_TOML
    toml_text = _read_text(toml_path)
    before_data = _load_toml_text(toml_text, WORKSPACE_TOML)
    old_version = _workspace_version_from_data(before_data, WORKSPACE_TOML)
    members = workspace_members(root)

    root_lock_path = root / ROOT_LOCK
    tear_lock_path = root / TEAR_LOCK
    root_lock_text = _read_text(root_lock_path)
    tear_lock_text = _read_text(tear_lock_path)
    root_before = _lock_packages(_load_toml_text(root_lock_text, ROOT_LOCK), ROOT_LOCK)
    tear_before = _lock_packages(_load_toml_text(tear_lock_text, TEAR_LOCK), TEAR_LOCK)

    root_names = {pkg["name"] for pkg in root_before}
    missing = [name for name in members if name not in root_names]
    if missing:
        _fail(f"{ROOT_LOCK}: missing workspace package entries: {', '.join(missing)}")
    tear_names = {pkg["name"] for pkg in tear_before}
    if TEAR_REQUIRED_PACKAGE not in tear_names:
        _fail(f"{TEAR_LOCK}: missing {TEAR_REQUIRED_PACKAGE} workspace entry")

    new_toml_text = _replace_workspace_version(toml_text, new_version, WORKSPACE_TOML)
    after_data = _load_toml_text(new_toml_text, WORKSPACE_TOML)
    expected_data = copy.deepcopy(before_data)
    expected_data["workspace"]["package"]["version"] = new_version
    if after_data != expected_data:
        _fail(f"{WORKSPACE_TOML}: workspace version edit changed unexpected fields")

    root_targets = {name: new_version for name in members}
    tear_target_names = (set(members) | {TEAR_REQUIRED_PACKAGE}) & tear_names
    tear_targets = {name: new_version for name in tear_target_names}

    new_root_text = _replace_lock_versions(root_lock_text, root_targets, ROOT_LOCK)
    new_tear_text = _replace_lock_versions(tear_lock_text, tear_targets, TEAR_LOCK)
    root_after = _lock_packages(_load_toml_text(new_root_text, ROOT_LOCK), ROOT_LOCK)
    tear_after = _lock_packages(_load_toml_text(new_tear_text, TEAR_LOCK), TEAR_LOCK)

    _validate_lock_update(root_before, root_after, root_targets, new_version, ROOT_LOCK)
    _validate_lock_update(tear_before, tear_after, tear_targets, new_version, TEAR_LOCK)

    toml_path.write_text(new_toml_text, encoding="utf-8")
    root_lock_path.write_text(new_root_text, encoding="utf-8")
    tear_lock_path.write_text(new_tear_text, encoding="utf-8")
    return old_version


def _tracked_files(root: Path) -> list[str]:
    result = subprocess.run(
        ["git", "ls-files", "-z"],
        cwd=root,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    if result.returncode != 0:
        _fail(f"git ls-files failed: {result.stderr.decode('utf-8', 'replace').strip()}")
    return [part.decode("utf-8") for part in result.stdout.split(b"\0") if part]


def _version_file_allowlist(root: Path) -> set[str]:
    path = root / ".github" / "version-files"
    try:
        content = path.read_text(encoding="utf-8")
    except FileNotFoundError:
        return set()
    allowed: set[str] = set()
    for raw in content.splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        candidate = Path(line)
        if candidate.is_absolute():
            continue
        normalized = os.path.normpath(line).replace(os.sep, "/")
        if normalized == ".." or normalized.startswith("../"):
            continue
        allowed.add(normalized)
    return allowed


def literal_errors(root: Path, version: str) -> list[str]:
    pattern = re.compile(r"(?<![0-9.])" + re.escape(version) + r"(?![0-9]|\.[0-9])")
    errors: list[str] = []
    allowed = set(ALLOWLIST) | {"manifest.json"} | _version_file_allowlist(root)
    for rel in _tracked_files(root):
        normalized = rel.replace(os.sep, "/")
        if normalized in allowed or normalized.startswith(".scratch/"):
            continue
        path = root / rel
        if not path.is_file():
            continue
        try:
            raw = path.read_bytes()
        except OSError as error:
            errors.append(f"{normalized}: cannot read: {error}")
            continue
        try:
            text = raw.decode("utf-8")
        except UnicodeDecodeError:
            continue
        for lineno, line in enumerate(text.splitlines(), 1):
            if pattern.search(line):
                errors.append(f"{normalized}:{lineno}: version literal {version!r}")
    return errors


def _check_lock_file(
    root: Path,
    rel: str,
    version: str,
    members: list[str],
    required: list[str],
    errors: list[str],
) -> None:
    path = root / rel
    if not path.is_file():
        errors.append(f"{rel}: missing lockfile")
        return
    try:
        text = path.read_text(encoding="utf-8")
        packages = _lock_packages(_load_toml_text(text, rel), rel)
    except (OSError, VersionError) as error:
        errors.append(str(error))
        return
    names = {pkg["name"] for pkg in packages}
    for name in required:
        if name not in names:
            errors.append(f"{rel}: missing workspace package entry {name!r}")
    for pkg in packages:
        name = pkg["name"]
        if name in members or name.startswith("zb-"):
            if pkg["version"] != version:
                errors.append(
                    f"{rel}: package {name!r} version {pkg['version']!r}"
                    f" != workspace version {version!r}"
                )


def _git_show(root: Path, base: str, rel: str) -> str:
    result = subprocess.run(
        ["git", "show", f"{base}:{rel}"],
        cwd=root,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    if result.returncode != 0:
        detail = result.stderr.decode("utf-8", "replace").strip()
        _fail(f"base {base}: cannot read {rel}: {detail}")
    return result.stdout.decode("utf-8")


def _normalize_base(base: str | None) -> str | None:
    if base is None:
        return None
    value = base.strip()
    if not value or re.fullmatch(r"0+", value):
        return None
    return value


def _canonical_package(pkg: dict) -> str:
    return json.dumps(pkg, sort_keys=True, separators=(",", ":"))


def _lock_diff_errors(
    root: Path,
    base: str | None,
    head_version: str,
    members: list[str],
) -> list[str]:
    errors: list[str] = []
    base_ref = _normalize_base(base)
    if base_ref is None:
        return errors
    try:
        base_toml = _git_show(root, base_ref, WORKSPACE_TOML)
        base_data = _load_toml_text(base_toml, f"{base_ref}:{WORKSPACE_TOML}")
        base_version = _workspace_version_from_data(base_data, f"{base_ref}:{WORKSPACE_TOML}")
    except VersionError as error:
        errors.append(str(error))
        return errors
    if base_version == head_version:
        return errors

    for rel in (ROOT_LOCK, TEAR_LOCK):
        try:
            base_text = _git_show(root, base_ref, rel)
            base_pkgs = _lock_packages(
                _load_toml_text(base_text, f"{base_ref}:{rel}"),
                f"{base_ref}:{rel}",
            )
            head_path = root / rel
            head_text = _read_text(head_path, rel)
            head_pkgs = _lock_packages(_load_toml_text(head_text, rel), rel)
        except VersionError as error:
            errors.append(str(error))
            continue

        for pkg in base_pkgs:
            name = pkg["name"]
            if name in members or name.startswith("zb-"):
                if pkg["version"] != base_version:
                    errors.append(
                        f"{base_ref}:{rel}: package {name!r} version {pkg['version']!r}"
                        f" != base workspace version {base_version!r}"
                    )

        for pkg in head_pkgs:
            name = pkg["name"]
            if name.startswith("zb-") and pkg["version"] != head_version:
                errors.append(
                    f"{rel}: package {name!r} version {pkg['version']!r}"
                    f" != head workspace version {head_version!r}"
                )

        base_non_zb = collections.Counter(
            _canonical_package(pkg) for pkg in base_pkgs if not pkg["name"].startswith("zb-")
        )
        head_non_zb = collections.Counter(
            _canonical_package(pkg) for pkg in head_pkgs if not pkg["name"].startswith("zb-")
        )
        if base_non_zb != head_non_zb:
            changed = set()
            for canonical in (base_non_zb - head_non_zb) + (head_non_zb - base_non_zb):
                changed.add(json.loads(canonical)["name"])
            errors.append(
                f"{rel}: non-workspace lock entries changed between base {base_version}"
                f" and head {head_version}: {', '.join(sorted(changed))}"
            )

        base_names = {pkg["name"] for pkg in base_pkgs}
        head_names = {pkg["name"] for pkg in head_pkgs}
        for name in sorted(base_names ^ head_names):
            if not name.startswith("zb-"):
                errors.append(f"{rel}: package entry {name!r} added/removed between base and head")
            elif name in head_names:
                entries = [pkg for pkg in head_pkgs if pkg["name"] == name]
                if any(pkg["version"] != head_version for pkg in entries):
                    errors.append(
                        f"{rel}: added package {name!r} is not at head version {head_version!r}"
                    )
    return errors


def check(root: Path, base: str | None = None) -> tuple[str, list[str]]:
    version = workspace_version(root)
    members = workspace_members(root)
    errors = literal_errors(root, version)
    _check_lock_file(root, ROOT_LOCK, version, members, members, errors)
    _check_lock_file(root, TEAR_LOCK, version, members, [TEAR_REQUIRED_PACKAGE], errors)
    errors.extend(_lock_diff_errors(root, base, version, members))
    return version, errors


def _v(*parts: int) -> str:
    return ".".join(str(part) for part in parts)


def _write(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


def _git(root: Path, *args: str) -> str:
    result = subprocess.run(
        ["git", *args],
        cwd=root,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    if result.returncode != 0:
        raise AssertionError(f"git {' '.join(args)} failed: {result.stderr.strip()}")
    return result.stdout.strip()


def _run_cli(root: Path, *args: str) -> subprocess.CompletedProcess:
    script = str(Path(__file__).resolve())
    return subprocess.run(
        [sys.executable, script, *args],
        cwd=root,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )


def _expect(condition: bool, message: str) -> None:
    if not condition:
        raise AssertionError(message)


def _build_fixture(root: Path, version: str) -> None:
    _write(
        root / WORKSPACE_TOML,
        f"""[workspace]
members = ["crates/core", "crates/cli"]
resolver = "2"

[workspace.package]
version = "{version}"
""",
    )
    _write(
        root / "crates/core/Cargo.toml",
        """[package]
name = "zb-core"
version.workspace = true
edition = "2021"
""",
    )
    _write(
        root / "crates/cli/Cargo.toml",
        """[package]
name = "zb-cli"
version.workspace = true
edition = "2021"
""",
    )
    _write(
        root / TEAR_TOML,
        """[package]
name = "tear-model-zb"
version = "0.1.0"
edition = "2021"

[dependencies]
zb-core = { path = "../../core" }
""",
    )
    checksum = "a" * 64
    external_version = _v(0, 4, 0)
    _write(
        root / ROOT_LOCK,
        f"""# This file is automatically @generated by Cargo.
# It is not intended for manual editing.
version = 4

[[package]]
name = "cc"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "{checksum}"

[[package]]
name = "winapi-i686-pc-windows-gnu"
version = "{external_version}"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "{checksum}"

[[package]]
name = "zb-cli"
version = "{version}"
dependencies = [
 "zb-core",
]

[[package]]
name = "zb-core"
version = "{version}"
dependencies = [
 "cc",
]
""",
    )
    _write(
        root / TEAR_LOCK,
        f"""# This file is automatically @generated by Cargo.
# It is not intended for manual editing.
version = 4

[[package]]
name = "cc"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "{checksum}"

[[package]]
name = "tear-model-zb"
version = "0.1.0"
dependencies = [
 "zb-core",
]

[[package]]
name = "zb-core"
version = "{version}"
dependencies = [
 "cc",
]
""",
    )
    _write(root / "CHANGELOG.md", f"## [{version}] - fixture\n")
    _write(root / "README.md", "fixture repo\n")
    _git(root, "init", "-q")
    _git(root, "add", "-A")
    _git(
        root,
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.test",
        "commit",
        "-qm",
        "init",
    )


def _commit_all(root: Path, message: str) -> None:
    _git(root, "add", "-A")
    _git(
        root,
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.test",
        "commit",
        "-qm",
        message,
    )


def _lock_entries(lock_path: Path) -> list[dict]:
    return _lock_packages(_load_toml_text(_read_text(lock_path), str(lock_path)), str(lock_path))


def _self_test_cases() -> None:
    old = _v(9, 8, 7)
    new = _v(9, 8, 8)
    with tempfile.TemporaryDirectory(prefix="zb-version-selftest-") as tmp:
        tmp_root = Path(tmp)

        # zb-only bump and version parse pass.
        root = tmp_root / "bump"
        _build_fixture(root, old)
        base_sha = _git(root, "rev-parse", "HEAD")
        root_before = _lock_entries(root / ROOT_LOCK)
        tear_before = _lock_entries(root / TEAR_LOCK)
        root_lines_before = _read_text(root / ROOT_LOCK).splitlines()
        tear_lines_before = _read_text(root / TEAR_LOCK).splitlines()

        result = _run_cli(root, "bump", new)
        _expect(result.returncode == 0, f"bump failed: {result.stderr.strip()}")
        _expect(workspace_version(root) == new, "workspace version not updated")
        root_after = _lock_entries(root / ROOT_LOCK)
        tear_after = _lock_entries(root / TEAR_LOCK)
        _expect(
            [p for p in root_before if not p["name"].startswith("zb-")]
            == [p for p in root_after if not p["name"].startswith("zb-")],
            "root lock non-workspace entries moved",
        )
        _expect(
            [p for p in tear_before if not p["name"].startswith("zb-")]
            == [p for p in tear_after if not p["name"].startswith("zb-")],
            "tear lock non-workspace entries moved",
        )
        _expect(
            {p["name"]: p["version"] for p in root_after if p["name"].startswith("zb-")}
            == {"zb-cli": new, "zb-core": new},
            "root lock workspace versions not bumped",
        )
        _expect(
            {p["name"]: p["version"] for p in tear_after if p["name"].startswith("zb-")}
            == {"zb-core": new},
            "tear lock workspace version not bumped",
        )
        _expect(
            [p["version"] for p in tear_after if p["name"] == "tear-model-zb"] == ["0.1.0"],
            "non-workspace tear-model package was touched",
        )
        root_changed = [
            (before, after)
            for before, after in zip(root_lines_before, _read_text(root / ROOT_LOCK).splitlines())
            if before != after
        ]
        _expect(
            len(root_changed) == 2
            and all(before == f'version = "{old}"' and after == f'version = "{new}"' for before, after in root_changed),
            "root lock formatting or line set changed outside versions",
        )
        tear_changed = [
            (before, after)
            for before, after in zip(tear_lines_before, _read_text(root / TEAR_LOCK).splitlines())
            if before != after
        ]
        _expect(
            len(tear_changed) == 1
            and tear_changed[0] == (f'version = "{old}"', f'version = "{new}"'),
            "tear lock formatting or line set changed outside version",
        )

        result = _run_cli(root, "check")
        _expect(result.returncode == 0, f"check failed after bump: {result.stderr.strip()}")
        result = _run_cli(root, "check", "--base", base_sha)
        _expect(result.returncode == 0, f"base check failed after bump: {result.stderr.strip()}")
        _commit_all(root, "bump")
        result = _run_cli(root, "bump", "not-a-version")
        _expect(result.returncode != 0, "invalid semver bump must fail")

        # Stale literal red; boundary and allowlist pass.
        root = tmp_root / "literal"
        _build_fixture(root, old)
        _write(root / "README.md", f"uses {old}\n")
        _git(root, "add", "README.md")
        result = _run_cli(root, "check")
        _expect(result.returncode != 0, "stale literal must fail")
        _expect("README.md:1" in result.stderr, f"stale literal path missing: {result.stderr.strip()}")

        _write(root / "README.md", f"uses {old}.\n")
        _git(root, "add", "README.md")
        result = _run_cli(root, "check")
        _expect(result.returncode != 0, "literal followed by sentence period must fail")
        _expect("README.md:1" in result.stderr, f"period literal path missing: {result.stderr.strip()}")

        _write(root / "README.md", f"unrelated 1.{old} tail\n")
        _git(root, "add", "README.md")
        result = _run_cli(root, "check")
        _expect(result.returncode == 0, f"boundary match falsely flagged: {result.stderr.strip()}")

        _write(root / ".github/version-files", "listed.md\nmanifest.json\n")
        _write(root / "listed.md", f"version {old} # x-release-version\n")
        _write(root / "manifest.json", f'{{"version": "{old}"}}\n')
        _git(root, "add", ".github/version-files", "listed.md", "manifest.json")
        result = _run_cli(root, "check")
        _expect(
            result.returncode == 0,
            f"version-files and manifest literals should be allowed: {result.stderr.strip()}",
        )

        # External dependency lock move red.
        root = tmp_root / "external"
        _build_fixture(root, old)
        base_sha = _git(root, "rev-parse", "HEAD")
        result = _run_cli(root, "bump", new)
        _expect(result.returncode == 0, f"external fixture bump failed: {result.stderr.strip()}")
        lock_text = _read_text(root / ROOT_LOCK)
        lock_text = lock_text.replace(
            f'name = "cc"\nversion = "1.0.0"',
            f'name = "cc"\nversion = "1.1.0"',
            1,
        )
        _write(root / ROOT_LOCK, lock_text)
        result = _run_cli(root, "check")
        _expect(result.returncode == 0, f"invariant check should ignore external version: {result.stderr.strip()}")
        _commit_all(root, "move cc")
        for skipped_base in ("", "0" * 40):
            result = _run_cli(root, "check", "--base", skipped_base)
            _expect(
                result.returncode == 0,
                f"base {skipped_base!r} should skip lock diff: {result.stderr.strip()}",
            )
        result = _run_cli(root, "check", "--base", base_sha)
        _expect(result.returncode != 0, "external lock move must fail base check")
        _expect("cc" in result.stderr and "non-workspace" in result.stderr, f"external move detail missing: {result.stderr.strip()}")

        # Missing tear lock package red.
        root = tmp_root / "missing-tear-zb"
        _build_fixture(root, old)
        tear_text = _read_text(root / TEAR_LOCK)
        tear_text = re.sub(
            r'\[\[package\]\]\nname = "zb-core"\nversion = "[^"]*"\ndependencies = \[\n "cc",\n\]\n?',
            "",
            tear_text,
        )
        _expect('name = "zb-core"' not in tear_text, "fixture tear removal failed")
        _write(root / TEAR_LOCK, tear_text)
        _commit_all(root, "remove tear zb-core")
        result = _run_cli(root, "bump", new)
        _expect(result.returncode != 0, "bump must fail when tear lock lacks zb-core")
        result = _run_cli(root, "check")
        _expect(result.returncode != 0, "check must fail when tear lock lacks zb-core")

        # Missing tear lock file red.
        root = tmp_root / "missing-tear-file"
        _build_fixture(root, old)
        (root / TEAR_LOCK).unlink()
        result = _run_cli(root, "bump", new)
        _expect(result.returncode != 0, "bump must fail when tear lock file is missing")

        # Stale tear zb version red.
        root = tmp_root / "stale-tear-zb"
        _build_fixture(root, old)
        stale = _v(9, 8, 6)
        tear_text = _read_text(root / TEAR_LOCK).replace(
            f'name = "zb-core"\nversion = "{old}"',
            f'name = "zb-core"\nversion = "{stale}"',
            1,
        )
        _write(root / TEAR_LOCK, tear_text)
        result = _run_cli(root, "check")
        _expect(result.returncode != 0, "stale tear zb-core version must fail check")
        _expect("zb-core" in result.stderr, f"stale tear detail missing: {result.stderr.strip()}")

        # Missing root workspace entry red.
        root = tmp_root / "missing-root-zb"
        _build_fixture(root, old)
        root_text = _read_text(root / ROOT_LOCK)
        root_text = re.sub(
            r'\[\[package\]\]\nname = "zb-cli"\nversion = "[^"]*"\ndependencies = \[\n "zb-core",\n\]\n?',
            "",
            root_text,
        )
        _write(root / ROOT_LOCK, root_text)
        result = _run_cli(root, "bump", new)
        _expect(result.returncode != 0, "bump must fail when root lock lacks a workspace member")
        _expect("zb-cli" in result.stderr, f"missing workspace entry detail missing: {result.stderr.strip()}")

    repo = Path.cwd()
    if (repo / WORKSPACE_TOML).is_file():
        version = workspace_version(repo)
        own = Path(__file__).resolve().read_text(encoding="utf-8")
        _expect(version not in own, "scripts/version.py embeds the workspace version literal")


def self_test() -> int:
    try:
        _self_test_cases()
    except (AssertionError, VersionError) as error:
        print(f"self-test FAILED: {error}", file=sys.stderr)
        return 1
    print(
        "self-test passed: zb-only bump, stale literal, empty/all-zero base skip,"
        " external lock move, missing tear lock/workspace entry"
    )
    return 0


def main(argv: list[str]) -> int:
    if argv and argv[0] == "--self-test":
        if len(argv) != 1:
            print("usage: scripts/version.py --self-test", file=sys.stderr)
            return 2
        return self_test()

    parser = argparse.ArgumentParser(prog="scripts/version.py")
    subparsers = parser.add_subparsers(dest="command", required=True)
    bump_parser = subparsers.add_parser("bump", help="bump workspace version and zb-* lock entries")
    bump_parser.add_argument("version")
    check_parser = subparsers.add_parser("check", help="check version literals and lock invariants")
    check_parser.add_argument("--base", default="")

    args = parser.parse_args(argv)
    root = Path.cwd()
    try:
        if args.command == "bump":
            old_version = bump(root, args.version)
            print(f"bumped workspace version {old_version} -> {args.version}")
            return 0
        version, errors = check(root, args.base)
        if errors:
            for error in errors:
                print(error, file=sys.stderr)
            return 1
        print(f"version check passed (workspace version {version})")
        return 0
    except VersionError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
