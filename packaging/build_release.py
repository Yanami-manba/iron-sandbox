#!/usr/bin/env python3
"""
Deterministic Release Builder & 10-Point Release Verification for IronSandbox v1.1.0.

Usage:
  # Downstream / fresh-clone archive rebuild (allows normal refs/remotes/origin/*):
  python -I -X utf8 packaging/build_release.py [--verify-scripts-only] [--output-dir <dir>]

  # Maintainer pre-publication check (enforces exact 2-ref local repo):
  python -I -X utf8 packaging/build_release.py --strict-maintainer-refs
"""

import argparse
import hashlib
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import tomllib
import zipfile

EXPECTED_VERSION = "1.1.0"
EXPECTED_TAG = f"v{EXPECTED_VERSION}"
ZIP_FILENAME = f"IronSandbox-{EXPECTED_TAG}.zip"
UPSTREAM_BASELINE_COMMIT = "901533b3579267549b8f5187f4993a2d651a27eb"
EXPECTED_TOTAL_COMMITS = 15139

CANONICAL_ZIP_DATE_TIME = (2026, 12, 17, 0, 0, 0)
CANONICAL_CREATE_SYSTEM = 3
CANONICAL_EXTERNAL_ATTR = 0o644 << 16
CANONICAL_COMPRESSLEVEL = 9

EXPECTED_PATCH_ICON_SHA256 = "22e4d81ef5298a05434fdde78962e5a6ce235a2d0ddc0a416ce8a5e6e142c38a"
FORBIDDEN_EA_STAR_256_SHA256 = "163f571ffb7f24d71067c77f5894622122238915da3b369ee05f4bc6aed251c8"

# Exact 6-key StringTable 000004b0 contract (CompanyName MUST be omitted/absent, never present or conflated with "")
EXPECTED_STRING_TABLE_ID = "000004b0"
EXPECTED_VERSION_STRINGS = {
    "FileDescription": "IronSandbox 钢铁沙盒 · VERA20K 非官方单机沙盒分支",
    "FileVersion": f"{EXPECTED_VERSION}.0",
    "LegalCopyright": (
        "Copyright © 2026 Halvor Nikolai Rusten and VERA20K contributors. "
        "Free software under the GNU GPL version 3. "
        "Not affiliated with or endorsed by Electronic Arts."
    ),
    "OriginalFilename": "IronSandbox.exe",
    "ProductName": "IronSandbox",
    "ProductVersion": EXPECTED_VERSION,
}

EXCLUDED_HEAD_TREE_PREFIXES = (
    "integrations/launcher/",
    ".github/workflows/",
    "art/branding/",
    ".agents/",
    ".claude/",
    ".codex/",
)

ALLOWED_ROOT_MARKDOWN_FILES = {
    "README.md",
    "CONTRIBUTING.md",
    "LEGAL.md",
}

EXCLUDED_HEAD_TREE_PATHS = {
    "AGENTS.md",
    "CLAUDE.md",
    ".mcp.json",
    "docs/stats/rust-grades.json",
    "docs/images/new-conscirpt-hero-image.png",
    "docs/images/social-preview.jpg",
    "docs/images/vera20k-screenshots.png",
    ".github/release/icon.png",
    ".github/release/windows/vera20k.ico",
    ".github/release/windows/vera20k.iss",
    ".github/release/publish-r2.sh",
    ".github/release/downloads.md",
    "src/map/bundled/vera-ice-lake.map",
}

_HOST_USER = (
    os.environ.get("USERNAME")
    or os.environ.get("USER")
    or os.path.basename(os.path.expanduser("~"))
).strip()
_DYNAMIC_USER_TERMS = [_HOST_USER] if len(_HOST_USER) >= 3 else []
_REPO_ROOT_RUNTIME = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
_REPO_PARENT_RUNTIME = os.path.dirname(_REPO_ROOT_RUNTIME)
_DYNAMIC_HOST_PATH_TERMS = []
for _p in (_REPO_ROOT_RUNTIME, _REPO_PARENT_RUNTIME):
    if len(_p) >= 6:
        _DYNAMIC_HOST_PATH_TERMS.append(_p)
        _slash = _p.replace("\\", "/")
        if _slash != _p:
            _DYNAMIC_HOST_PATH_TERMS.append(_slash)

FORBIDDEN_BINARY_TERMS = _DYNAMIC_USER_TERMS + _DYNAMIC_HOST_PATH_TERMS + [
    "C:\\Users\\",
    "C:/Users/",
    "wss.vera20k.com",
]

FORBIDDEN_PACKAGING_TEXT_TERMS = _DYNAMIC_HOST_PATH_TERMS + [
    "C:\\Users\\",
    "C:/Users/",
]

AI_PROFILE_RELPATHS = [
    "profiles/yr_example.toml",
]

FORBIDDEN_ZIP_ASSET_EXTENSIONS = (
    ".mix",
    ".shp",
    ".vxl",
    ".hva",
    ".pal",
    ".tmp",
    ".tem",
    ".sno",
    ".urb",
    ".ubn",
    ".des",
    ".lun",
    ".new",
    ".csf",
    ".bag",
    ".idx",
    ".wav",
    ".mp3",
    ".ogg",
    ".bik",
    ".map",
    ".mpr",
    ".yrm",
    ".mmx",
    ".pkt",
    ".png",
    ".jpg",
    ".jpeg",
    ".dds",
    ".glb",
    ".ico",
)

# Explicit 13-file allowlist (NEVER directory globbing; ships ONLY profiles/yr_example.toml!)
ALLOWLIST_ENTRIES = [
    ("LICENSE-GPL", "repo", "LICENSE-GPL"),
    ("LEGAL.md", "repo", "LEGAL.md"),
    ("LICENSES/Ares.txt", "repo", "LICENSES/Ares.txt"),
    ("LICENSES/KratosPP.txt", "repo", "LICENSES/KratosPP.txt"),
    ("IronSandbox.exe", "bin", "IronSandbox.exe"),
    ("VERA.INI", "pkg", "VERA.INI"),
    ("_launcher_helper.ps1", "pkg", "_launcher_helper.ps1"),
    ("双击启动_钢铁沙盒.bat", "pkg", "双击启动_钢铁沙盒.bat"),
    ("重新选择游戏目录.bat", "pkg", "重新选择游戏目录.bat"),
    ("切换画质与核显兼容模式.bat", "pkg", "切换画质与核显兼容模式.bat"),
    ("使用说明_必看.txt", "pkg", "使用说明_必看.txt"),
    ("开源协议与致谢.txt", "pkg", "开源协议与致谢.txt"),
    ("profiles/yr_example.toml", "pkg", "profiles/yr_example.toml"),
]


def verify_zero_external_assets_in_manifest(entry_names: list):
    """Forensic gate asserting ZERO external game/mod assets or non-example profiles enter the release ZIP."""
    for name in entry_names:
        lower = name.lower().replace("\\", "/")
        if lower.startswith("ai_profiles/"):
            fail(f"Forbidden legacy profile entry {name!r} detected in release ZIP manifest!")
        if lower.endswith(FORBIDDEN_ZIP_ASSET_EXTENSIONS):
            fail(f"Forbidden game/mod asset file {name!r} detected in release ZIP manifest!")
        if lower.endswith(".toml") and lower != "profiles/yr_example.toml":
            fail(f"Unexpected non-example TOML profile {name!r} in release ZIP manifest!")


def verify_zero_external_assets_gate_contract():
    """Self-tests the zero-asset / example-only profile ZIP manifest gate."""
    verify_zero_external_assets_in_manifest([x[0] for x in ALLOWLIST_ENTRIES])
    for bad_entry in (
        "ai_profiles/custom_allied.toml",
        "profiles/custom_mod_tuning.toml",
        "expandmo99.mix",
        "rulesmo.ini",
        "art/unit.shp",
        "maps/test.yrm",
    ):
        if bad_entry == "rulesmo.ini":
            # Caught by exact allowlist check; test asset/profile entries directly here.
            continue
        try:
            verify_zero_external_assets_in_manifest([bad_entry])
        except ReleaseCheckError:
            pass
        else:
            fail(f"Zero-asset manifest gate self-test failed to reject {bad_entry!r}!")


class ReleaseCheckError(RuntimeError):
    """Raised when any forensic gate fails."""


def sha256_bytes(b: bytes) -> str:
    return hashlib.sha256(b).hexdigest()


def sha256_file(path: str) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def fail(msg: str):
    raise ReleaseCheckError(msg)


def ok(gate_num: int, msg: str):
    print(f"[GATE {gate_num:02d} PASS] {msg}")


def validate_git_ref_namespace(ref_names: list, strict_maintainer_refs: bool):
    """
    Validates local Git refs:
    - Always requires refs/tags/<EXPECTED_TAG> and rejects deprecated pre-v1.1.0 tags.
    - Default downstream mode allows standard clone refs (refs/remotes/origin/*, local branches).
    - --strict-maintainer-refs enforces exact 2-ref pre-publication namespace ['refs/heads/main', 'refs/tags/v1.1.0'].
    """
    sorted_refs = sorted(ref_names)
    req_tag_ref = f"refs/tags/{EXPECTED_TAG}"
    if req_tag_ref not in sorted_refs:
        fail(f"Required release tag {req_tag_ref!r} is missing from repository refs {sorted_refs}!")
    if strict_maintainer_refs:
        expected_refs = ["refs/heads/main", req_tag_ref]
        if sorted_refs != expected_refs:
            fail(
                f"Strict maintainer ref check failed: got {sorted_refs}, "
                f"expected strictly {expected_refs} with zero stale branches/remotes!"
            )
    else:
        allowed_prefixes = ("refs/heads/", "refs/remotes/", "refs/tags/")
        unexpected = [r for r in sorted_refs if not r.startswith(allowed_prefixes)]
        if unexpected:
            fail(f"Unexpected Git ref namespace entries in repository: {unexpected}!")


def verify_ref_namespace_contract():
    """Self-tests downstream fresh-clone refs vs --strict-maintainer-refs."""
    # 1. Ordinary git clone + git checkout v1.1.0 (has refs/remotes/origin/HEAD and refs/remotes/origin/main)
    validate_git_ref_namespace(
        ["refs/heads/main", "refs/remotes/origin/HEAD", "refs/remotes/origin/main", f"refs/tags/{EXPECTED_TAG}"],
        strict_maintainer_refs=False,
    )
    # 2. Detached-HEAD clone (`git clone --branch v1.1.0`)
    validate_git_ref_namespace(
        ["refs/remotes/origin/HEAD", "refs/remotes/origin/main", f"refs/tags/{EXPECTED_TAG}"],
        strict_maintainer_refs=False,
    )
    # 3. Maintainer strict mode accepts exact 2-ref cleanroom repo
    validate_git_ref_namespace(
        ["refs/heads/main", f"refs/tags/{EXPECTED_TAG}"],
        strict_maintainer_refs=True,
    )
    # 4. Maintainer strict mode rejects remote-tracking refs
    try:
        validate_git_ref_namespace(
            ["refs/heads/main", "refs/remotes/origin/main", f"refs/tags/{EXPECTED_TAG}"],
            strict_maintainer_refs=True,
        )
    except ReleaseCheckError:
        pass
    else:
        fail("Ref namespace self-test failed: --strict-maintainer-refs accepted refs/remotes/origin/main!")
    # 5. Missing expected release tag is rejected
    try:
        validate_git_ref_namespace(
            ["refs/heads/main"],
            strict_maintainer_refs=False,
        )
    except ReleaseCheckError:
        pass
    else:
        fail("Ref namespace self-test failed: accepted missing release tag!")


def select_cargo_executable_from_jsonl(jsonl_lines: list, expected_bin_name: str = "IronSandbox") -> str:
    """
    Parses `cargo build --message-format=json-render-diagnostics` stdout JSONL
    and returns the exact compiled executable path reported by Cargo for this invocation.
    """
    build_succeeded = False
    matched_executables = []
    for raw_line in jsonl_lines:
        line = raw_line.strip()
        if not line:
            continue
        try:
            msg = json.loads(line)
        except json.JSONDecodeError as err:
            fail(f"Invalid JSON line in Cargo message stream: {err}: {line!r}")
        if not isinstance(msg, dict):
            fail(f"Unexpected non-object JSON message from Cargo: {msg!r}")
        reason = msg.get("reason")
        if reason == "build-finished":
            if msg.get("success") is True:
                build_succeeded = True
        elif reason == "compiler-artifact":
            target = msg.get("target") or {}
            profile = msg.get("profile") or {}
            kinds = target.get("kind") or []
            if (
                target.get("name") == expected_bin_name
                and "bin" in kinds
                and profile.get("test") is False
            ):
                exe_val = msg.get("executable")
                if not isinstance(exe_val, str) or not exe_val.strip():
                    fail(f"Cargo compiler-artifact for {expected_bin_name!r} omitted executable path!")
                matched_executables.append(os.path.abspath(exe_val))

    if not build_succeeded:
        fail("Cargo JSON stream did not report build-finished with success=true!")
    if len(matched_executables) != 1:
        fail(
            f"Expected strictly 1 Cargo compiler-artifact executable for bin {expected_bin_name!r}, "
            f"found {len(matched_executables)}: {matched_executables}!"
        )
    return matched_executables[0]


def verify_cargo_artifact_selector_contract():
    """Self-tests Cargo compiler-artifact JSONL selection across host and explicit targets."""
    host_path = os.path.abspath(r"D:\mock\target\release\IronSandbox.exe")
    explicit_path = os.path.abspath(r"D:\mock\target\x86_64-pc-windows-msvc\release\IronSandbox.exe")

    for expected_path in (host_path, explicit_path):
        stream = [
            json.dumps({
                "reason": "compiler-artifact",
                "target": {"name": "vera20k", "kind": ["lib"]},
                "profile": {"test": False},
                "executable": None,
            }),
            json.dumps({
                "reason": "compiler-artifact",
                "target": {"name": "IronSandbox", "kind": ["bin"]},
                "profile": {"test": False},
                "executable": expected_path,
            }),
            json.dumps({"reason": "build-finished", "success": True}),
        ]
        got = select_cargo_executable_from_jsonl(stream, "IronSandbox")
        if got != expected_path:
            fail(f"Cargo artifact selector self-test failed: expected {expected_path!r}, got {got!r}!")

    # Reject missing executable / test-only artifact / failed build / duplicate bin artifacts
    bad_streams = [
        # Test binary instead of release binary
        [
            json.dumps({
                "reason": "compiler-artifact",
                "target": {"name": "IronSandbox", "kind": ["bin"]},
                "profile": {"test": True},
                "executable": host_path,
            }),
            json.dumps({"reason": "build-finished", "success": True}),
        ],
        # Build failed
        [
            json.dumps({
                "reason": "compiler-artifact",
                "target": {"name": "IronSandbox", "kind": ["bin"]},
                "profile": {"test": False},
                "executable": host_path,
            }),
            json.dumps({"reason": "build-finished", "success": False}),
        ],
        # Ambiguous duplicate binary artifacts
        [
            json.dumps({
                "reason": "compiler-artifact",
                "target": {"name": "IronSandbox", "kind": ["bin"]},
                "profile": {"test": False},
                "executable": host_path,
            }),
            json.dumps({
                "reason": "compiler-artifact",
                "target": {"name": "IronSandbox", "kind": ["bin"]},
                "profile": {"test": False},
                "executable": explicit_path,
            }),
            json.dumps({"reason": "build-finished", "success": True}),
        ],
    ]
    for idx, bstream in enumerate(bad_streams):
        try:
            select_cargo_executable_from_jsonl(bstream, "IronSandbox")
        except ReleaseCheckError:
            pass
        else:
            fail(f"Cargo artifact selector negative self-test #{idx} failed to reject invalid Cargo JSONL stream!")


def compute_expected_network_build(repo_root: str, tracked_set: set | None = None) -> str:
    """Replicates build.rs::multiplayer_build_identity() with --no-default-features and rejects untracked/ignored stray files."""
    files = []

    def walk_dir(rel_dir: str):
        abs_dir = os.path.join(repo_root, rel_dir)
        for entry in os.scandir(abs_dir):
            if entry.is_dir(follow_symlinks=False):
                walk_dir(os.path.relpath(entry.path, repo_root))
            elif entry.is_file(follow_symlinks=False) and not entry.name.startswith("."):
                rel_p = os.path.relpath(entry.path, repo_root)
                norm_str = rel_p.replace("\\", "/")
                if tracked_set is not None and norm_str not in tracked_set:
                    fail(
                        f"Untracked/ignored stray file {norm_str!r} exists inside network-build hashed directory! "
                        f"Remove it so working-tree VERA20K_NETWORK_BUILD matches clean tag tree."
                    )
                files.append(rel_p)

    for d in ["src", "services/relay-protocol/src", "packaging/profiles"]:
        if os.path.isdir(os.path.join(repo_root, d)):
            walk_dir(d)
    for explicit in [
        "Cargo.toml",
        "Cargo.lock",
        "src/Cargo.toml",
        "build.rs",
        "services/relay-protocol/Cargo.toml",
    ]:
        files.append(explicit)

    files_sorted = sorted(files, key=lambda p: p.replace("/", "\\").split("\\"))
    buf = bytearray(b"VERA20k multiplayer build v1\x00")
    for p in files_sorted:
        raw = open(os.path.join(repo_root, p), "rb").read().replace(b"\r\n", b"\n")
        norm_p = p.replace("\\", "/").encode("utf-8")
        buf.extend(norm_p + b"\x00" + struct.pack("<Q", len(raw)) + raw)
    for tn in ["vera_ice.mix", "vera_ice_tiles.ini"]:
        tp = os.path.join(repo_root, "data", "Terrain", tn)
        td = sha256_bytes(open(tp, "rb").read()).encode("ascii")
        buf.extend(f"Terrain/{tn}".encode("utf-8") + b"\x00" + struct.pack("<Q", len(td)) + td)
    return sha256_bytes(bytes(buf))


def _check_text_privacy_and_terms(txt: str, label: str):
    lower_txt = txt.lower()
    for idx, term in enumerate(FORBIDDEN_PACKAGING_TEXT_TERMS):
        if term.lower() in lower_txt:
            fail(f"Forbidden host-path/privacy term (#{idx + 1}) found in {label}!")
    for u in _DYNAMIC_USER_TERMS:
        # Match standalone token or path-component boundary so short usernames (e.g. 'mod') don't hit 'Mod'
        pat = rf"(?<![A-Za-z0-9]){re.escape(u)}(?![A-Za-z0-9])"
        if re.search(pat, txt, flags=re.IGNORECASE):
            fail(f"Host username token (redacted, len={len(u)}) leaked in {label}!")


def verify_packaging_scripts_and_texts(pkg_dir: str, repo_root: str | None = None):
    ps1_path = os.path.join(pkg_dir, "_launcher_helper.ps1")
    ps1_raw = open(ps1_path, "rb").read()
    if not ps1_raw.startswith(b"\xef\xbb\xbf"):
        fail("_launcher_helper.ps1 is missing UTF-8 BOM (EF BB BF)!")
    crlf_count = ps1_raw.count(b"\r\n")
    stripped_ps1 = ps1_raw.replace(b"\r\n", b"")
    if crlf_count == 0 or b"\n" in stripped_ps1 or b"\r" in stripped_ps1:
        fail("_launcher_helper.ps1 must use strict CRLF line endings with zero bare CR or LF!")

    for bname in ["双击启动_钢铁沙盒.bat", "重新选择游戏目录.bat", "切换画质与核显兼容模式.bat"]:
        braw = open(os.path.join(pkg_dir, bname), "rb").read()
        if braw.startswith(b"\xef\xbb\xbf"):
            fail(f"{bname} MUST NOT have a UTF-8 BOM (breaks cmd.exe first line)!")
        stripped_bat = braw.replace(b"\r\n", b"")
        if braw.count(b"\r\n") == 0 or b"\n" in stripped_bat or b"\r" in stripped_bat:
            fail(f"{bname} must use strict CRLF line endings with zero bare CR or LF!")
        if any(b >= 0x80 for b in braw):
            fail(f"{bname} contains non-ASCII bytes; keep .bat pure ASCII to eliminate codepage hazards!")
        btxt = braw.decode("ascii")
        _check_text_privacy_and_terms(btxt, f"packaging/{bname}")
        invokes_ps_sta = any(
            "powershell.exe" in ln.lower() and "-sta" in ln.lower() and not ln.lstrip().lower().startswith("rem ")
            for ln in btxt.splitlines()
        )
        if not invokes_ps_sta:
            fail(f"{bname} must invoke powershell.exe with -STA on an active command line!")

    # Verify VERA.INI defaults (out-of-the-box console hotkey enabled; empty GameDir=; cheat modifiers default OFF in engine)
    ini_txt = open(os.path.join(pkg_dir, "VERA.INI"), "rb").read().decode("utf-8")
    if "SkirmishCheats=yes" not in ini_txt or "SkirmishCheats=no" in ini_txt:
        fail("packaging/VERA.INI must set SkirmishCheats=yes!")
    if "VeraIcon=yes" not in ini_txt:
        fail("packaging/VERA.INI must set VeraIcon=yes!")
    if "MouseWheelZoom=yes" not in ini_txt:
        fail("packaging/VERA.INI must set MouseWheelZoom=yes!")
    if "ExperimentalMaster=yes" not in ini_txt or "MassBattleFastRender=yes" not in ini_txt or "LeftSupportPowerBar=yes" not in ini_txt or "BuildPerimeter=1" not in ini_txt:
        fail("packaging/VERA.INI must set ExperimentalMaster=yes, MassBattleFastRender=yes, LeftSupportPowerBar=yes, and BuildPerimeter=1!")
    if "NetID=" in ini_txt or "RA2MovieProgress=" in ini_txt:
        fail("packaging/VERA.INI contains dirty runtime state keys!")
    in_paths = False
    saw_empty_gamedir = False
    for raw_ln in ini_txt.splitlines():
        ln = raw_ln.strip()
        if ln.startswith("[") and ln.endswith("]"):
            in_paths = ln.lower() == "[paths]"
        elif in_paths and ln.lower().startswith("gamedir"):
            _, _, val = ln.partition("=")
            if val.strip() != "":
                fail(f"packaging/VERA.INI [Paths] GameDir must ship empty, got {val!r}!")
            saw_empty_gamedir = True
    if not saw_empty_gamedir:
        fail("packaging/VERA.INI must contain empty GameDir= under [Paths]!")

    # Verify Ares exact sentence & bilingual isolation disclaimer across packaging text files
    credits_txt = open(os.path.join(pkg_dir, "开源协议与致谢.txt"), "rb").read().decode("utf-8")
    if "This product includes software developed by the Ares Contributors." not in credits_txt:
        fail("开源协议与致谢.txt is missing exact verbatim Ares sentence with trailing period!")
    if EXPECTED_TAG not in credits_txt:
        fail(f"开源协议与致谢.txt does not cite {EXPECTED_TAG}!")

    guide_txt = open(os.path.join(pkg_dir, "使用说明_必看.txt"), "rb").read().decode("utf-8")
    for doc_name, doc_content in [("使用说明_必看.txt", guide_txt), ("开源协议与致谢.txt", credits_txt)]:
        for req_marker in (
            "https://mentalomega.com",
            "https://github.com/Yanami-manba/iron-sandbox/issues",
            "Mental Omega",
            "用户须知",
            "report bugs",
        ):
            if req_marker.lower() not in doc_content.lower():
                fail(f"{doc_name} is missing required bilingual notice marker {req_marker!r}!")
    if "【零、" not in guide_txt:
        fail("使用说明_必看.txt is missing expected body section header '【零、'!")
    _, _, guide_body = guide_txt.partition("【零、")
    for forbidden_body_term in ("心灵终结", "Mental Omega"):
        if forbidden_body_term.lower() in guide_body.lower():
            fail(
                f"使用说明_必看.txt feature body outside top disclaimer must NOT mention {forbidden_body_term!r}!"
            )

    profiles_dir = os.path.join(pkg_dir, "profiles")
    if os.path.isdir(profiles_dir):
        extra_profiles = [fn for fn in os.listdir(profiles_dir) if fn != "yr_example.toml"]
        if extra_profiles:
            fail(f"Unexpected extra profile files under packaging/profiles: {extra_profiles}!")

    allowed_top_keys = {
        "profile_set",
        "require_all_types",
        "side_names_zh",
        "tuning",
        "presets",
        "priority",
    }
    allowed_preset_keys = {
        "id", "side_index", "name_zh", "country_hint",
        "style", "tempo", "attack_threshold", "preferred_units", "weights",
    }
    allowed_weight_keys = {
        "infantry", "light_armor", "heavy_armor", "artillery",
        "anti_air", "fighter", "bomber", "superweapon",
    }
    checked_text_files = [
        "_launcher_helper.ps1",
        "VERA.INI",
        "使用说明_必看.txt",
        "开源协议与致谢.txt",
    ] + AI_PROFILE_RELPATHS
    for tname in checked_text_files:
        tpath = os.path.join(pkg_dir, tname.replace("/", os.sep))
        if not os.path.isfile(tpath):
            fail(f"Required packaging text/profile file missing: {tpath}!")
        raw = open(tpath, "rb").read()
        txt = raw.decode("utf-8-sig")
        _check_text_privacy_and_terms(txt, f"packaging/{tname}")
        if tname.endswith(".toml"):
            try:
                parsed = tomllib.loads(txt)
            except Exception as err:
                fail(f"Invalid TOML syntax in packaging/{tname}: {err}")
            if set(parsed.keys()) - allowed_top_keys:
                fail(f"Unexpected top-level keys in packaging/{tname}: {set(parsed.keys())}!")
            presets = parsed.get("presets")
            expected_len = 40
            if not isinstance(presets, list) or len(presets) != expected_len:
                fail(f"AI profile packaging/{tname} must define {expected_len} [[presets]], got {len(presets) if isinstance(presets, list) else type(presets)}!")
            seen_ids = set()
            side_counts = {}
            for p in presets:
                if not isinstance(p, dict) or set(p.keys()) != allowed_preset_keys:
                    fail(f"AI profile packaging/{tname} preset has invalid keys: {set(p.keys()) if isinstance(p, dict) else p}!")
                pid = p["id"]
                sidx = p["side_index"]
                if not isinstance(pid, str) or not pid or pid in seen_ids:
                    fail(f"Duplicate or empty preset id {pid!r} in packaging/{tname}!")
                seen_ids.add(pid)
                if not isinstance(sidx, int) or sidx not in (0, 1, 2, 3):
                    fail(f"Invalid side_index {sidx!r} in packaging/{tname}!")
                side_counts[sidx] = side_counts.get(sidx, 0) + 1
                if not isinstance(p["preferred_units"], list) or not all(isinstance(u, str) and u.isascii() for u in p["preferred_units"]):
                    fail(f"Invalid preferred_units in packaging/{tname} preset {pid!r}!")
                w = p["weights"]
                if not isinstance(w, dict) or set(w.keys()) != allowed_weight_keys:
                    fail(f"Invalid weights keys in packaging/{tname} preset {pid!r}!")
                if not all(isinstance(v, int) and not isinstance(v, bool) and 0 <= v <= 100 for v in w.values()):
                    fail(f"Out-of-range weight value in packaging/{tname} preset {pid!r}!")
            if side_counts != {0: 10, 1: 10, 2: 10, 3: 10}:
                fail(f"packaging/{tname} must have 10 presets per side 0..3, got {side_counts}!")

    if repo_root is not None:
        for root_doc in ["README.md", "LEGAL.md", "VERA.INI.example"]:
            rdoc_path = os.path.join(repo_root, root_doc)
            if os.path.isfile(rdoc_path):
                rtxt = open(rdoc_path, "rb").read().decode("utf-8-sig")
                _check_text_privacy_and_terms(rtxt, root_doc)
                if root_doc == "README.md":
                    for req_rm in (
                        "用户须知",
                        "bilingual User Notice",
                        "https://mentalomega.com",
                        "https://github.com/Yanami-manba/iron-sandbox/issues",
                    ):
                        if req_rm not in rtxt:
                            fail(f"README.md missing required marker {req_rm!r}!")
                    # Verify body text stays generic (zero Mental Omega outside top > [!WARNING] block)
                    rm_lines = rtxt.splitlines()
                    body_lines = []
                    in_top_warning = False
                    seen_top_warning = False
                    for ln in rm_lines:
                        if not seen_top_warning and ln.startswith("> [!WARNING]"):
                            in_top_warning = True
                            seen_top_warning = True
                            continue
                        if in_top_warning:
                            if ln.startswith(">"):
                                continue
                            in_top_warning = False
                        body_lines.append(ln)
                    body_after_warn = "\n".join(body_lines)
                    for forbidden_rm in ("心灵终结", "Mental Omega"):
                        if forbidden_rm.lower() in body_after_warn.lower():
                            fail(
                                f"README.md body outside top > [!WARNING] must omit {forbidden_rm!r}!"
                            )
        entry_rs_path = os.path.join(repo_root, "src", "entry.rs")
        if os.path.isfile(entry_rs_path):
            entry_rs = open(entry_rs_path, "rb").read().decode("utf-8")
            for req_log_clause in (
                "[非官方 IronSandbox 单机沙盒会话 / UNOFFICIAL FORK NOTICE]",
                "gamemd.exe / Syringe",
                "Electronic Arts Inc. (EA)",
                "Speeder & Mentalmeisters (https://mentalomega.com)",
                "Please do not report bugs encountered while playing Mental Omega or any mod via IronSandbox",
                "https://github.com/Yanami-manba/iron-sandbox/issues",
            ):
                if req_log_clause not in entry_rs:
                    fail(
                        f"src/entry.rs is missing required bilingual logs/ra2.log clause {req_log_clause!r}!"
                    )
        init_rs_path = os.path.join(repo_root, "src", "app", "initialize.rs")
        if os.path.isfile(init_rs_path):
            init_rs = open(init_rs_path, "rb").read().decode("utf-8")
            if "mods.cancel_start_record();" not in init_rs:
                fail("src/app/initialize.rs must call mods.cancel_start_record() on cancelled MO dialog!")

    # Real Windows PowerShell 5.1 CP936 AST parser gate + functional dry-run tests!
    sys_root = os.environ.get("SystemRoot") or os.environ.get("WINDIR") or r"C:\Windows"
    ps51 = os.path.join(sys_root, "System32", "WindowsPowerShell", "v1.0", "powershell.exe")
    if not os.path.exists(ps51):
        fail(f"Windows PowerShell 5.1 not found at {ps51}!")

    with tempfile.TemporaryDirectory(prefix="ironsandbox_gate_中文 空格_") as tmpdir:
        app_dir = os.path.join(tmpdir, "钢铁沙盒_独立程序目录")
        os.makedirs(app_dir, exist_ok=True)
        for fn in ["_launcher_helper.ps1", "VERA.INI", "双击启动_钢铁沙盒.bat", "重新选择游戏目录.bat", "切换画质与核显兼容模式.bat"]:
            shutil.copy2(os.path.join(pkg_dir, fn), os.path.join(app_dir, fn))
        tmp_ps1 = os.path.join(app_dir, "_launcher_helper.ps1")

        # Test A: ParseFile (checks BOM recognition on PS 5.1), CP936 StreamReader BOM override, and CP936 console execution
        parse_cmd = (
            "[Console]::InputEncoding = [System.Text.Encoding]::GetEncoding(936); "
            "[Console]::OutputEncoding = [System.Text.Encoding]::GetEncoding(936); "
            "$t=$null; $e=$null; "
            "[void][System.Management.Automation.Language.Parser]::ParseFile('" + tmp_ps1.replace("'", "''") + "', [ref]$t, [ref]$e); "
            "if ($e.Count -ne 0) { Write-Error ('ParseFile errors: ' + $e.Count); exit 11 }; "
            "$b = [System.IO.File]::ReadAllBytes('" + tmp_ps1.replace("'", "''") + "'); "
            "if ($b[0] -ne 0xEF -or $b[1] -ne 0xBB -or $b[2] -ne 0xBF) { Write-Error 'Missing BOM'; exit 12 }; "
            "$ms = New-Object System.IO.MemoryStream(,$b); "
            "$sr = New-Object System.IO.StreamReader($ms, [System.Text.Encoding]::GetEncoding(936), $true); "
            "$cp936WithBomText = $sr.ReadToEnd(); "
            "if ($sr.CurrentEncoding.CodePage -ne 65001) { Write-Error ('StreamReader(CP936, detectBom=true) picked CP ' + $sr.CurrentEncoding.CodePage); exit 14 }; "
            "$t2=$null; $e2=$null; "
            "[void][System.Management.Automation.Language.Parser]::ParseInput($cp936WithBomText, [ref]$t2, [ref]$e2); "
            "if ($e2.Count -ne 0) { Write-Error ('CP936 StreamReader ParseInput errors: ' + $e2.Count); exit 13 }; "
            "Write-Output 'PS51_PARSE_OK'"
        )
        res = subprocess.run([ps51, "-NoProfile", "-Command", parse_cmd], capture_output=True, text=True, encoding="gbk", errors="replace")
        if res.returncode != 0 or "PS51_PARSE_OK" not in res.stdout:
            fail(f"PS5.1 parse check failed: rc={res.returncode} out={res.stdout} err={res.stderr}")

        # Test B: Missing game_path.txt (first run) -> must trigger picker branch (exit 5 in -NonInteractiveTest)
        r_missing = subprocess.run(
            [ps51, "-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File", tmp_ps1, "-EnsureReady", "-NonInteractiveTest"],
            capture_output=True, text=True, encoding="utf-8", errors="replace"
        )
        if r_missing.returncode != 5 or "[TEST-NEEDS-PICK]" not in r_missing.stdout:
            fail(f"First-run missing game_path.txt test failed: rc={r_missing.returncode} out={r_missing.stdout}")

        # Test C: Stale / nonexistent game_path.txt -> must NOT bypass, must detect stale path and exit 5!
        stale_dir = os.path.join(tmpdir, "does_not_exist_dir")
        open(os.path.join(app_dir, "game_path.txt"), "w", encoding="utf-8").write(stale_dir)
        r_stale = subprocess.run(
            [ps51, "-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File", tmp_ps1, "-EnsureReady", "-NonInteractiveTest"],
            capture_output=True, text=True, encoding="utf-8", errors="replace"
        )
        if r_stale.returncode != 5 or "已失效" not in r_stale.stdout:
            fail(f"Stale game_path.txt detection test failed: rc={r_stale.returncode} out={r_stale.stdout}")

        # Test D: Directory exists but lacks gamemd.exe / ra2.mix+ra2md.mix -> must reject and exit 5!
        empty_game = os.path.join(tmpdir, "empty_game_folder")
        os.makedirs(empty_game, exist_ok=True)
        open(os.path.join(app_dir, "game_path.txt"), "w", encoding="utf-8").write(empty_game)
        r_incomplete = subprocess.run(
            [ps51, "-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File", tmp_ps1, "-EnsureReady", "-NonInteractiveTest"],
            capture_output=True, text=True, encoding="utf-8", errors="replace"
        )
        if r_incomplete.returncode != 5:
            fail(f"Incomplete game folder test failed: rc={r_incomplete.returncode} out={r_incomplete.stdout}")

        # Test D2: Overlapping self/game directory in cached game_path.txt -> warns overlap and requests re-pick (exit 5 in -NonInteractiveTest)!
        nested_in_app = os.path.join(app_dir, "nested_fake_game")
        os.makedirs(nested_in_app, exist_ok=True)
        open(os.path.join(nested_in_app, "ra2.mix"), "wb").write(b"stub")
        open(os.path.join(nested_in_app, "ra2md.mix"), "wb").write(b"stub")
        open(os.path.join(app_dir, "game_path.txt"), "w", encoding="utf-8").write(nested_in_app)
        r_overlap = subprocess.run(
            [ps51, "-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File", tmp_ps1, "-EnsureReady", "-NonInteractiveTest"],
            capture_output=True, text=True, encoding="utf-8", errors="replace"
        )
        if (
            r_overlap.returncode != 5
            or "与钢铁沙盒自身目录重叠" not in r_overlap.stdout
            or "[TEST-NEEDS-PICK]" not in r_overlap.stdout
        ):
            fail(f"Self/GameDir overlap rejection test failed: rc={r_overlap.returncode} out={r_overlap.stdout}")
        shutil.rmtree(nested_in_app)

        # Test E: Valid disjoint game directory with spaces & Chinese characters (2 mock MIX stubs: ra2.mix + ra2md.mix) -> exit 0!
        valid_game = os.path.join(tmpdir, "本地游戏 测试目录 YR")
        os.makedirs(valid_game, exist_ok=True)
        open(os.path.join(valid_game, "ra2.mix"), "wb").write(b"stub")
        open(os.path.join(valid_game, "ra2md.mix"), "wb").write(b"stub")
        os.remove(os.path.join(app_dir, "VERA.INI"))  # Exercise Ensure-VeraIni generator
        open(os.path.join(app_dir, "game_path.txt"), "w", encoding="utf-8").write(valid_game)
        r_valid = subprocess.run(
            [ps51, "-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File", tmp_ps1, "-EnsureReady", "-NonInteractiveTest"],
            capture_output=True, text=True, encoding="utf-8", errors="replace"
        )
        if r_valid.returncode != 0:
            fail(f"Valid game folder test failed: rc={r_valid.returncode} out={r_valid.stdout} err={r_valid.stderr}")
        gen_ini = open(os.path.join(app_dir, "VERA.INI"), "r", encoding="utf-8").read()
        if (
            f"GameDir={valid_game}" not in gen_ini
            or "SkirmishCheats=yes" not in gen_ini
            or "VeraIcon=yes" not in gen_ini
            or "ExperimentalMaster=yes" not in gen_ini
            or "MassBattleFastRender=yes" not in gen_ini
            or "LeftSupportPowerBar=yes" not in gen_ini
            or "BuildPerimeter=1" not in gen_ini
        ):
            fail(f"Generated VERA.INI missing expected [Paths] GameDir / defaults:\n{gen_ini}")

        # Test E2: Stale game_path.txt + valid [Paths] GameDir in VERA.INI -> Run 1 repairs game_path.txt; Run 2 takes clean cache path!
        game_path_file = os.path.join(app_dir, "game_path.txt")
        open(game_path_file, "w", encoding="utf-8").write(stale_dir)
        r_repair_1 = subprocess.run(
            [ps51, "-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File", tmp_ps1, "-EnsureReady", "-NonInteractiveTest"],
            capture_output=True, text=True, encoding="utf-8", errors="replace"
        )
        if r_repair_1.returncode != 0 or "已失效" not in r_repair_1.stdout:
            fail(f"Run 1 stale-cache/valid-INI fallback failed: rc={r_repair_1.returncode} out={r_repair_1.stdout}")
        repaired_cache = open(game_path_file, "r", encoding="utf-8").read().strip()
        if repaired_cache != valid_game:
            fail(f"Run 1 did not overwrite stale game_path.txt (expected {valid_game!r}, got {repaired_cache!r})!")
        r_repair_2 = subprocess.run(
            [ps51, "-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File", tmp_ps1, "-EnsureReady", "-NonInteractiveTest"],
            capture_output=True, text=True, encoding="utf-8", errors="replace"
        )
        if r_repair_2.returncode != 0 or "已失效" in r_repair_2.stdout:
            fail(f"Run 2 still printed stale warning instead of taking repaired cache path: rc={r_repair_2.returncode} out={r_repair_2.stdout}")

        # Test E2b: Semicolon `;` directory quoting protocol, pre-quoted preservation, inline `;` comment & duplicate key cleanup!
        semi_game = os.path.join(tmpdir, "本地游戏;RA2;YR 测试")
        os.makedirs(semi_game, exist_ok=True)
        open(os.path.join(semi_game, "ra2.mix"), "wb").write(b"stub")
        open(os.path.join(semi_game, "ra2md.mix"), "wb").write(b"stub")
        open(game_path_file, "w", encoding="utf-8").write(semi_game)
        r_semi_1 = subprocess.run(
            [ps51, "-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File", tmp_ps1, "-EnsureReady", "-NonInteractiveTest"],
            capture_output=True, text=True, encoding="utf-8", errors="replace"
        )
        if r_semi_1.returncode != 0:
            fail(f"Semicolon path write test failed: rc={r_semi_1.returncode} out={r_semi_1.stdout} err={r_semi_1.stderr}")
        semi_ini_1 = open(os.path.join(app_dir, "VERA.INI"), "r", encoding="utf-8").read()
        if f'GameDir="{semi_game}"' not in semi_ini_1:
            fail(f"Semicolon GameDir was not double-quoted in VERA.INI:\n{semi_ini_1}")
        # Re-running withstale cache must read quoted GameDir intact AND never strip its protective quotes
        open(game_path_file, "w", encoding="utf-8").write(stale_dir)
        r_semi_2 = subprocess.run(
            [ps51, "-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File", tmp_ps1, "-EnsureReady", "-NonInteractiveTest"],
            capture_output=True, text=True, encoding="utf-8", errors="replace"
        )
        semi_ini_2 = open(os.path.join(app_dir, "VERA.INI"), "r", encoding="utf-8").read()
        if r_semi_2.returncode != 0 or f'GameDir="{semi_game}"' not in semi_ini_2:
            fail(f"Pre-quoted semicolon GameDir was corrupted on second run: rc={r_semi_2.returncode}\n{semi_ini_2}")
        # Inline comment `; note` + duplicate GameDir keys in [Paths] must parse first semantic path and deduplicate on update
        open(game_path_file, "w", encoding="utf-8").write(stale_dir)
        open(os.path.join(app_dir, "VERA.INI"), "w", encoding="utf-8").write(
            f"[Paths]\nGameDir={valid_game} ; inline comment\nGameDir={stale_dir}\nImportSettings=no\n"
        )
        r_inline = subprocess.run(
            [ps51, "-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File", tmp_ps1, "-EnsureReady", "-NonInteractiveTest"],
            capture_output=True, text=True, encoding="utf-8", errors="replace"
        )
        if r_inline.returncode != 0 or open(game_path_file, "r", encoding="utf-8").read().strip() != valid_game:
            fail(f"Inline comment / duplicate GameDir test failed: rc={r_inline.returncode} out={r_inline.stdout}")
        # Quoted semicolon path followed by inline comment containing quotes
        open(game_path_file, "w", encoding="utf-8").write(stale_dir)
        open(os.path.join(app_dir, "VERA.INI"), "w", encoding="utf-8").write(
            f'[Paths]\nGameDir="{semi_game}" ; "local copy"\nImportSettings=no\n'
        )
        r_quoted_comment = subprocess.run(
            [ps51, "-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File", tmp_ps1, "-EnsureReady", "-NonInteractiveTest"],
            capture_output=True, text=True, encoding="utf-8", errors="replace"
        )
        if r_quoted_comment.returncode != 0 or open(game_path_file, "r", encoding="utf-8").read().strip() != semi_game:
            fail(f"Quoted GameDir + quoted comment test failed: rc={r_quoted_comment.returncode} out={r_quoted_comment.stdout}")

        # Test E3: Mental Omega detection (`expandmo*.mix` AND `rulesmo.ini` independently) shows friendly bilingual User Notice!
        open(game_path_file, "w", encoding="utf-8").write(valid_game)
        open(os.path.join(valid_game, "expandmo99.mix"), "wb").write(b"stub")
        r_mo = subprocess.run(
            [ps51, "-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File", tmp_ps1, "-EnsureReady", "-NonInteractiveTest"],
            capture_output=True, text=True, encoding="utf-8", errors="replace"
        )
        if (
            r_mo.returncode != 0
            or "[MO-USER-NOTICE-TRIGGERED]" not in r_mo.stdout
            or "用户须知" not in r_mo.stdout
            or "User Notice" not in r_mo.stdout
            or "Speeder & Mentalmeisters" not in r_mo.stdout
            or "mentalomega.com" not in r_mo.stdout
            or "https://github.com/Yanami-manba/iron-sandbox/issues" not in r_mo.stdout
            or "请勿向《心灵终结》" not in r_mo.stdout
            or "please do not report" not in r_mo.stdout
        ):
            fail(f"Mental Omega (expandmo*.mix) bilingual user notice test failed: rc={r_mo.returncode} out={r_mo.stdout}")
        os.remove(os.path.join(valid_game, "expandmo99.mix"))
        open(os.path.join(valid_game, "rulesmo.ini"), "wb").write(b";mo")
        r_mo2 = subprocess.run(
            [ps51, "-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File", tmp_ps1, "-EnsureReady", "-NonInteractiveTest"],
            capture_output=True, text=True, encoding="utf-8", errors="replace"
        )
        if (
            r_mo2.returncode != 0
            or "[MO-USER-NOTICE-TRIGGERED]" not in r_mo2.stdout
            or "User Notice" not in r_mo2.stdout
            or "please do not report" not in r_mo2.stdout
            or "mentalomega.com" not in r_mo2.stdout
            or "https://github.com/Yanami-manba/iron-sandbox/issues" not in r_mo2.stdout
        ):
            fail(f"Mental Omega (rulesmo.ini) bilingual user notice test failed: rc={r_mo2.returncode} out={r_mo2.stdout}")

        # Test E4: Misplaced launcher inside a game directory -> refuses with exit 6 BEFORE modifying VERA.INI or deleting mod-start.txt!
        misplaced_dir = os.path.join(tmpdir, "误放入游戏目录_测试")
        os.makedirs(misplaced_dir, exist_ok=True)
        open(os.path.join(misplaced_dir, "gamemd.exe"), "wb").write(b"MZ")
        open(os.path.join(misplaced_dir, "mod-start.txt"), "wb").write(b"KEEP_ME")
        shutil.copy2(os.path.join(pkg_dir, "_launcher_helper.ps1"), os.path.join(misplaced_dir, "_launcher_helper.ps1"))
        r_misplaced = subprocess.run(
            [ps51, "-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File", os.path.join(misplaced_dir, "_launcher_helper.ps1"), "-Preset", "igpu"],
            capture_output=True, text=True, encoding="utf-8", errors="replace"
        )
        if (
            r_misplaced.returncode != 6
            or os.path.exists(os.path.join(misplaced_dir, "VERA.INI"))
            or open(os.path.join(misplaced_dir, "mod-start.txt"), "rb").read() != b"KEEP_ME"
        ):
            fail(f"Misplaced-in-game-dir zero-modification guard failed: rc={r_misplaced.returncode} out={r_misplaced.stdout}")

        # Test E5: NTFS junction aliasing valid_game -> physical overlap check must reject!
        junction_game = os.path.join(tmpdir, "junction_to_app")
        mklink_res = subprocess.run(["cmd.exe", "/c", "mklink", "/J", junction_game, app_dir], capture_output=True, text=True)
        if mklink_res.returncode == 0:
            sub_in_junc = os.path.join(junction_game, "sub_game")
            os.makedirs(sub_in_junc, exist_ok=True)
            open(os.path.join(sub_in_junc, "gamemd.exe"), "wb").write(b"MZ")
            open(game_path_file, "w", encoding="utf-8").write(sub_in_junc)
            os.remove(os.path.join(app_dir, "VERA.INI"))
            r_junc = subprocess.run(
                [ps51, "-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File", tmp_ps1, "-EnsureReady", "-NonInteractiveTest"],
                capture_output=True, text=True, encoding="utf-8", errors="replace"
            )
            shutil.rmtree(os.path.join(app_dir, "sub_game"), ignore_errors=True)
            subprocess.run(["cmd.exe", "/c", "rmdir", junction_game], capture_output=True)
            if r_junc.returncode != 5 or "与钢铁沙盒自身目录重叠" not in r_junc.stdout:
                fail(f"NTFS junction physical overlap guard failed: rc={r_junc.returncode} out={r_junc.stdout}")
            open(game_path_file, "w", encoding="utf-8").write(valid_game)

        # Test F: Preset switching ("igpu") preserves UTF-8 and clean formatting
        r_preset = subprocess.run(
            [ps51, "-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File", tmp_ps1, "-Preset", "igpu"],
            capture_output=True, text=True, encoding="utf-8", errors="replace"
        )
        if r_preset.returncode != 0:
            fail(f"Preset igpu test failed: rc={r_preset.returncode} out={r_preset.stdout}")
        after_ini = open(os.path.join(app_dir, "VERA.INI"), "r", encoding="utf-8").read()
        if "ScreenWidth=1280" not in after_ini or "RenderInterpolation=no" not in after_ini or "SkirmishCheats=yes" not in after_ini:
            fail(f"Preset igpu corrupted VERA.INI:\n{after_ini}")


def _align4(offset: int) -> int:
    return (offset + 3) & ~3


def _parse_version_node(buf: bytes, off: int, limit: int):
    if off + 6 > limit:
        fail("Truncated VS_VERSIONINFO node header!")
    w_len, w_val_len, w_type = struct.unpack_from("<HHH", buf, off)
    if w_len < 6 or off + w_len > limit:
        fail(f"Invalid VS_VERSIONINFO node length {w_len} at offset {off} (limit={limit})!")
    node_end = off + w_len
    pos = off + 6
    key_chars = []
    found_key_nul = False
    while pos + 2 <= node_end:
        ch = struct.unpack_from("<H", buf, pos)[0]
        pos += 2
        if ch == 0:
            found_key_nul = True
            break
        key_chars.append(chr(ch))
    if not found_key_nul:
        fail(f"Unterminated UTF-16LE szKey in VS_VERSIONINFO at offset {off}!")
    key = "".join(key_chars)
    pad_after_key_end = min(_align4(pos), node_end)
    if any(b != 0 for b in buf[pos:pad_after_key_end]):
        fail(f"Non-zero alignment padding after szKey {key!r} in VS_VERSIONINFO!")
    pos = pad_after_key_end
    val_byte_len = w_val_len * 2 if w_type == 1 else w_val_len
    val_end = pos + val_byte_len
    if val_end > node_end:
        fail(f"VS_VERSIONINFO value exceeds node bounds for key {key!r}!")
    val_bytes = buf[pos:val_end]
    pad_after_val_end = min(_align4(val_end), node_end)
    if any(b != 0 for b in buf[val_end:pad_after_val_end]):
        fail(f"Non-zero alignment padding after value for key {key!r} in VS_VERSIONINFO!")
    pos = pad_after_val_end
    children = []
    while pos + 6 <= node_end:
        child_len = struct.unpack_from("<H", buf, pos)[0]
        if child_len == 0:
            break
        child, next_pos = _parse_version_node(buf, pos, node_end)
        children.append(child)
        next_aligned_sibling = min(_align4(next_pos), node_end)
        if any(b != 0 for b in buf[next_pos:next_aligned_sibling]):
            fail(f"Non-zero inter-sibling alignment padding inside {key!r} in VS_VERSIONINFO!")
        pos = next_aligned_sibling
    if pos < node_end and any(b != 0 for b in buf[pos:node_end]):
        fail(f"Non-zero trailing bytes at end of {key!r} node in VS_VERSIONINFO!")
    return (key, w_type, val_bytes, children), node_end


def _pack_version_node(key: str, w_type: int, val_bytes: bytes, child_blobs: list) -> bytes:
    """Packs a binary VS_VERSIONINFO node (used to construct multi-table & CompanyName negative fixtures)."""
    key_u16 = (key + "\x00").encode("utf-16le")
    body = bytearray(key_u16)
    while (6 + len(body)) % 4 != 0:
        body.append(0)
    w_val_len = (len(val_bytes) // 2) if w_type == 1 else len(val_bytes)
    body.extend(val_bytes)
    for idx, cb in enumerate(child_blobs):
        while (6 + len(body)) % 4 != 0:
            body.append(0)
        body.extend(cb)
        if idx + 1 < len(child_blobs):
            while (6 + len(body)) % 4 != 0:
                body.append(0)
    w_len = 6 + len(body)
    return struct.pack("<HHH", w_len, w_val_len, w_type) + bytes(body)


def _build_vs_version_blob_fixture(fixed_info_bytes: bytes, tables: list) -> bytes:
    """Constructs a complete VS_VERSION_INFO blob from [(table_id, [(k, v), ...]), ...]."""
    table_nodes = []
    for table_id, kv_pairs in tables:
        str_nodes = []
        for k, v in kv_pairs:
            v_u16 = (v + "\x00").encode("utf-16le")
            str_nodes.append(_pack_version_node(k, 1, v_u16, []))
        table_nodes.append(_pack_version_node(table_id, 1, b"", str_nodes))
    sfi_node = _pack_version_node("StringFileInfo", 1, b"", table_nodes)
    var_node = _pack_version_node("Translation", 0, struct.pack("<HH", 0x0000, 0x04B0), [])
    vfi_node = _pack_version_node("VarFileInfo", 1, b"", [var_node])
    return _pack_version_node("VS_VERSION_INFO", 0, fixed_info_bytes, [sfi_node, vfi_node])


def extract_vs_version_tables(vblob: bytes) -> list:
    """
    Extracts every StringTable independently without merging across language tables,
    enforcing canonical UTF-16LE encoding with strictly 1 terminating NUL code unit (no embedded or extra
    trailing NULs) and rejecting multiple StringFileInfo blocks or duplicate keys within any StringTable.
    Returns [(table_id, {key: (decoded_str, raw_val_bytes)}), ...].
    """
    root, end_pos = _parse_version_node(vblob, 0, len(vblob))
    if any(b != 0 for b in vblob[end_pos:]):
        fail("Unexpected non-zero trailing bytes after VS_VERSION_INFO root node!")
    root_key, _, _, children = root
    if root_key != "VS_VERSION_INFO":
        fail(f"Expected root version key 'VS_VERSION_INFO', got {root_key!r}!")
    sfi_blocks = [c_children for c_key, _, _, c_children in children if c_key == "StringFileInfo"]
    if len(sfi_blocks) != 1:
        fail(f"VS_VERSION_INFO must contain exactly 1 StringFileInfo block, found {len(sfi_blocks)}!")
    tables = []
    for t_key, _, _, str_entries in sfi_blocks[0]:
        t_dict = {}
        for s_key, s_type, s_val, _ in str_entries:
            if s_key in t_dict:
                fail(f"Duplicate StringFileInfo key {s_key!r} in StringTable {t_key!r}!")
            if s_type != 1:
                fail(f"Unexpected binary StringFileInfo entry {s_key!r} (wType={s_type}) in StringTable {t_key!r}!")
            if len(s_val) < 2 or len(s_val) % 2 != 0 or s_val[-2:] != b"\x00\x00":
                fail(
                    f"Non-canonical UTF-16LE StringFileInfo entry {s_key!r} in StringTable {t_key!r}: "
                    f"value payload ({len(s_val)} bytes) must end with 1 UTF-16LE NUL terminator!"
                )
            decoded = s_val[:-2].decode("utf-16le", errors="strict")
            if "\x00" in decoded:
                fail(
                    f"Non-canonical UTF-16LE StringFileInfo entry {s_key!r} in StringTable {t_key!r}: "
                    f"contains embedded or extra trailing NUL code unit!"
                )
            t_dict[s_key] = (decoded, s_val)
        tables.append((t_key, t_dict))
    if not tables:
        fail("StringFileInfo contains zero StringTable children!")
    return tables


def verify_rt_version_blobs(version_blobs: list) -> tuple:
    """
    Enforces the exact PE version-resource contract:
    1. Exactly 1 RT_VERSION resource leaf in .rsrc.
    2. VS_FIXEDFILEINFO FileVersion == 1.1.0.0 and ProductVersion == 1.1.0.0.
    3. Every StringTable is validated independently (no table merging):
       - 'CompanyName' MUST be strictly omitted/absent (never present as empty '' or any publisher name).
       - Every key in EXPECTED_VERSION_STRINGS must match the exact canonical UTF-16LE bytes
         including its single terminating NUL `(req_v + "\\x00").encode("utf-16le")`.
    4. Strictly 1 StringTable with exact literal case-sensitive ID '000004b0'.
    """
    if len(version_blobs) != 1:
        fail(f"PE .rsrc must contain exactly 1 RT_VERSION resource (type 16), found {len(version_blobs)}!")
    vblob = version_blobs[0]
    root, _ = _parse_version_node(vblob, 0, len(vblob))
    fixed_bytes = root[2]
    if len(fixed_bytes) < 52 or fixed_bytes[:4] != b"\xbd\x04\xef\xfe":
        fail("VS_FIXEDFILEINFO signature missing or truncated in RT_VERSION!")
    vals = struct.unpack_from("<13I", fixed_bytes, 0)
    fv_str = f"{vals[2]>>16}.{vals[2]&0xFFFF}.{vals[3]>>16}.{vals[3]&0xFFFF}"
    pv_str = f"{vals[4]>>16}.{vals[4]&0xFFFF}.{vals[5]>>16}.{vals[5]&0xFFFF}"
    if fv_str != f"{EXPECTED_VERSION}.0" or pv_str != f"{EXPECTED_VERSION}.0":
        fail(f"PE VS_FIXEDFILEINFO version must be {EXPECTED_VERSION}.0, got FileVersion={fv_str}, ProductVersion={pv_str}!")

    tables = extract_vs_version_tables(vblob)
    for t_idx, (t_key, t_dict) in enumerate(tables):
        if "CompanyName" in t_dict:
            fail(
                f"PE StringTable[{t_idx}] ({t_key!r}) must strictly omit 'CompanyName' "
                f"(found CompanyName={t_dict['CompanyName'][0]!r}); neither publisher claims nor empty CompanyName keys are allowed!"
            )
        for req_k, req_v in EXPECTED_VERSION_STRINGS.items():
            if req_k not in t_dict:
                fail(f"PE StringTable[{t_idx}] ({t_key!r}) is missing required key {req_k!r}!")
            got_str, got_raw = t_dict[req_k]
            canonical_raw = (req_v + "\x00").encode("utf-16le")
            if got_raw != canonical_raw or got_str != req_v:
                fail(
                    f"PE StringTable[{t_idx}] ({t_key!r}) StringFileInfo[{req_k!r}] "
                    f"must equal canonical UTF-16LE {req_v!r}, got {got_str!r} (raw_len={len(got_raw)}, expected_len={len(canonical_raw)})!"
                )
        extra_keys = sorted(set(t_dict.keys()) - set(EXPECTED_VERSION_STRINGS.keys()))
        if extra_keys:
            fail(f"PE StringTable[{t_idx}] ({t_key!r}) contains unexpected extra keys: {extra_keys}!")

    if len(tables) != 1 or tables[0][0] != EXPECTED_STRING_TABLE_ID:
        fail(
            f"PE StringFileInfo must contain strictly 1 StringTable with exact literal ID {EXPECTED_STRING_TABLE_ID!r}, "
            f"got {[t[0] for t in tables]}!"
        )
    decoded_only = {k: v[0] for k, v in tables[0][1].items()}
    return fv_str, decoded_only, fixed_bytes


def parse_pe_and_verify(exe_bytes: bytes, patch_icon_bytes: bytes, expected_commit: str, expected_nb: str):
    if exe_bytes[:2] != b"MZ":
        fail("IronSandbox.exe does not start with MZ!")
    pe_off = struct.unpack_from("<I", exe_bytes, 0x3C)[0]
    if exe_bytes[pe_off : pe_off + 4] != b"PE\x00\x00":
        fail("IronSandbox.exe invalid PE signature!")

    _, num_sec, _, _, _, opt_sz, _ = struct.unpack_from("<HHIIIHH", exe_bytes, pe_off + 4)
    opt_off = pe_off + 24
    magic = struct.unpack_from("<H", exe_bytes, opt_off)[0]
    dd_off = opt_off + (112 if magic == 0x20B else 96)
    num_rva = struct.unpack_from("<I", exe_bytes, dd_off - 4)[0]
    data_dirs = [struct.unpack_from("<II", exe_bytes, dd_off + i * 8) for i in range(min(num_rva, 16))]

    sec_off = opt_off + opt_sz
    sections = []
    for i in range(num_sec):
        raw_s = exe_bytes[sec_off + i * 40 : sec_off + (i + 1) * 40]
        sname = raw_s[:8].rstrip(b"\x00").decode("ascii", errors="replace")
        vsz, va, rsz, rptr, _, _, _, _, schars = struct.unpack_from("<IIIIIIHHI", raw_s, 8)
        sections.append((sname, va, vsz, rptr, rsz, schars))

    def rva_to_off(rva: int):
        for _, va, vsz, rptr, rsz, _ in sections:
            if va <= rva < va + max(vsz, rsz):
                off = rptr + (rva - va)
                if off < rptr + rsz:
                    return off
        return None

    # 1. Check ALL RSDS PDB paths (not just the last record)
    pdb_paths = []
    if len(data_dirs) > 6 and data_dirs[6][0] != 0:
        dbg_rva, dbg_sz = data_dirs[6]
        dbg_off = rva_to_off(dbg_rva)
        for i in range(dbg_sz // 28):
            _, _, _, _, d_type, d_sz, _, d_ptr = struct.unpack_from("<IIHHIIII", exe_bytes, dbg_off + i * 28)
            if d_type == 2:
                cv = exe_bytes[d_ptr : d_ptr + d_sz]
                if cv[:4] == b"RSDS":
                    pdb_paths.append(cv[24:].split(b"\x00")[0].decode("utf-8", errors="replace"))
    if not pdb_paths or any(p != "iron_sandbox.pdb" for p in pdb_paths):
        fail(f"Every PE RSDS PDB path must be 'iron_sandbox.pdb', got {pdb_paths!r}!")
    pdb_path = pdb_paths[0]

    # 2. Extract expected icon frame metadata + hashes from src/app/patch_icon.ico
    if sha256_bytes(patch_icon_bytes) != EXPECTED_PATCH_ICON_SHA256:
        fail(f"src/app/patch_icon.ico SHA-256 mismatch: {sha256_bytes(patch_icon_bytes)}")
    ico_rsv, ico_type, ico_cnt = struct.unpack_from("<HHH", patch_icon_bytes, 0)
    if ico_rsv != 0 or ico_type != 1 or ico_cnt != 6:
        fail(f"Unexpected patch_icon.ico header: rsv={ico_rsv}, type={ico_type}, count={ico_cnt}")
    expected_ico_specs = []
    for i in range(ico_cnt):
        iw, ih, _, _, _, _, bir, boff = struct.unpack_from("<BBBBHHII", patch_icon_bytes, 6 + i * 16)
        fhash = sha256_bytes(patch_icon_bytes[boff : boff + bir])
        expected_ico_specs.append((iw, ih, bir, fhash))

    # 3. Walk PE .rsrc directory for RT_ICON (3), RT_GROUP_ICON (14), and RT_VERSION (16)
    if len(data_dirs) <= 2 or data_dirs[2][0] == 0:
        fail("IronSandbox.exe has NO PE .rsrc resource directory!")
    rsrc_off = rva_to_off(data_dirs[2][0])
    rsrc_leaves = []

    def walk_rsrc(rel_off, path_t):
        base = rsrc_off + rel_off
        _, _, _, _, n_named, n_id = struct.unpack_from("<IIHHHH", exe_bytes, base)
        for idx in range(n_named + n_id):
            nid, otd = struct.unpack_from("<II", exe_bytes, base + 16 + idx * 8)
            if otd & 0x80000000:
                walk_rsrc(otd & 0x7FFFFFFF, path_t + (nid,))
            else:
                doff = rsrc_off + otd
                drva, dsz, _, _ = struct.unpack_from("<IIII", exe_bytes, doff)
                foff = rva_to_off(drva)
                rsrc_leaves.append((path_t + (nid,), foff, exe_bytes[foff : foff + dsz]))

    walk_rsrc(0, ())
    pe_icons_by_id = {}
    group_icon_blobs = []
    version_blobs = []
    version_offsets = []
    for pt, foff, blob in rsrc_leaves:
        if pt[0] == 3:
            icon_id = pt[1]
            bh = sha256_bytes(blob)
            if bh == FORBIDDEN_EA_STAR_256_SHA256:
                fail("EA retail Red Alert 2 red-star icon detected in PE .rsrc!")
            if icon_id in pe_icons_by_id:
                fail(f"Duplicate RT_ICON resource ID {icon_id} in PE .rsrc!")
            pe_icons_by_id[icon_id] = blob
        elif pt[0] == 14:
            group_icon_blobs.append(blob)
        elif pt[0] == 16:
            version_blobs.append(blob)
            version_offsets.append((foff, len(blob)))

    # Require RT_GROUP_ICON and verify every GRPICONDIRENTRY reference against RT_ICON and patch_icon.ico
    if len(group_icon_blobs) != 1:
        fail(f"PE .rsrc must contain exactly 1 RT_GROUP_ICON resource (type 14), found {len(group_icon_blobs)}!")
    gblob = group_icon_blobs[0]
    if len(gblob) < 6:
        fail("Truncated RT_GROUP_ICON header!")
    g_rsv, g_type, g_cnt = struct.unpack_from("<HHH", gblob, 0)
    if g_rsv != 0 or g_type != 1 or g_cnt != ico_cnt or len(gblob) < 6 + g_cnt * 14:
        fail(f"Invalid RT_GROUP_ICON GRPICONDIR: rsv={g_rsv}, type={g_type}, count={g_cnt}, len={len(gblob)}!")
    actual_group_specs = []
    referenced_icon_ids = []
    for i in range(g_cnt):
        gw, gh, _, _, _, _, gbytes, gnid = struct.unpack_from("<BBBBHHIH", gblob, 6 + i * 14)
        if gnid not in pe_icons_by_id:
            fail(f"RT_GROUP_ICON entry {i} references missing RT_ICON ID {gnid}!")
        frame_blob = pe_icons_by_id[gnid]
        if len(frame_blob) != gbytes:
            fail(f"RT_GROUP_ICON entry {i} (ID {gnid}) size mismatch: dir={gbytes}, payload={len(frame_blob)}!")
        referenced_icon_ids.append(gnid)
        actual_group_specs.append((gw, gh, gbytes, sha256_bytes(frame_blob)))
    if set(referenced_icon_ids) != set(pe_icons_by_id.keys()):
        fail(f"Unreferenced or mismatched RT_ICON IDs: group={referenced_icon_ids}, icons={sorted(pe_icons_by_id.keys())}!")
    if sorted(actual_group_specs) != sorted(expected_ico_specs):
        fail(f"RT_GROUP_ICON resolved frames {actual_group_specs} != patch_icon.ico {expected_ico_specs}!")

    # Enforce single RT_VERSION, per-table exact key-value identity, and omitted CompanyName
    fv_str, vstrings, fixed_info_bytes = verify_rt_version_blobs(version_blobs)

    # 4. Full ASCII/UTF-8 & UTF-16LE forbidden string scan (redacted in logs)
    for idx, term in enumerate(FORBIDDEN_BINARY_TERMS):
        b_utf8 = term.encode("utf-8")
        b_u16 = term.encode("utf-16le")
        idx8 = exe_bytes.find(b_utf8)
        if idx8 != -1:
            fail(f"Forbidden UTF-8/ASCII term (#{idx + 1}, len={len(term)}) found in IronSandbox.exe at offset 0x{idx8:x}!")
        idx16 = exe_bytes.find(b_u16)
        if idx16 != -1:
            fail(f"Forbidden UTF-16LE term (#{idx + 1}, len={len(term)}) found in IronSandbox.exe at offset 0x{idx16:x}!")
        if term.isascii():
            m = re.search(re.escape(term.encode("ascii")), exe_bytes, re.IGNORECASE)
            if m:
                fail(f"Forbidden case-insensitive ASCII term (#{idx + 1}, len={len(term)}) found in IronSandbox.exe at offset 0x{m.start():x}!")

    # 5. Verify embedded VERA20K_SOURCE contains immutable commit link and VERA20K_NETWORK_BUILD matches tag
    expected_src_url = f"https://github.com/Yanami-manba/iron-sandbox/tree/{expected_commit}".encode("utf-8")
    if expected_src_url not in exe_bytes:
        fail(f"IronSandbox.exe does not embed immutable VERA20K_SOURCE URL {expected_src_url.decode()}!")

    if expected_nb.encode("ascii") not in exe_bytes:
        fail(f"IronSandbox.exe does not embed expected VERA20K_NETWORK_BUILD {expected_nb}!")

    # 6. Verify version 1.1.0 in User-Agent & startup string, zero stale 1.0.x versions, and embedded bilingual notice URLs
    for stale_ver in (
        b"IronSandbox/1.0.1", b"IronSandbox/1.0.2", b"IronSandbox/1.0.3",
        b"IronSandbox v1.0.1", b"IronSandbox v1.0.2", b"IronSandbox v1.0.3",
        b"IronSandbox 1.0.1", b"IronSandbox 1.0.2", b"IronSandbox 1.0.3",
    ):
        if stale_ver in exe_bytes:
            fail(f"Stale version string {stale_ver.decode()} found in IronSandbox.exe!")
    if f"IronSandbox/{EXPECTED_VERSION}".encode("ascii") not in exe_bytes:
        fail(f"Expected User-Agent IronSandbox/{EXPECTED_VERSION} not found in IronSandbox.exe!")
    if b"https://mentalomega.com" not in exe_bytes or b"https://github.com/Yanami-manba/iron-sandbox/issues" not in exe_bytes:
        fail("IronSandbox.exe is missing embedded bilingual notice URLs (mentalomega.com / iron-sandbox/issues)!")

    return {
        "pdb": pdb_path,
        "fixed_version": fv_str,
        "icon_frames": len(referenced_icon_ids),
        "network_build": expected_nb,
        "rsrc_off": rsrc_off,
        "version_span": version_offsets[0],
        "version_strings": vstrings,
        "fixed_info_bytes": fixed_info_bytes,
    }


def verify_gate09_negative_fixtures(exe_bytes: bytes, patch_icon_bytes: bytes, expected_commit: str, expected_nb: str, pe_info: dict):
    """
    Proves Gate 09 rejects:
      (1) missing RT_GROUP_ICON,
      (2) wrong ProductName in PE RT_VERSION,
      (3) conflicting multi-table StringFileInfo (first table 'VERA20K', second table 'IronSandbox'),
      (4) CompanyName present as upstream author ('Halvor Nikolai Rusten') OR present as empty string (''),
      (5) multiple RT_VERSION resource blobs.
    """
    # Negative Fixture 1: Change top-level .rsrc entry type 14 (RT_GROUP_ICON) -> 99
    mut_no_group = bytearray(exe_bytes)
    rsrc_off = pe_info["rsrc_off"]
    _, _, _, _, n_named, n_id = struct.unpack_from("<IIHHHH", mut_no_group, rsrc_off)
    replaced_group = False
    for idx in range(n_named + n_id):
        e_off = rsrc_off + 16 + idx * 8
        nid, _ = struct.unpack_from("<II", mut_no_group, e_off)
        if nid == 14:
            struct.pack_into("<I", mut_no_group, e_off, 99)
            replaced_group = True
            break
    if not replaced_group:
        fail("Negative fixture setup failed: could not locate top-level RT_GROUP_ICON entry 14!")
    try:
        parse_pe_and_verify(bytes(mut_no_group), patch_icon_bytes, expected_commit, expected_nb)
    except ReleaseCheckError as err:
        if "RT_GROUP_ICON" not in str(err):
            fail(f"Negative fixture 1 rejected for unexpected reason: {err}")
    else:
        fail("Gate 09 negative fixture 1 failed: accepted PE missing RT_GROUP_ICON!")

    # Negative Fixture 2: Corrupt StringFileInfo ProductName 'IronSandbox' -> 'VERA20K' inside PE RT_VERSION blob
    mut_bad_prod = bytearray(exe_bytes)
    v_off, v_len = pe_info["version_span"]
    target_seq = "ProductName\x00".encode("utf-16le")
    val_seq = "IronSandbox\x00".encode("utf-16le")
    bad_seq = "VERA20K\x00\x00\x00\x00\x00".encode("utf-16le")
    v_slice = bytes(mut_bad_prod[v_off : v_off + v_len])
    k_pos = v_slice.find(target_seq)
    v_pos = v_slice.find(val_seq, k_pos if k_pos != -1 else 0)
    if k_pos == -1 or v_pos == -1:
        fail("Negative fixture setup failed: could not locate ProductName=IronSandbox in RT_VERSION!")
    mut_bad_prod[v_off + v_pos : v_off + v_pos + len(val_seq)] = bad_seq
    try:
        parse_pe_and_verify(bytes(mut_bad_prod), patch_icon_bytes, expected_commit, expected_nb)
    except ReleaseCheckError as err:
        if "ProductName" not in str(err):
            fail(f"Negative fixture 2 rejected for unexpected reason: {err}")
    else:
        fail("Gate 09 negative fixture 2 failed: accepted PE with ProductName='VERA20K'!")

    # Negative Fixture 3: Conflicting first StringTable ('040904b0' ProductName='VERA20K') + valid second StringTable ('000004b0')
    fixed_info_bytes = pe_info["fixed_info_bytes"]
    valid_kv = list(EXPECTED_VERSION_STRINGS.items())
    bad_first_kv = [(k, "VERA20K" if k == "ProductName" else v) for k, v in valid_kv]
    multi_table_blob = _build_vs_version_blob_fixture(
        fixed_info_bytes,
        [("040904b0", bad_first_kv), (EXPECTED_STRING_TABLE_ID, valid_kv)],
    )
    try:
        verify_rt_version_blobs([multi_table_blob])
    except ReleaseCheckError as err:
        if "StringTable[0]" not in str(err) or "ProductName" not in str(err):
            fail(f"Negative fixture 3 rejected for unexpected reason: {err}")
    else:
        fail("Gate 09 negative fixture 3 failed: accepted conflicting multi-table ProductName!")

    # Negative Fixture 4a & 4b: Ensure fork never misattributes PE CompanyName to upstream author or empty string
    for disallowed_company_name in ("Halvor Nikolai Rusten", ""):
        company_blob = _build_vs_version_blob_fixture(
            fixed_info_bytes,
            [(EXPECTED_STRING_TABLE_ID, valid_kv + [("CompanyName", disallowed_company_name)])],
        )
        try:
            verify_rt_version_blobs([company_blob])
        except ReleaseCheckError as err:
            if "CompanyName" not in str(err):
                fail(f"Negative fixture 4 ({disallowed_company_name!r}) rejected for unexpected reason: {err}")
        else:
            fail(f"Gate 09 negative fixture 4 failed: accepted StringTable with CompanyName={disallowed_company_name!r}!")

    # Negative Fixture 5: Multiple RT_VERSION blobs must fail
    orig_vblob = bytes(exe_bytes[v_off : v_off + v_len])
    try:
        verify_rt_version_blobs([orig_vblob, orig_vblob])
    except ReleaseCheckError as err:
        if "exactly 1 RT_VERSION" not in str(err):
            fail(f"Negative fixture 5 rejected for unexpected reason: {err}")
    else:
        fail("Gate 09 negative fixture 5 failed: accepted multiple RT_VERSION blobs!")

    # Negative Fixture 6: Extra trailing NUL code unit in ProductName ('IronSandbox\x00') must fail
    extra_nul_kv = [(k, "IronSandbox\x00" if k == "ProductName" else v) for k, v in valid_kv]
    extra_nul_blob = _build_vs_version_blob_fixture(
        fixed_info_bytes,
        [(EXPECTED_STRING_TABLE_ID, extra_nul_kv)],
    )
    try:
        verify_rt_version_blobs([extra_nul_blob])
    except ReleaseCheckError as err:
        if "NUL" not in str(err):
            fail(f"Negative fixture 6 rejected for unexpected reason: {err}")
    else:
        fail("Gate 09 negative fixture 6 failed: accepted non-canonical double-NUL ProductName!")

    # Negative Fixture 7: Non-canonical uppercase StringTable ID '000004B0' must fail
    upper_table_blob = _build_vs_version_blob_fixture(
        fixed_info_bytes,
        [("000004B0", valid_kv)],
    )
    try:
        verify_rt_version_blobs([upper_table_blob])
    except ReleaseCheckError as err:
        if "000004B0" not in str(err):
            fail(f"Negative fixture 7 rejected for unexpected reason: {err}")
    else:
        fail("Gate 09 negative fixture 7 failed: accepted uppercase StringTable ID '000004B0'!")

    # Positive + Negative Fixture 8/9: Layout-matched zero inter-sibling padding passes;
    # mutating ONLY the 2-byte inter-sibling alignment gap between FileDescription (wLength=114, 114%4==2)
    # and FileVersion to 0xFF 0xFF must fail both verify_rt_version_blobs and full PE parse_pe_and_verify!
    positive_pad_blob = _build_vs_version_blob_fixture(
        fixed_info_bytes,
        [(EXPECTED_STRING_TABLE_ID, valid_kv)],
    )
    verify_rt_version_blobs([positive_pad_blob])

    fd_node_bytes = _pack_version_node(
        "FileDescription",
        1,
        (EXPECTED_VERSION_STRINGS["FileDescription"] + "\x00").encode("utf-16le"),
        [],
    )
    fv_node_bytes = _pack_version_node(
        "FileVersion",
        1,
        (EXPECTED_VERSION_STRINGS["FileVersion"] + "\x00").encode("utf-16le"),
        [],
    )
    if len(fd_node_bytes) % 4 != 2:
        fail(f"Expected FileDescription node length % 4 == 2 for inter-sibling padding test, got {len(fd_node_bytes)}!")
    fd_pos_in_fixture = positive_pad_blob.find(fd_node_bytes + b"\x00\x00" + fv_node_bytes)
    if fd_pos_in_fixture == -1:
        fail("Could not locate 2-byte zero inter-sibling gap between FileDescription and FileVersion in positive fixture!")
    pad_gap_off = fd_pos_in_fixture + len(fd_node_bytes)
    bad_sibling_pad_blob = bytearray(positive_pad_blob)
    bad_sibling_pad_blob[pad_gap_off : pad_gap_off + 2] = b"\xff\xff"
    try:
        verify_rt_version_blobs([bytes(bad_sibling_pad_blob)])
    except ReleaseCheckError as err:
        if "inter-sibling alignment padding" not in str(err):
            fail(f"Negative fixture 9 (blob) rejected for unexpected reason: {err}")
    else:
        fail("Gate 09 negative fixture 9 failed: accepted non-zero 0xFF 0xFF inter-sibling alignment padding in blob!")

    # Also test mutating the real compiled PE's inter-sibling gap inside RT_VERSION
    real_vslice = bytes(exe_bytes[v_off : v_off + v_len])
    real_fd_pos = real_vslice.find(fd_node_bytes + b"\x00\x00")
    if real_fd_pos == -1 or real_fd_pos + len(fd_node_bytes) + 2 >= len(real_vslice):
        fail("Could not locate 2-byte zero inter-sibling gap after FileDescription in shipped PE RT_VERSION!")
    mut_bad_pad_exe = bytearray(exe_bytes)
    real_pad_off = v_off + real_fd_pos + len(fd_node_bytes)
    mut_bad_pad_exe[real_pad_off : real_pad_off + 2] = b"\xff\xff"
    try:
        parse_pe_and_verify(bytes(mut_bad_pad_exe), patch_icon_bytes, expected_commit, expected_nb)
    except ReleaseCheckError as err:
        if "inter-sibling alignment padding" not in str(err):
            fail(f"Negative fixture 9 (PE) rejected for unexpected reason: {err}")
    else:
        fail("Gate 09 negative fixture 9 failed: accepted non-zero 0xFF 0xFF inter-sibling alignment padding in PE!")


def write_deterministic_zip(dest_zip_path: str, entries_with_sources: list):
    """Writes a deterministic ZIP archive with canonical 2026-12-17 timestamps and DEFLATE level 9."""
    for _, src_file in entries_with_sources:
        if not os.path.isfile(src_file):
            fail(f"Missing allowlisted release file: {src_file}")

    with zipfile.ZipFile(dest_zip_path, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=CANONICAL_COMPRESSLEVEL) as zf:
        for arcname, src_file in entries_with_sources:
            raw_bytes = open(src_file, "rb").read()
            zi = zipfile.ZipInfo(filename=arcname, date_time=CANONICAL_ZIP_DATE_TIME)
            zi.compress_type = zipfile.ZIP_DEFLATED
            zi.create_system = CANONICAL_CREATE_SYSTEM
            zi.external_attr = CANONICAL_EXTERNAL_ATTR
            zf.writestr(zi, raw_bytes, compress_type=zipfile.ZIP_DEFLATED, compresslevel=CANONICAL_COMPRESSLEVEL)


def stage_and_promote_zip(final_zip_path: str, entries_with_sources: list, verifier_fn):
    """
    Fail-closed atomic staging:
    Builds and verifies a temporary archive on the destination filesystem, and replaces
    final_zip_path ONLY AFTER verifier_fn succeeds. Any failure leaves final_zip_path untouched.
    """
    out_dir = os.path.dirname(os.path.abspath(final_zip_path))
    os.makedirs(out_dir, exist_ok=True)
    fd, staged_zip_path = tempfile.mkstemp(
        prefix=f".{os.path.basename(final_zip_path)}.staging.",
        suffix=".tmp",
        dir=out_dir,
    )
    os.close(fd)
    try:
        write_deterministic_zip(staged_zip_path, entries_with_sources)
        result = verifier_fn(staged_zip_path)
        os.replace(staged_zip_path, final_zip_path)
        return result
    except BaseException:
        if os.path.exists(staged_zip_path):
            try:
                os.remove(staged_zip_path)
            except OSError:
                pass
        raise


def verify_zip_determinism_and_atomic_staging(repo_root: str, pkg_dir: str):
    """
    Self-tests deterministic ZIP bytes across different file mtimes and atomic staging
    (deliberate post-write failure leaves previous accepted ZIP untouched).
    """
    sample_inputs = []
    for arcname, origin, rel in ALLOWLIST_ENTRIES:
        if origin == "repo":
            sample_inputs.append((arcname, os.path.join(repo_root, rel)))
        elif origin == "pkg":
            sample_inputs.append((arcname, os.path.join(pkg_dir, rel)))
    sample_inputs.append(("patch_icon.ico", os.path.join(repo_root, "src", "app", "patch_icon.ico")))

    with tempfile.TemporaryDirectory(prefix="ironsandbox_repro_gate_") as tmp:
        dir_a = os.path.join(tmp, "tree_2021")
        dir_b = os.path.join(tmp, "tree_2026")
        entries_a = []
        entries_b = []
        for idx, (arcname, src) in enumerate(sample_inputs):
            fa = os.path.join(dir_a, f"f_{idx}")
            fb = os.path.join(dir_b, f"f_{idx}")
            os.makedirs(os.path.dirname(fa), exist_ok=True)
            os.makedirs(os.path.dirname(fb), exist_ok=True)
            raw = open(src, "rb").read()
            open(fa, "wb").write(raw)
            open(fb, "wb").write(raw)
            os.utime(fa, (1609459200, 1609459200))  # 2021-01-01 00:00:00 UTC
            os.utime(fb, (1798675198, 1798675198))  # 2026-12-30 23:59:58 UTC
            entries_a.append((arcname, fa))
            entries_b.append((arcname, fb))

        zip_a = os.path.join(tmp, "out_a.zip")
        zip_b = os.path.join(tmp, "out_b.zip")
        write_deterministic_zip(zip_a, entries_a)
        write_deterministic_zip(zip_b, entries_b)
        if open(zip_a, "rb").read() != open(zip_b, "rb").read():
            fail("ZIP determinism self-test failed: identical bytes with different mtimes produced different ZIPs!")

        # Atomic staging failure-path test: deliberate verification failure must leave existing release ZIP untouched
        stage_dir = os.path.join(tmp, "release_dir")
        os.makedirs(stage_dir, exist_ok=True)
        accepted_zip = os.path.join(stage_dir, ZIP_FILENAME)
        sentinel_bytes = b"ACCEPTED_PREVIOUS_RELEASE_SENTINEL"
        open(accepted_zip, "wb").write(sentinel_bytes)

        def _deliberate_fail(_staged_path: str):
            fail("deliberate post-archive gate failure")

        try:
            stage_and_promote_zip(accepted_zip, entries_a, _deliberate_fail)
        except ReleaseCheckError:
            pass
        else:
            fail("Atomic staging self-test failed: stage_and_promote_zip did not propagate gate failure!")

        if not os.path.isfile(accepted_zip) or open(accepted_zip, "rb").read() != sentinel_bytes:
            fail("Atomic staging self-test failed: failed build overwrote or deleted previous accepted ZIP!")
        leftovers = [n for n in os.listdir(stage_dir) if n != ZIP_FILENAME]
        if leftovers:
            fail(f"Atomic staging self-test failed: leftover staging files were not cleaned up: {leftovers}!")


def run_build(args):
    pkg_dir = os.path.dirname(os.path.abspath(__file__))
    repo_root = os.path.dirname(pkg_dir)
    verify_packaging_scripts_and_texts(pkg_dir, repo_root=repo_root)
    verify_zero_external_assets_gate_contract()
    verify_zip_determinism_and_atomic_staging(repo_root, pkg_dir)
    verify_ref_namespace_contract()
    verify_cargo_artifact_selector_contract()
    ok(1, "Packaging scripts & texts passed BOM, CRLF, pure-ASCII .bat, Ares notice, PS5.1 CP936 self-repair, ref contract, artifact selector, and ZIP determinism/staging self-tests.")

    if args.verify_scripts_only:
        print("[SUCCESS] --verify-scripts-only completed all checks cleanly.")
        return

    out_dir = args.output_dir or os.path.join(repo_root, "releases")
    zip_out_path = os.path.join(out_dir, ZIP_FILENAME)

    # Gate 2: Clean Git tree, exact tag match, tracked allowlist, and excluded ARR/workflow/installer paths
    st = subprocess.run(["git", "-C", repo_root, "status", "--porcelain"], capture_output=True, text=True, check=True)
    if st.stdout.strip():
        fail(f"Git working tree is dirty! Commit all changes before building release:\n{st.stdout}")
    head_sha = subprocess.run(["git", "-C", repo_root, "rev-parse", "HEAD"], capture_output=True, text=True, check=True).stdout.strip()
    tag_commit = subprocess.run(
        ["git", "-C", repo_root, "rev-parse", f"refs/tags/{EXPECTED_TAG}^{{commit}}"],
        capture_output=True, text=True
    )
    if tag_commit.returncode != 0 or tag_commit.stdout.strip() != head_sha:
        fail(f"HEAD ({head_sha}) does not match release tag refs/tags/{EXPECTED_TAG} ({tag_commit.stdout.strip()})!")

    tracked_out = subprocess.run(
        ["git", "-C", repo_root, "-c", "core.quotePath=false", "ls-tree", "-r", "--name-only", "HEAD"],
        capture_output=True, text=True, encoding="utf-8", check=True
    )
    raw_tracked = set(tracked_out.stdout.splitlines())
    for _, origin, rel in ALLOWLIST_ENTRIES:
        if origin == "repo" and rel not in raw_tracked:
            fail(f"Allowlisted repo file {rel!r} is NOT tracked in Git HEAD!")
        elif origin == "pkg" and f"packaging/{rel}" not in raw_tracked:
            fail(f"Allowlisted packaging file 'packaging/{rel}' is NOT tracked in Git HEAD (check .gitignore)!")
    for req_tracked in ("packaging/build_release.py", "src/app/patch_icon.ico"):
        if req_tracked not in raw_tracked:
            fail(f"Required build input {req_tracked!r} is NOT tracked in Git HEAD!")
    for tp in raw_tracked:
        if tp in EXCLUDED_HEAD_TREE_PATHS or tp.startswith(EXCLUDED_HEAD_TREE_PREFIXES):
            fail(f"Excluded upstream asset/workflow/agent path {tp!r} is still present in Git HEAD!")
        if "/" not in tp and tp.lower().endswith(".md") and tp not in ALLOWED_ROOT_MARKDOWN_FILES:
            fail(f"Unexpected root markdown file {tp!r} is tracked in Git HEAD (allowed: {sorted(ALLOWED_ROOT_MARKDOWN_FILES)})!")
    ok(2, f"Git tree is 100% clean, HEAD == refs/tags/{EXPECTED_TAG} ({head_sha}), tracked inputs verified, and excluded ARR/workflow/installer paths absent.")

    # Gate 3: Verify single-commit topology on upstream 901533b and ref namespace policy
    parent_sha = subprocess.run(["git", "-C", repo_root, "rev-parse", "HEAD~1"], capture_output=True, text=True, check=True).stdout.strip()
    if parent_sha != UPSTREAM_BASELINE_COMMIT:
        fail(f"HEAD~1 ({parent_sha}) must equal upstream baseline {UPSTREAM_BASELINE_COMMIT}!")
    rev_count = int(subprocess.run(["git", "-C", repo_root, "rev-list", "--count", "HEAD"], capture_output=True, text=True, check=True).stdout.strip())
    if rev_count != EXPECTED_TOTAL_COMMITS:
        fail(f"Expected {EXPECTED_TOTAL_COMMITS} total commits (15,138 upstream + 1 derivative), got {rev_count}!")
    refs_out = subprocess.run(["git", "-C", repo_root, "show-ref"], capture_output=True, text=True, check=True).stdout.strip().splitlines()
    ref_names = [line.split()[1] for line in refs_out if line.strip()]
    validate_git_ref_namespace(ref_names, strict_maintainer_refs=args.strict_maintainer_refs)
    ref_mode_label = "strict-maintainer-2ref" if args.strict_maintainer_refs else "downstream-clone-compatible"
    ok(3, f"Single-commit derivative topology on {UPSTREAM_BASELINE_COMMIT[:12]} ({rev_count} commits, mode={ref_mode_label}) verified.")

    # Gate 4: Compute expected VERA20K_NETWORK_BUILD from clean tagged tree (enforcing zero untracked/ignored stray files)
    expected_nb = compute_expected_network_build(repo_root, tracked_set=raw_tracked)
    ok(4, f"Computed clean tree VERA20K_NETWORK_BUILD = {expected_nb}.")

    # Gate 5: Compile release binary with strict path remapping, PDB override, and immutable VERA20K_COMMIT
    env = os.environ.copy()
    user_profile = env.get("USERPROFILE", r"C:\Users\user")
    cargo_home = env.get("CARGO_HOME", os.path.join(user_profile, ".cargo"))
    rustup_home = env.get("RUSTUP_HOME", os.path.join(user_profile, ".rustup"))
    remap_pairs = [
        (cargo_home, "/cargo"),
        (rustup_home, "/rustup"),
        (repo_root, "/src/iron-sandbox"),
        (user_profile, "/user"),
    ]
    if env.get("CARGO_TARGET_DIR"):
        remap_pairs.insert(0, (os.path.abspath(env["CARGO_TARGET_DIR"]), "/cargo-target"))
    rustflags_parts = []
    for src_p, dst_p in remap_pairs:
        rustflags_parts.append(f"--remap-path-prefix={src_p}={dst_p}")
        slash_p = src_p.replace("\\", "/")
        if slash_p != src_p:
            rustflags_parts.append(f"--remap-path-prefix={slash_p}={dst_p}")
    rustflags_parts.append("-C")
    rustflags_parts.append("link-arg=/PDBALTPATH:iron_sandbox.pdb")

    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(rustflags_parts)
    env.pop("RUSTFLAGS", None)
    env["VERA20K_COMMIT"] = head_sha
    env["PATCH_SOURCE_URL"] = (
        f"https://github.com/Yanami-manba/iron-sandbox/tree/{head_sha} "
        f"(基于 GPLv3 开源项目 VERA20K 的非官方单机衍生版)"
    )

    cargo_bin_dir = os.path.join(cargo_home, "bin")
    if os.path.isdir(cargo_bin_dir):
        env["PATH"] = cargo_bin_dir + os.pathsep + env.get("PATH", "")
    cargo_exe = shutil.which("cargo", path=env.get("PATH")) or os.path.join(cargo_bin_dir, "cargo.exe")

    print(f"[BUILD] Running cargo build --release --no-default-features --bin IronSandbox (commit={head_sha[:12]})...")
    cargo_proc = subprocess.Popen(
        [
            cargo_exe,
            "build",
            "--release",
            "--no-default-features",
            "--bin",
            "IronSandbox",
            "--message-format=json-render-diagnostics",
        ],
        cwd=repo_root,
        env=env,
        stdout=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    assert cargo_proc.stdout is not None
    cargo_json_lines = list(cargo_proc.stdout)
    cargo_rc = cargo_proc.wait()
    if cargo_rc != 0:
        fail(f"cargo build exited with non-zero status {cargo_rc}!")
    post_st = subprocess.run(["git", "-C", repo_root, "status", "--porcelain"], capture_output=True, text=True, check=True)
    if post_st.stdout.strip():
        fail(f"cargo build dirtied tracked repository state:\n{post_st.stdout}")
    exe_path = select_cargo_executable_from_jsonl(cargo_json_lines, "IronSandbox")
    if not os.path.isfile(exe_path):
        fail(f"Cargo-reported compiled binary missing on disk at {exe_path}!")
    ok(5, f"Compiled IronSandbox.exe ({os.path.getsize(exe_path):,} bytes, relpath={os.path.relpath(exe_path, repo_root)}, sha256={sha256_file(exe_path)}).")

    # Resolve 13 allowlisted source paths
    entries_with_sources = []
    for arcname, origin, rel in ALLOWLIST_ENTRIES:
        if origin == "repo":
            src_file = os.path.join(repo_root, rel)
        elif origin == "pkg":
            src_file = os.path.join(pkg_dir, rel)
        elif origin == "bin":
            src_file = exe_path
        else:
            fail(f"Unknown allowlist origin {origin}")
        entries_with_sources.append((arcname, src_file))

    def verify_staged_archive(staged_zip_path: str):
        ok(6, f"Staged deterministic 13-file archive (DEFLATE={CANONICAL_COMPRESSLEVEL}, ts=2026-12-17T00:00:00, {os.path.getsize(staged_zip_path):,} bytes).")
        with zipfile.ZipFile(staged_zip_path, "r") as zf:
            infolist = zf.infolist()
            names = [zi.filename for zi in infolist]
            expected_names = [x[0] for x in ALLOWLIST_ENTRIES]
            if names != expected_names:
                fail(f"ZIP entry manifest {names} != allowlist {expected_names}!")
            verify_zero_external_assets_in_manifest(names)
            for zi in infolist:
                if zi.date_time != CANONICAL_ZIP_DATE_TIME:
                    fail(f"ZIP entry {zi.filename!r} timestamp {zi.date_time} != canonical {CANONICAL_ZIP_DATE_TIME}!")
                if zi.compress_type != zipfile.ZIP_DEFLATED:
                    fail(f"ZIP entry {zi.filename!r} compress_type {zi.compress_type} != ZIP_DEFLATED!")
                if zi.create_system != CANONICAL_CREATE_SYSTEM or zi.external_attr != CANONICAL_EXTERNAL_ATTR:
                    fail(f"ZIP entry {zi.filename!r} non-canonical attrs: system={zi.create_system}, attr=0x{zi.external_attr:x}!")
            ok(7, "Verified exact 13-entry ZIP manifest, zero external game/mod assets, and canonical ZipInfo metadata (2026-12-17 00:00:00, 0644, DEFLATE-9).")

            with tempfile.TemporaryDirectory(prefix="ironsandbox_zipverify_") as ztmp:
                for arcname in names:
                    if arcname != "IronSandbox.exe":
                        dest = os.path.join(ztmp, arcname.replace("/", os.sep))
                        os.makedirs(os.path.dirname(dest), exist_ok=True)
                        open(dest, "wb").write(zf.read(arcname))
                verify_packaging_scripts_and_texts(ztmp)
            ok(8, "Extracted staged ZIP scripts & docs passed Windows PowerShell 5.1 CP936 AST & self-repair gates.")

            zipped_exe = zf.read("IronSandbox.exe")
            patch_ico = open(os.path.join(repo_root, "src", "app", "patch_icon.ico"), "rb").read()
            pe_info = parse_pe_and_verify(zipped_exe, patch_ico, head_sha, expected_nb)
            verify_gate09_negative_fixtures(zipped_exe, patch_ico, head_sha, expected_nb, pe_info)
            ok(
                9,
                f"PE .rsrc & headers verified (single RT_VERSION, canonical single-NUL UTF-16LE, zero inter-sibling/alignment padding, literal StringTable '000004b0', omitted CompanyName, RT_GROUP_ICON 6-frame resolution, and positive + 9 negative fixture checks): "
                f"PDB={pe_info['pdb']}, FileVersion={pe_info['fixed_version']}, ProductName={pe_info['version_strings']['ProductName']!r}."
            )
            ok(
                10,
                f"Binary zero-leak & GPLv3 §6 identity verified: 0 forbidden strings, "
                f"VERA20K_SOURCE=.../tree/{head_sha[:12]}, VERA20K_NETWORK_BUILD={expected_nb}."
            )
        return sha256_file(staged_zip_path)

    # Gate 6..10 + Atomic Promotion
    promoted_expected_sha = stage_and_promote_zip(zip_out_path, entries_with_sources, verify_staged_archive)
    final_sha = sha256_file(zip_out_path)
    if final_sha != promoted_expected_sha:
        fail(f"Promoted archive SHA-256 mismatch after os.replace: {final_sha} != {promoted_expected_sha}!")
    print(f"[PROMOTED] Atomically promoted verified release archive to {os.path.relpath(zip_out_path, repo_root)}")

    print("\n=== FINAL VERIFIED RELEASE MANIFEST ===")
    print(f"Archive : {os.path.basename(zip_out_path)}")
    print(f"Size    : {os.path.getsize(zip_out_path)} bytes")
    print(f"SHA-256 : {final_sha}")
    print(f"Commit  : {head_sha} (tag {EXPECTED_TAG})")
    print(f"NetBuild: {expected_nb}")
    with zipfile.ZipFile(zip_out_path, "r") as zf:
        for zi in zf.infolist():
            eh = sha256_bytes(zf.read(zi.filename))
            print(f"  {zi.filename:<28} | {zi.file_size:>12} B | ts={zi.date_time} | sha256={eh}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--verify-scripts-only", action="store_true", help="Run packaging script, CP936, determinism, ref-contract & staging gates only")
    ap.add_argument("--strict-maintainer-refs", action="store_true", help="Require local repository refs to equal strictly ['refs/heads/main', 'refs/tags/v1.1.0']")
    ap.add_argument("--output-dir", default=None, help="Directory for output IronSandbox-v1.1.0.zip")
    args = ap.parse_args()
    try:
        run_build(args)
    except ReleaseCheckError as err:
        print(f"[RELEASE-GATE-FAIL] {err}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
