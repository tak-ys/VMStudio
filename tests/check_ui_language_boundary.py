"""Detect Japanese in production Rust tokens outside the GUI, including in raw strings."""
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1] / "crates"
JAPANESE = re.compile(r"[\u3040-\u30ff\u3400-\u9fff]")
TOKEN = re.compile(
    r'(?P<comment>//[^\n]*|/\*)|(?P<test>#\s*\[\s*(?:test|cfg\s*\(\s*test\s*\))\s*\])'
    r'|(?P<literal>(?:b?r(?P<hash>#{0,255})"[\s\S]*?"(?P=hash))|"(?:\\.|[^"\\])*"|'
    r"'(?:\\.|[^'\\\n])')|(?P<brace>[{};])|(?P<jp>[\u3040-\u30ff\u3400-\u9fff])"
)
BLOCK = re.compile(r"/\*|\*/")


def findings(source):
    pos = 0
    test_item = False
    depth = 0
    while match := TOKEN.search(source, pos):
        pos = match.end()
        if match.group("comment"):
            if match.group() == "/*":
                nested = 1
                while nested and (edge := BLOCK.search(source, pos)):
                    nested += 1 if edge.group() == "/*" else -1
                    pos = edge.end()
            continue
        if test_item:
            if match.group() == "{":
                depth += 1
            elif match.group() == "}" and depth:
                depth -= 1
                test_item = depth != 0
            elif match.group() == ";" and not depth:
                test_item = False
        elif match.group("test"):
            test_item = True
        elif JAPANESE.search(match.group()):
            yield source.count("\n", 0, match.start()) + 1


def main():
    failed = False
    for crate in sorted(ROOT.iterdir()):
        if crate.name not in {"domain", "app", "journal"} and not crate.name.startswith("backend-"):
            continue
        for path in sorted((crate / "src").rglob("*.rs")):
            for line in findings(path.read_text(encoding="utf-8")):
                print(f"{path.relative_to(ROOT.parent)}:{line}: move display text into the GUI")
                failed = True
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
