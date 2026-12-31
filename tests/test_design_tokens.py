import unittest

from design_tokens import RUST_LITERAL, SLINT_LITERAL, violations


class TokenRules(unittest.TestCase):
    def test_component_literals(self):
        source = 'background: #abc; color: Colors.red; width: 0.5rem; height: 2phx; x: -2px;'
        self.assertEqual([v for _, _, v in violations(source, SLINT_LITERAL)],
                         ["#abc", "Colors.red", "0.5rem", "2phx", "-2px"])

    def test_theme_names_comments_and_text(self):
        source = 'color: Theme.text-on-red; text: "1px #fff"; /* white */ // red'
        self.assertEqual(list(violations(source, SLINT_LITERAL)), [])

    def test_rust_constructors(self):
        source = 'let c = slint::Color::from_argb_u8(1, 2, 3, 4); // Color::from_rgb_u8'
        self.assertEqual([v for _, _, v in violations(source, RUST_LITERAL)], ["Color::from_argb_u8"])
