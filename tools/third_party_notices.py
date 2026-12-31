"""Generate Windows product notices from the locked Cargo graph and registry sources."""

import argparse
import hashlib
import json
import re
import subprocess
import sys
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "THIRD-PARTY-NOTICES.txt"
TARGET = "x86_64-pc-windows-msvc"
NOTICE_NAME = re.compile(
    r"^(?:licen[cs]es?|copying|copyrights?|notices?|unlicense|attributions?|patents|ofl)"
    r"(?:$|[-_. ])|\.licen[cs]e$",
    re.IGNORECASE,
)


def cargo(*args):
    return subprocess.check_output(["cargo", *args, "--locked"], cwd=ROOT).decode("utf-8")


def tree_packages(root):
    tree = cargo("tree", "-p", root, "--target", TARGET, "--edges", "normal,build",
                 "--format", "{p}", "--prefix", "none", "--charset", "ascii")
    selected = set()
    for line in tree.splitlines():
        match = re.fullmatch(r"(\S+) v(\S+)(?: .*)?", line)
        if not match:
            raise ValueError(f"Unrecognized cargo tree entry: {line}")
        selected.add(match.groups())
    return selected


def product_packages():
    metadata = json.loads(cargo("metadata", "--format-version", "1", "--filter-platform", TARGET))
    by_version = defaultdict(list)
    for package in metadata["packages"]:
        by_version[(package["name"], package["version"])].append(package)

    # Metadata includes features enabled by other workspace members. Select
    # the native product build with Cargo's resolver, including build tools.
    selected = tree_packages("vmstudio-gui")
    for key in sorted(selected):
        packages = by_version[key]
        if len(packages) != 1:
            raise ValueError(f"Expected one metadata entry for {key}, found {len(packages)}")
        package = packages[0]
        if package["id"] in metadata["workspace_members"]:
            continue
        if not (package["source"] or "").startswith("registry+"):
            raise ValueError(f"Review license collection for non-registry dependency {key}")
        yield package


def notice_files(package):
    root = Path(package["manifest_path"]).parent
    files = set()
    for path in root.rglob("*"):
        relative = path.relative_to(root)
        if (NOTICE_NAME.search(path.name)
                or any(part.lower() in {"licenses", "licences"} for part in relative.parts[:-1])):
            if path.is_file():
                files.add(relative)
    if package["license_file"]:
        declared = (root / package["license_file"]).resolve().relative_to(root.resolve())
        if not (root / declared).is_file():
            raise ValueError(f"Missing declared license file for {package['name']}: {declared}")
        files.add(declared)
    for relative in sorted(files, key=lambda file: file.as_posix()):
        yield relative.as_posix(), (root / relative).read_text(encoding="utf-8-sig")


def generate(packages):
    lines = [
        "VMStudio third-party notices",
        "============================",
        "",
        f"Product: vmstudio-gui (default features), {TARGET}.",
        "Includes registry packages used by the product and its build tools.",
        "SPDX expressions are from Cargo metadata. Packaged notices follow the index.",
        "Identical texts share a reference number; line endings are normalized to LF.",
        "",
        "Package index",
        "-------------",
    ]
    texts = {}
    for package in packages:
        lines.extend(["", f"{package['name']} {package['version']}",
                      f"  License: {package['license'] or 'See declared license file'}"])
        found = False
        for filename, content in notice_files(package):
            if not content.strip() or "\0" in content:
                raise ValueError(f"Expected license text in {package['name']}/{filename}")
            reference = texts.setdefault(content, len(texts) + 1)
            lines.append(f"  [{reference}] {filename}")
            found = True
        if not found:
            if not package["license"]:
                raise ValueError(f"No license expression or file for {package['name']}")
            lines.append("  No separate license text file found in the registry source.")
    lines.extend(["", "License and attribution texts", "-----------------------------"])
    for content, reference in texts.items():
        lines.extend(["", f"[{reference}]", content])
    return ("\n".join(lines).rstrip("\n") + "\n").encode("utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="fail if the committed notices are stale")
    args = parser.parse_args()
    if sys.platform != "win32":
        parser.exit(2, "Run on Windows: cross-host Cargo trees omit Windows-only build tools.\n")
    expected = generate(product_packages())
    if args.check:
        digest = hashlib.sha256(expected).hexdigest()
        print("Generated notices SHA-256:", digest)
        if not OUTPUT.exists() or OUTPUT.read_bytes() != expected:
            parser.exit(1, "Notices are stale. Run: python tools/third_party_notices.py\n")
    else:
        OUTPUT.write_bytes(expected)


if __name__ == "__main__":
    main()
