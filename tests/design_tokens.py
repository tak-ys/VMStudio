"""Check literals in product components and rendering code. Run from any working directory."""
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
UI = ROOT / "crates/gui/ui"
THEME = UI / "theme.slint"
COLOR_NAMES = """
aliceblue antiquewhite aqua aquamarine azure beige bisque black blanchedalmond blue blueviolet
brown burlywood cadetblue chartreuse chocolate coral cornflowerblue cornsilk crimson cyan
darkblue darkcyan darkgoldenrod darkgray darkgreen darkgrey darkkhaki darkmagenta
darkolivegreen darkorange darkorchid darkred darksalmon darkseagreen darkslateblue
darkslategray darkslategrey darkturquoise darkviolet deeppink deepskyblue dimgray dimgrey
dodgerblue firebrick floralwhite forestgreen fuchsia gainsboro ghostwhite gold goldenrod gray
green greenyellow grey honeydew hotpink indianred indigo ivory khaki lavender lavenderblush
lawngreen lemonchiffon lightblue lightcoral lightcyan lightgoldenrodyellow lightgray
lightgreen lightgrey lightpink lightsalmon lightseagreen lightskyblue lightslategray
lightslategrey lightsteelblue lightyellow lime limegreen linen magenta maroon mediumaquamarine
mediumblue mediumorchid mediumpurple mediumseagreen mediumslateblue mediumspringgreen
mediumturquoise mediumvioletred midnightblue mintcream mistyrose moccasin navajowhite navy
oldlace olive olivedrab orange orangered orchid palegoldenrod palegreen paleturquoise
palevioletred papayawhip peachpuff peru pink plum powderblue purple rebeccapurple red
rosybrown royalblue saddlebrown salmon sandybrown seagreen seashell sienna silver skyblue
slateblue slategray slategrey snow springgreen steelblue tan teal thistle tomato transparent
turquoise violet wheat white whitesmoke yellow yellowgreen
""".split()
SLINT_LITERAL = re.compile(
    r"#[0-9a-f]{3,8}\b|(?<![\w.-])[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:px|phx|rem|mm|cm|in|pt)\b"
    r"|(?<![\w.-])(?:Colors\.)?(?:" + "|".join(COLOR_NAMES) + r")(?![\w-])"
    r"|(?<![\w.-])(?:rgb|rgba|hsl|hsla)\s*\(",
    re.IGNORECASE,
)
RUST_LITERAL = re.compile(r"\bColor\s*::\s*from_(?:a?rgb|rgba|argb)\w*")
# Exclude comments and strings without changing source line numbers.
NON_CODE = re.compile(r'//[^\n]*|/\*.*?\*/|r(?P<hashes>\#*)".*?"(?P=hashes)|"(?:\\.|[^"\\])*"', re.DOTALL)
# Keys are (repository-relative path, exact source line). Each exception needs a reason.
EXCEPTIONS = {}


def violations(source, pattern):
    code = NON_CODE.sub(lambda m: re.sub(r"[^\n]", " ", m.group()), source)
    lines = source.splitlines()
    for match in pattern.finditer(code):
        line = code.count("\n", 0, match.start()) + 1
        yield line, lines[line - 1].strip(), match.group()


def main():
    files = [(p, SLINT_LITERAL) for p in sorted(UI.rglob("*.slint")) if p != THEME]
    files += [(p, RUST_LITERAL) for p in sorted((ROOT / "crates/gui/src").rglob("*.rs"))]
    seen = set()
    errors = []
    for path, pattern in files:
        name = path.relative_to(ROOT).as_posix()
        for line, source, value in violations(path.read_text(encoding="utf-8"), pattern):
            key = (name, source)
            if EXCEPTIONS.get(key, "").strip():
                seen.add(key)
            else:
                errors.append(f"{name}:{line}: use a theme token for {value}")
    errors.extend(f"{key}: unused or unexplained token exception" for key in EXCEPTIONS.keys() - seen)
    if errors:
        raise SystemExit("\n".join(errors))


if __name__ == "__main__":
    main()
