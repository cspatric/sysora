use std::fmt::Write as _;
use std::time::Duration;

use super::{
    SymbolKind, SymbolSearchOptions, SyntaxError, SyntaxLimits, outline, outline_path, run_query,
    run_query_path, supported_languages, symbols_in_worktree,
};
use crate::git::testkit::{FILE_MODE, Fixture};
use crate::language::Language;
use crate::path::RelativePath;
use crate::root::{WorkspaceRoot, WriteMode};

const RUST: &str = "use std::fmt;\n\nconst LIMIT: usize = 3;\n\npub struct Point { x: i32 }\n\npub enum Shape { Dot, Line }\n\npub trait Draw {\n    fn draw(&self);\n}\n\nimpl Draw for Point {\n    fn draw(&self) {}\n}\n\nmod inner {\n    pub fn helper() {}\n}\n\nfn main() {}\n\nmacro_rules! twice { ($x:expr) => { $x * 2 }; }\n\ntype Alias = Vec<u8>;\n";

const PYTHON: &str = "import os\n\nLIMIT = 3\n\nclass Greeter:\n    def hello(self):\n        def inner():\n            pass\n        return 1\n\ndef main():\n    pass\n";

const JAVASCRIPT: &str = "function top() {}\n\nclass Box {\n  open() {}\n  static make() {}\n}\n\nconst arrow = () => 1;\nvar legacy = function () {};\nlet number = 4;\n";

const TYPESCRIPT: &str = "export interface Shape { area(): number }\n\nexport class Square implements Shape {\n  area(): number { return 1 }\n}\n\nenum Color { Red }\n\ntype Pair = [number, number];\n\nnamespace Geometry { export function origin() {} }\n\nexport const build = (): Square => new Square();\n\nfunction declared(a: number): void;\nfunction declared(a: number): void {}\n";

const GO: &str = "package main\n\nconst Limit = 3\n\nvar Counter int\n\ntype Server struct{ name string }\n\ntype Handler interface{ Serve() }\n\ntype ID int\n\nfunc (s *Server) Start() {}\n\nfunc main() {}\n";

const JAVA: &str = "package demo;\n\npublic class Account {\n    private int balance;\n    public Account() {}\n    public int balance() { return balance; }\n    interface Visitor { void visit(); }\n    enum Kind { A, B }\n}\n";

const C: &str = "#define MAX 3\n#define SQUARE(x) ((x) * (x))\n\nstruct point { int x; };\n\nenum color { RED };\n\ntypedef unsigned long size;\n\nint add(int a, int b) { return a + b; }\n\nchar *name(void) { return 0; }\n";

fn names(language: Language, source: &str) -> Vec<(String, &'static str, usize)> {
    let found = outline(language, source.as_bytes(), &SyntaxLimits::default()).unwrap();
    found
        .symbols
        .iter()
        .map(|symbol| (symbol.name.clone(), symbol.kind.label(), symbol.depth))
        .collect()
}

fn expect(language: Language, source: &str, expected: &[(&str, &str, usize)]) {
    let actual = names(language, source);
    let wanted: Vec<(String, &str, usize)> =
        expected.iter().map(|(name, kind, depth)| ((*name).to_owned(), *kind, *depth)).collect();
    assert_eq!(actual, wanted, "{language:?}");
}

#[test]
fn rust_outline_has_definitions_nesting_and_methods() {
    expect(
        Language::Rust,
        RUST,
        &[
            ("LIMIT", "constant", 0),
            ("Point", "struct", 0),
            ("Shape", "enum", 0),
            ("Draw", "trait", 0),
            ("draw", "method", 1),
            ("Point", "impl", 0),
            ("draw", "method", 1),
            ("inner", "module", 0),
            ("helper", "function", 1),
            ("main", "function", 0),
            ("twice", "macro", 0),
            ("Alias", "type", 0),
        ],
    );
}

#[test]
fn python_outline() {
    expect(
        Language::Python,
        PYTHON,
        &[
            ("LIMIT", "variable", 0),
            ("Greeter", "class", 0),
            ("hello", "method", 1),
            ("inner", "function", 2),
            ("main", "function", 0),
        ],
    );
}

#[test]
fn javascript_outline() {
    expect(
        Language::JavaScript,
        JAVASCRIPT,
        &[
            ("top", "function", 0),
            ("Box", "class", 0),
            ("open", "method", 1),
            ("make", "method", 1),
            ("arrow", "function", 0),
            ("legacy", "function", 0),
        ],
    );
}

#[test]
fn typescript_outline() {
    expect(
        Language::TypeScript,
        TYPESCRIPT,
        &[
            ("Shape", "interface", 0),
            ("area", "method", 1),
            ("Square", "class", 0),
            ("area", "method", 1),
            ("Color", "enum", 0),
            ("Pair", "type", 0),
            ("Geometry", "module", 0),
            ("origin", "function", 1),
            ("build", "function", 0),
            ("declared", "function", 0),
            ("declared", "function", 0),
        ],
    );
}

#[test]
fn go_outline() {
    expect(
        Language::Go,
        GO,
        &[
            ("Limit", "constant", 0),
            ("Counter", "variable", 0),
            ("Server", "struct", 0),
            ("Handler", "interface", 0),
            ("ID", "type", 0),
            ("Start", "method", 0),
            ("main", "function", 0),
        ],
    );
}

#[test]
fn java_outline() {
    expect(
        Language::Java,
        JAVA,
        &[
            ("Account", "class", 0),
            ("Account", "method", 1),
            ("balance", "method", 1),
            ("Visitor", "interface", 1),
            ("visit", "method", 2),
            ("Kind", "enum", 1),
        ],
    );
}

#[test]
fn c_outline() {
    expect(
        Language::C,
        C,
        &[
            ("MAX", "macro", 0),
            ("SQUARE", "macro", 0),
            ("point", "struct", 0),
            ("color", "enum", 0),
            ("size", "type", 0),
            ("add", "function", 0),
            ("name", "function", 0),
        ],
    );
}

#[test]
fn symbols_carry_lines_signatures_and_parents() {
    let found = outline(Language::Rust, RUST.as_bytes(), &SyntaxLimits::default()).unwrap();
    let draw = found.symbols.iter().find(|symbol| symbol.name == "draw").unwrap();
    assert_eq!((draw.start_line, draw.end_line), (10, 10));
    assert_eq!(draw.signature, "fn draw(&self);");
    let parent = &found.symbols[draw.parent.unwrap()];
    assert_eq!(parent.name, "Draw");
    assert_eq!(found.children(draw.parent.unwrap()).count(), 1);
    assert!(!found.has_syntax_errors);
    assert!(!found.truncated);
}

#[test]
fn broken_source_still_gives_an_outline_and_says_it_had_errors() {
    let source = "fn fine() {}\n\nfn broken( {\n\nstruct After;\n";
    let found = outline(Language::Rust, source.as_bytes(), &SyntaxLimits::default()).unwrap();
    assert!(found.has_syntax_errors);
    assert!(found.symbols.iter().any(|symbol| symbol.name == "fine"));
}

#[test]
fn invalid_utf8_names_are_replaced_not_fatal() {
    let mut source = b"fn caf".to_vec();
    source.extend_from_slice(&[0xff, 0xfe]);
    source.extend_from_slice(b"() {}\n");
    let found = outline(Language::Rust, &source, &SyntaxLimits::default());
    assert!(found.is_ok());
}

#[test]
fn tsx_files_use_the_tsx_grammar() {
    let source = "export const View = () => <div>{1}</div>;\n";
    let path = RelativePath::parse("src/View.tsx").unwrap();
    let found = outline_path(&path, source.as_bytes(), &SyntaxLimits::default()).unwrap();
    assert!(!found.has_syntax_errors);
    assert_eq!(found.symbols[0].name, "View");
    let plain = RelativePath::parse("src/View.ts").unwrap();
    let found = outline_path(&plain, source.as_bytes(), &SyntaxLimits::default()).unwrap();
    assert!(found.has_syntax_errors);
}

#[test]
fn unknown_and_unsupported_languages_are_explicit() {
    let path = RelativePath::parse("notes.txt").unwrap();
    assert!(matches!(
        outline_path(&path, b"x", &SyntaxLimits::default()),
        Err(SyntaxError::UnknownLanguage(_))
    ));
    assert!(matches!(
        outline(Language::Kotlin, b"fun main() {}", &SyntaxLimits::default()),
        Err(SyntaxError::Unsupported(Language::Kotlin))
    ));
    let support = supported_languages();
    assert_eq!(support.len(), 7);
    assert!(support.iter().all(|entry| entry.compiled));
}

#[test]
fn source_and_symbol_limits_are_enforced() {
    let limits = SyntaxLimits { max_source_bytes: 10, ..SyntaxLimits::default() };
    assert!(matches!(
        outline(Language::Rust, RUST.as_bytes(), &limits),
        Err(SyntaxError::SourceTooLarge { size, limit: 10 }) if size == RUST.len()
    ));
    let limits = SyntaxLimits { max_symbols: 3, ..SyntaxLimits::default() };
    let found = outline(Language::Rust, RUST.as_bytes(), &limits).unwrap();
    assert_eq!(found.symbols.len(), 3);
    assert!(found.truncated);
}

#[test]
fn a_parse_that_runs_out_of_time_is_reported() {
    let mut source = String::new();
    for index in 0..40_000 {
        writeln!(source, "fn f{index}() {{ let x = ((((1 + 2) * 3) - 4) / 5); }}").unwrap();
    }
    let limits = SyntaxLimits {
        parse_timeout: Duration::ZERO,
        max_source_bytes: source.len(),
        ..SyntaxLimits::default()
    };
    assert!(matches!(
        outline(Language::Rust, source.as_bytes(), &limits),
        Err(SyntaxError::ParseTimedOut(_))
    ));
}

#[test]
fn deeply_nested_input_does_not_overflow_the_stack() {
    let source = format!("fn f() {{ let x = {}1{}; }}\n", "(".repeat(50_000), ")".repeat(50_000));
    let limits = SyntaxLimits { max_source_bytes: source.len(), ..SyntaxLimits::default() };
    let found = outline(Language::Rust, source.as_bytes(), &limits);
    assert!(found.is_ok() || matches!(found, Err(SyntaxError::ParseTimedOut(_))));
    let nested = format!("{}1{}", "[".repeat(60_000), "]".repeat(60_000));
    let limits = SyntaxLimits { max_source_bytes: nested.len(), ..SyntaxLimits::default() };
    let found = outline(Language::JavaScript, nested.as_bytes(), &limits);
    assert!(found.is_ok() || matches!(found, Err(SyntaxError::ParseTimedOut(_))));
}

fn xorshift(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

#[test]
fn mutated_sources_never_panic_and_stay_bounded() {
    let samples = [
        (Language::Rust, RUST),
        (Language::Python, PYTHON),
        (Language::JavaScript, JAVASCRIPT),
        (Language::TypeScript, TYPESCRIPT),
        (Language::Go, GO),
        (Language::Java, JAVA),
        (Language::C, C),
    ];
    let limits = SyntaxLimits { max_symbols: 50, ..SyntaxLimits::default() };
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    for (language, sample) in samples {
        for _ in 0..40 {
            let mut bytes = sample.as_bytes().to_vec();
            for _ in 0..=(xorshift(&mut state) % 8) {
                let position = usize::try_from(xorshift(&mut state)).unwrap_or(0) % bytes.len();
                match xorshift(&mut state) % 3 {
                    0 => bytes[position] = u8::try_from(xorshift(&mut state) % 256).unwrap_or(0),
                    1 => {
                        bytes.remove(position);
                    }
                    _ => bytes.insert(position, b"{}()[];\"'`/*"[position % 12]),
                }
                if bytes.is_empty() {
                    bytes.push(b'x');
                }
            }
            if let Ok(found) = outline(language, &bytes, &limits) {
                assert!(found.symbols.len() <= 50);
                for symbol in &found.symbols {
                    assert!(symbol.start_byte <= symbol.end_byte && symbol.end_byte <= bytes.len());
                    assert!(symbol.parent.is_none_or(|parent| parent < found.symbols.len()));
                }
            }
        }
    }
}

#[test]
fn queries_return_captures_and_reject_bad_input() {
    let query = "(function_item name: (identifier) @fn) (struct_item name: (type_identifier) @ty)";
    let found =
        run_query(Language::Rust, RUST.as_bytes(), query, &SyntaxLimits::default()).unwrap();
    let captured: Vec<(&str, &str)> = found
        .matches
        .iter()
        .flat_map(|matched| matched.captures.iter())
        .map(|capture| (capture.name.as_str(), capture.text.as_str()))
        .collect();
    assert_eq!(captured, vec![("ty", "Point"), ("fn", "draw"), ("fn", "helper"), ("fn", "main")]);
    assert!(matches!(
        run_query(Language::Rust, RUST.as_bytes(), "(no_such_node) @x", &SyntaxLimits::default()),
        Err(SyntaxError::InvalidQuery(_))
    ));
    assert!(matches!(
        run_query(Language::Rust, RUST.as_bytes(), "(", &SyntaxLimits::default()),
        Err(SyntaxError::InvalidQuery(_))
    ));
    let huge = "(identifier) @x ".repeat(2_000);
    assert!(matches!(
        run_query(Language::Rust, RUST.as_bytes(), &huge, &SyntaxLimits::default()),
        Err(SyntaxError::QueryTooLarge { .. })
    ));
}

#[test]
fn query_results_are_bounded_and_clipped() {
    let limits =
        SyntaxLimits { max_query_matches: 2, capture_text_bytes: 5, ..SyntaxLimits::default() };
    let found = run_query(Language::Rust, RUST.as_bytes(), "(function_item) @f", &limits).unwrap();
    assert_eq!(found.matches.len(), 2);
    assert_eq!(found.stopped, Some(super::QueryStop::Matches));
    assert!(found.matches[0].captures[0].text.chars().count() <= 6);
}

#[test]
fn a_query_that_runs_out_of_time_says_so() {
    let source = "fn f() {}\n".repeat(60_000);
    let limits = SyntaxLimits {
        max_source_bytes: source.len(),
        query_timeout: Duration::ZERO,
        max_query_matches: usize::MAX,
        ..SyntaxLimits::default()
    };
    let found =
        run_query(Language::Rust, source.as_bytes(), "(function_item) @f", &limits).unwrap();
    assert_eq!(found.stopped, Some(super::QueryStop::Time));
    assert!(found.matches.len() < 60_000);
}

#[test]
fn query_paths_pick_the_dialect() {
    let path = RelativePath::parse("a.tsx").unwrap();
    let found = run_query_path(
        &path,
        b"const a = <b/>;\n",
        "(jsx_self_closing_element) @e",
        &SyntaxLimits::default(),
    )
    .unwrap();
    assert_eq!(found.matches.len(), 1);
}

fn write_tree(root: &WorkspaceRoot, files: &[(&str, &str)]) {
    for (path, content) in files {
        let path = RelativePath::parse(path).unwrap();
        root.write_file(&path, content.as_bytes(), false, WriteMode::CreateNew).unwrap();
    }
}

#[test]
fn symbol_search_filters_by_name_kind_language_and_prefix() {
    let directory = tempfile::tempdir().unwrap();
    let root = WorkspaceRoot::open(directory.path()).unwrap();
    write_tree(
        &root,
        &[("src/a.rs", RUST), ("web/app.py", PYTHON), ("web/big.go", GO), ("notes.md", "# main")],
    );
    std::fs::create_dir_all(directory.path().join("node_modules/x")).unwrap();
    std::fs::write(directory.path().join("node_modules/x/skip.py"), "def main(): pass\n").unwrap();
    let options =
        SymbolSearchOptions { name: Some("MAIN".to_owned()), ..SymbolSearchOptions::default() };
    let found = symbols_in_worktree(&root, &options).unwrap();
    let paths: Vec<String> = found.symbols.iter().map(|hit| hit.path.to_string()).collect();
    assert_eq!(paths, vec!["src/a.rs", "web/app.py", "web/big.go"]);
    assert_eq!(found.files_parsed, 3);
    let options = SymbolSearchOptions {
        name: Some("main".to_owned()),
        exact: true,
        languages: vec![Language::Go],
        kinds: vec![SymbolKind::Function],
        ..SymbolSearchOptions::default()
    };
    assert_eq!(symbols_in_worktree(&root, &options).unwrap().symbols.len(), 1);
    let options = SymbolSearchOptions {
        path_prefix: Some(RelativePath::parse("web").unwrap()),
        ..SymbolSearchOptions::default()
    };
    let found = symbols_in_worktree(&root, &options).unwrap();
    assert!(
        found.symbols.iter().all(|hit| hit.path.starts_with(&RelativePath::parse("web").unwrap()))
    );
}

#[test]
fn symbol_search_budgets_are_reported() {
    let directory = tempfile::tempdir().unwrap();
    let root = WorkspaceRoot::open(directory.path()).unwrap();
    write_tree(&root, &[("a.rs", RUST), ("b.rs", RUST), ("c.rs", RUST)]);
    let options = SymbolSearchOptions { max_results: 4, ..SymbolSearchOptions::default() };
    let found = symbols_in_worktree(&root, &options).unwrap();
    assert_eq!(found.symbols.len(), 4);
    assert_eq!(found.truncated, Some(crate::search::SearchTruncation::Matches));
    let options = SymbolSearchOptions { max_files: 1, ..SymbolSearchOptions::default() };
    let found = symbols_in_worktree(&root, &options).unwrap();
    assert_eq!(found.truncated, Some(crate::search::SearchTruncation::Files));
    assert_eq!(found.files_parsed, 1);
    let limits = SyntaxLimits { max_source_bytes: 10, ..SyntaxLimits::default() };
    let options = SymbolSearchOptions { limits, ..SymbolSearchOptions::default() };
    let found = symbols_in_worktree(&root, &options).unwrap();
    assert_eq!(found.skipped_large, 3);
    assert_eq!(found.files_parsed, 0);
}

#[test]
fn symbols_come_from_a_commit_tree_too() {
    let fixture = Fixture::new();
    let owned: Vec<(&str, &[u8], u32)> = vec![
        ("src/a.rs", RUST.as_bytes(), FILE_MODE),
        ("app/main.py", PYTHON.as_bytes(), FILE_MODE),
    ];
    let tree = fixture.tree_from(&owned);
    let repository = fixture.open();
    let options =
        SymbolSearchOptions { name: Some("greeter".to_owned()), ..SymbolSearchOptions::default() };
    let found = repository.symbols_in_tree(&tree, &options).unwrap();
    assert_eq!(found.symbols.len(), 1);
    assert_eq!(found.symbols[0].path.as_str(), "app/main.py");
}
