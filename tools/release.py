"""Build the Windows product with remapped paths and check the resulting PE."""
import argparse
import getpass
import json
import os
from pathlib import Path
import re
import struct
import subprocess
import sys


REPO = Path(__file__).resolve().parents[1]
SEPARATOR = "\x1f"


def roots():
    # Cargo resolves relative paths and honors config files and environment overrides.
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], cwd=REPO,
        stderr=subprocess.PIPE))
    home = Path.home()
    target = Path(metadata["target_directory"])
    return {
        "profile": home, "workspace": REPO,
        "cargo": Path(os.environ.get("CARGO_HOME", home / ".cargo")),
        "toolchain": Path(os.environ.get("RUSTUP_HOME", home / ".rustup")),
        "target": target, "build": Path(metadata.get("build_directory", target)),
    }


def remap_flags(paths):
    # rustc checks the last matching prefix first. Prefer the more specific one.
    flags = []
    mapped = {str(p.resolve()): f"/vmstudio-build/{key}" for key, p in paths.items()}
    for path in sorted(mapped, key=len):
        for spelling in dict.fromkeys((path, path.replace("\\", "/"))):
            flags.append(f"--remap-path-prefix={spelling}={mapped[path]}")
    return flags


def codeview_paths(data):
    """Read PDB references from IMAGE_DEBUG_DIRECTORY entries in the x64 PE."""
    if data[:2] != b"MZ":
        raise ValueError
    pe, = struct.unpack_from("<I", data, 0x3c)
    if data[pe:pe + 4] != b"PE\0\0":
        raise ValueError
    machine, sections = struct.unpack_from("<HH", data, pe + 4)
    optional_size, = struct.unpack_from("<H", data, pe + 20)
    optional = pe + 24
    if machine != 0x8664 or struct.unpack_from("<H", data, optional)[0] != 0x20b:
        raise ValueError
    directories, = struct.unpack_from("<I", data, optional + 108)
    if directories <= 6:
        return []
    if optional_size < 112 + 7 * 8:
        raise ValueError
    rva, length = struct.unpack_from("<II", data, optional + 112 + 6 * 8)
    if length == 0:
        return []
    for i in range(sections):
        sec = optional + optional_size + i * 40
        start, size, raw = struct.unpack_from("<III", data, sec + 12)
        if start <= rva and rva + length <= start + size:
            offset = raw + rva - start
            break
    else:
        raise ValueError
    if length % 28 or offset + length > len(data):
        raise ValueError
    paths = []
    for entry in range(offset, offset + length, 28):
        kind, size, _, raw = struct.unpack_from("<IIII", data, entry + 12)
        if kind == 2:
            record = data[raw:raw + size]
            if len(record) != size or record[:4] != b"RSDS":
                raise ValueError
            path, null, _ = record[24:].partition(b"\0")
            if not null or not path:
                raise ValueError
            paths.append(path)
    return paths


def inspect(data, paths, accounts):
    counts = dict.fromkeys([*paths, "account", "windows_profile", "pdb_directory"], 0)
    counts["pdb_directory"] = sum(bool(re.search(rb"[/\\:]", p)) for p in codeview_paths(data))
    needles = {k: {str(p.resolve()).replace("\\", "/").casefold()} for k, p in paths.items()}
    needles["account"] = {s.casefold() for s in accounts if s}
    for encoding, offset in (("utf-8", 0), ("utf-16-le", 0), ("utf-16-le", 1)):
        # PE sections are byte-addressable; a UTF-16 string may start at an odd offset.
        text = data[offset:].decode(encoding, errors="replace").replace("\\", "/").casefold()
        for key, terms in needles.items():
            counts[key] += sum(text.count(term) for term in terms)
        counts["windows_profile"] += len(re.findall(r"[a-z]:/(?:users|documents and settings)/", text))
    return counts


def build(paths):
    env = os.environ.copy()
    if "CARGO_ENCODED_RUSTFLAGS" in env:
        existing = env["CARGO_ENCODED_RUSTFLAGS"].split(SEPARATOR)
    else:
        existing = env.get("RUSTFLAGS", "").split()
    env["CARGO_ENCODED_RUSTFLAGS"] = SEPARATOR.join(
        [f for f in existing if f] + remap_flags(paths))
    cmd = ["cargo", "build", "--locked", "--release", "--jobs", "1",
           "-p", "vmstudio-gui", "--bin", "vmstudio-gui", "--message-format=json-render-diagnostics"]
    artifact = None
    with subprocess.Popen(cmd, cwd=REPO, env=env, stdout=subprocess.PIPE, encoding="utf8") as cargo:
        for line in cargo.stdout:
            event = json.loads(line)
            if (event.get("reason") == "compiler-artifact"
                    and event["target"]["name"] == "vmstudio-gui" and event.get("executable")):
                artifact = Path(event["executable"])
        if cargo.wait() or artifact is None:
            raise ValueError
    return artifact


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    sub.add_parser("build")
    sub.add_parser("check").add_argument("exe", type=Path)
    args = parser.parse_args()
    try:
        paths = roots()
        exe = build(paths) if args.action == "build" else args.exe
        accounts = (getpass.getuser(), os.environ.get("USERNAME"), Path.home().name)
        counts = inspect(exe.read_bytes(), paths, accounts)
    except (OSError, ValueError, struct.error, subprocess.CalledProcessError):
        print("release_check_error=1", file=sys.stderr)
        return 2
    for key, count in counts.items():
        print(f"{key}={count}")
    return int(any(counts.values()))


if __name__ == "__main__":
    sys.exit(main())
