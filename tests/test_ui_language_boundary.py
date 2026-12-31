import unittest

from check_ui_language_boundary import findings


class BoundaryTests(unittest.TestCase):
    def test_only_test_items_and_comments_are_exempt(self):
        rust = """/* 外側 /* 内側 */ 本文 */
#[cfg(test)]
mod tests { fn sample() { let _ = r#\"例 } // }\"#; } }
// 注釈
fn production() { let _ = r#\"実際の表示文\"#; }
"""
        self.assertEqual(list(findings(rust)), [5])

    def test_unrelated_attributes_do_not_hide_production(self):
        self.assertEqual(list(findings('#[cfg(windows)]\nfn path() { let _ = "場所"; }')), [2])
