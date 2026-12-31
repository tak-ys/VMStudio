import io
from pathlib import Path
import struct
import sys
import tempfile
import unittest
from contextlib import redirect_stdout, redirect_stderr
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import release


def pe(pdb=b"product.pdb", extra=b""):
    data = bytearray(0x400)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 0x3c, 0x80)
    data[0x80:0x84] = b"PE\0\0"
    struct.pack_into("<HH", data, 0x84, 0x8664, 1)
    struct.pack_into("<H", data, 0x94, 240)
    opt = 0x98
    struct.pack_into("<H", data, opt, 0x20b)
    struct.pack_into("<I", data, opt + 108, 16)
    struct.pack_into("<II", data, opt + 112 + 48, 0x1000, 28)
    struct.pack_into("<III", data, opt + 240 + 12, 0x1000, 512, 0x200)
    record = b"RSDS" + bytes(20) + pdb + b"\0"
    struct.pack_into("<IIII", data, 0x200 + 12, 2, len(record), 0x1040, 0x240)
    data[0x240:0x240 + len(record)] = record
    return bytes(data) + extra


class ReleasePaths(unittest.TestCase):
    def test_clean_and_absolute_pdb(self):
        self.assertFalse(any(release.inspect(pe(), {}, []).values()))
        self.assertEqual(release.inspect(pe(rb"Z:\elsewhere\product.pdb"), {}, [])["pdb_directory"], 1)
        with self.assertRaises(ValueError):
            release.inspect(b"MZ" + bytes(400), {}, [])

    def test_unicode_profiles_mixed_separators_and_both_alignments(self):
        word = r"Z:\UsErS/Test利用者\generated.rs"
        for encoding, offset in [("utf-8", 0), ("utf-16-le", 0), ("utf-16-le", 1)]:
            with self.subTest(encoding=encoding, offset=offset):
                result = release.inspect(pe(extra=bytes(offset) + word.encode(encoding)),
                                         {}, ["test利用者"])
                self.assertEqual(result["account"], 1)
                self.assertEqual(result["windows_profile"], 1)

    def test_custom_roots_and_nested_remap_precedence(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            nested = root / "my build"
            roots = {"workspace": root, "target": nested}
            flags = release.remap_flags(roots)
            self.assertLess(next(i for i, v in enumerate(flags) if v.endswith("=/vmstudio-build/workspace")),
                            next(i for i, v in enumerate(flags) if v.endswith("=/vmstudio-build/target")))
            raw = (nested / "foo.rs").as_posix().upper().encode("utf8")
            result = release.inspect(pe(extra=raw), roots, [])
            self.assertEqual((result["workspace"], result["target"]), (1, 1))

    def test_cli_does_not_echo_a_match_or_input_path(self):
        with tempfile.TemporaryDirectory() as tmp:
            exe = Path(tmp) / "sensitive-fixture.exe"
            exe.write_bytes(pe(extra=b"SampleAccount"))
            out = io.StringIO()
            with (patch.object(sys, "argv", ["release.py", "check", str(exe)]),
                  patch.object(release, "roots", return_value={}),
                  patch.object(release.getpass, "getuser", return_value="SampleAccount"),
                  redirect_stdout(out), redirect_stderr(out)):
                self.assertEqual(release.main(), 1)
            self.assertIn("account=1", out.getvalue())
            self.assertNotIn("SampleAccount", out.getvalue())
            self.assertNotIn(str(exe), out.getvalue())
