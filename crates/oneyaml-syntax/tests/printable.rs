//! Which characters may be written where (YAML 1.2.2 §5.1): only printable
//! ones (production 1) everywhere but in quoted scalars, which allow tab and
//! every character from U+0020 up (`nb-json`, production 2).
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]

mod common;

use common::events;
use oneyaml_core::{ColumnUnit, LineIndex, Settings};
use oneyaml_syntax::SyntaxTree;
use oneyaml_syntax::event::EventKind;

/// Not printable, and a C0 control: refused everywhere.
const C0: [char; 4] = ['\0', '\u{1}', '\u{b}', '\u{1f}'];
/// Not printable, but `nb-json`: refused everywhere but in quoted scalars.
const OTHERS: [char; 5] = ['\u{7f}', '\u{80}', '\u{9f}', '\u{fffe}', '\u{ffff}'];
/// Printable neighbours of the above.
const PRINTABLE: [char; 6] = ['~', '\u{85}', '\u{a0}', '\u{e9}', '\u{fffd}', '\u{1f600}'];

fn refused() -> impl Iterator<Item = char> {
    C0.into_iter().chain(OTHERS)
}

/// The errors (not warnings) as `(code, line, column)`.
fn errors(src: &str, settings: &Settings) -> Vec<(String, usize, usize)> {
    let index = LineIndex::new(src);
    events(src, settings)
        .sourced()
        .filter_map(|e| e.diagnostic().cloned())
        .filter(|d| d.severity == oneyaml_core::Severity::Error)
        .map(|d| {
            let at = index
                .line_col(d.primary.span.start, ColumnUnit::Char)
                .unwrap();
            (d.code.to_string(), at.line + 1, at.column + 1)
        })
        .collect()
}

/// `template` with `@` replaced by `c`: its first error is `code` at the `@`.
fn refuses(template: &str, c: char, code: &str) {
    let src = template.replace('@', &c.to_string());
    let index = LineIndex::new(&src);
    let at = index
        .line_col(template.find('@').unwrap(), ColumnUnit::Char)
        .unwrap();
    let found = errors(&src, &Settings::default());
    assert_eq!(
        found.first(),
        Some(&(code.to_owned(), at.line + 1, at.column + 1)),
        "{src:?}: {found:?}"
    );
}

fn accepts(template: &str, c: char) {
    let src = template.replace('@', &c.to_string());
    assert_eq!(errors(&src, &Settings::default()), [], "{src:?}");
}

fn check(templates: &[&str], code: &str) {
    for template in templates {
        for c in refused() {
            refuses(template, c, code);
        }
    }
}

#[test]
fn block_scalar_content() {
    let templates = [
        "|\n a@b\n",
        ">\n a@b\n",
        "|\n @\n",
        ">\n @",
        "|\n  @\n  a\n",
        "|\n a\n  @\n",
        "|\n a\n\n b@\n",
        "|2\n   a@",
        "|+\n a\n @",
        ">-\n a\n b@\n",
        "k: |\n  a@\nl: m\n",
        "- |\r\n a@\r\n- b\r\n",
        "--- |\na@\n",
        // Past the first sixteen bytes of a line, and after a tab.
        "|\n abcdefgh\tijklmnopqrstuvwxyz \u{e9} abcdefgh@\n",
    ];
    check(&templates, "Y0036");
    for template in templates {
        for c in PRINTABLE.into_iter().chain(['\t']) {
            accepts(template, c);
        }
    }
}

#[test]
fn one_error_for_each_block_scalar_at_its_first_character() {
    let found = errors(
        "a: |\n x\u{1}\u{2}\n \u{3}\nb: >\n \u{7f}\n",
        &Settings::default(),
    );
    assert_eq!(
        found,
        [("Y0036".to_owned(), 2, 3), ("Y0036".to_owned(), 5, 2)]
    );
}

#[test]
fn errors_around_a_block_scalar_keep_source_order() {
    let found = errors(
        "| # \u{1}\n a\u{feff}\n \u{2}\n \u{feff}\n",
        &Settings::default(),
    );
    assert_eq!(
        found,
        [
            ("Y0034".to_owned(), 1, 5),
            ("Y0032".to_owned(), 2, 3),
            ("Y0036".to_owned(), 3, 2),
            ("Y0032".to_owned(), 4, 2),
        ]
    );
}

#[test]
fn recovery_keeps_the_text_and_goes_on() {
    let src = "a: |\n x\u{1}y\n z\nb: 2\n";
    let list = events(src, &Settings::default());
    let values: Vec<_> = list
        .sourced()
        .filter(|e| matches!(e.kind(), EventKind::Scalar { .. }))
        .map(|e| e.value().unwrap().into_owned())
        .collect();
    assert_eq!(values, ["a", "x\u{1}y\nz\n", "b", "2"]);
    let tree = SyntaxTree::parse_with(src, &Settings::default());
    assert_eq!(tree.text().as_bytes(), src.as_bytes());
}

#[test]
fn block_scalar_headers() {
    check(&["|@\n a\n", "| @\n a\n", ">-@\n a\n"], "Y0020");
    check(&["| #@\n a\n"], "Y0034");
    accepts("| #@\n a\n", '\t');
    accepts("| #@\n a\n", '\u{e9}');
}

#[test]
fn comments() {
    check(
        &[
            "#a@b\n",
            "a #@\n",
            "[ #@\n]\n",
            "a: 1\n#@\n",
            "--- #@\n",
            "... #@\n",
            "%FOO a #@\n--- x\n",
            "%YAML 1.2 #@\n--- x\n",
            "%TAG !e! x: #@\n--- x\n",
            "'a' #@\n",
        ],
        "Y0034",
    );
    accepts("a #\t@\n", '\u{e9}');
}

#[test]
fn reserved_directive_names_and_parameters() {
    let templates = [
        "%FOO a@b\n--- x\n",
        "%FOO a @\n--- x\n",
        "%FOO a @ b\n--- x\n",
        "%FOO a@#\n--- x\n",
        "%FOO @\n--- x\n",
        "%FO@O a\n--- x\n",
        "%FOO@\n--- x\n",
        "%@\n--- x\n",
    ];
    check(&templates, "Y0036");
    for template in templates {
        for c in PRINTABLE {
            accepts(template, c);
        }
    }
    accepts("%FOO\ta@\t#\tc\n--- x\n", 'b');
    // The directive is kept and still asks for `---`.
    let found = errors("%FOO \u{1}\nx\n", &Settings::default());
    assert_eq!(found[0], ("Y0036".to_owned(), 1, 6));
    assert!(found.len() > 1, "{found:?}");
}

#[test]
fn yaml_and_tag_directives() {
    // A malformed directive is reported where it starts.
    for template in [
        "%YAML 1.@2\n--- x\n",
        "%YAML 1.2@\n--- x\n",
        "%YAML 1.2 @\n--- x\n",
        "%TAG !e! tag:x@\n--- x\n",
        "%TAG !e@! x\n--- x\n",
    ] {
        for c in refused() {
            let src = template.replace('@', &c.to_string());
            let found = errors(&src, &Settings::default());
            assert_eq!(found[0], ("Y0002".to_owned(), 1, 1), "{src:?}");
        }
    }
    accepts("%YAML 1.2\t#@\n--- x\n", '\u{e9}');
    accepts("%TAG !e! tag:x,%C3%A9@\n--- !e!a x\n", '/');
}

#[test]
fn plain_scalars() {
    // Where a node should start.
    check(
        &[
            "@a\n",
            "a: @b\n",
            "- @\n",
            "a: b\n@\n",
            "[a, @b]\n",
            "a:\n @\n",
        ],
        "Y0008",
    );
    // Right after a scalar, which ends before the character.
    check(&["a@b\n", "a @\n", "a@: 1\n", "a\n b@c\n"], "Y0017");
    // A `:` before such a character is not an indicator and cannot continue
    // the scalar, so the error is at the `:`.
    for c in refused() {
        let found = errors(&format!("a:{c}b\n"), &Settings::default());
        assert_eq!(found[0], ("Y0017".to_owned(), 1, 2), "{c:?}");
    }
    check(&["[a@]\n", "[a, b@]\n", "{a@: b}\n"], "Y0023");
    for c in PRINTABLE {
        accepts("a@b: c@d\n e@\n", c);
        accepts("[@a, b@]\n", c);
    }
    accepts("a@b\n", '\t');
    let lenient = Settings::default().lenient_inline_colons(true);
    for c in refused() {
        let found = errors(&format!("a: b: c{c}d\n"), &lenient);
        assert!(!found.is_empty(), "{c:?}");
    }
}

#[test]
fn plain_scalar_continuation_lines() {
    for template in ["a\n @\n", "k: a\n  @\n", "[a\n @]\n", "a\n\n b @\n"] {
        for c in refused() {
            let src = template.replace('@', &c.to_string());
            let found = errors(&src, &Settings::default());
            let line = template.split('@').next().unwrap().lines().count();
            assert_eq!(found.first().map(|e| e.1), Some(line), "{src:?}: {found:?}");
        }
        accepts(template, '\u{e9}');
    }
}

#[test]
fn quoted_scalars() {
    let templates = [
        "'a@b'\n",
        "\"a@b\"\n",
        "'a\n @b'\n",
        "\"a\\\n @\"\n",
        "['@']\n",
        "\"@\": '@'\n",
    ];
    for template in templates {
        for c in C0 {
            let src = template.replace('@', &c.to_string());
            let found = errors(&src, &Settings::default());
            assert_eq!(found[0].0, "Y0026", "{src:?}");
        }
        for c in OTHERS.into_iter().chain(PRINTABLE).chain(['\t']) {
            accepts(template, c);
        }
    }
    check(&["\"\\@\"\n"], "Y0010");
    check(&["'a'@\n", "\"a\" @\n"], "Y0017");
}

#[test]
fn tags_anchors_and_aliases() {
    check(
        &[
            "!a@ x\n",
            "!<a@> x\n",
            "!<!a@> x\n",
            "!@ x\n",
            "!!str@ x\n",
            "[!a@ x]\n",
        ],
        "Y0013",
    );
    check(&["&a@ x\n", "&@ x\n", "&a@b x\n", "[&a@]\n"], "Y0012");
    check(&["- &a 1\n- *a@\n"], "Y0017");
    for c in PRINTABLE {
        accepts("- &a@ 1\n- *a@\n", c);
    }
}

#[test]
fn between_tokens_and_documents() {
    check(&["--- @\n", "a\n...\n@\n", "? @\n: b\n"], "Y0008");
    check(&["---@\n", "...@\n"], "Y0017");
    check(&["a\n... @\n", "a\n@: b\n"], "Y0004");
    check(&["a: b\t@\n"], "Y0017");
    accepts("---\t\na:\t[\tb\t]\t#@\n...\t\n", '\u{e9}');
}
