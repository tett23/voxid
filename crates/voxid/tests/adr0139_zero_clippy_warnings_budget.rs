//! Tests for ADR 0139: zero clippy warnings budget
//! (docs/adr/0139-zero-clippy-warnings-budget.md).

use std::collections::HashMap;

const BUDGETS_MD: &str = include_str!("../../../docs/budgets.md");
const EXPECTED_BUDGETS_HEADER: &str = "| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |";

/// Split a Markdown table row into trimmed cells, preserving escaped `\|` inside cells.
fn split_markdown_row(row: &str) -> Option<Vec<String>> {
    let trimmed = row.trim();
    if !trimmed.starts_with('|') || !trimmed.ends_with('|') {
        return None;
    }

    let inner = &trimmed[1..trimmed.len() - 1];
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut chars = inner.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\\'
            && let Some(&'|') = chars.peek()
        {
            current.push('|');
            chars.next();
            continue;
        }
        if ch == '|' {
            cells.push(current.trim().to_string());
            current.clear();
        } else {
            current.push(ch);
        }
    }
    cells.push(current.trim().to_string());

    Some(cells)
}

#[derive(Debug, PartialEq)]
enum JsonValue {
    Null,
    Bool(bool),
    Number,
    String(String),
    Array(Vec<JsonValue>),
    Object(HashMap<String, JsonValue>),
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self) -> Result<JsonValue, &'static str> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'"') => self.parse_string().map(JsonValue::String),
            Some(b't') => self.expect_bytes(b"true").map(|()| JsonValue::Bool(true)),
            Some(b'f') => self.expect_bytes(b"false").map(|()| JsonValue::Bool(false)),
            Some(b'n') => self.expect_bytes(b"null").map(|()| JsonValue::Null),
            Some(b'-' | b'0'..=b'9') => self.parse_number().map(|()| JsonValue::Number),
            _ => Err("unexpected token"),
        }
    }

    fn expect_bytes(&mut self, expected: &[u8]) -> Result<(), &'static str> {
        if self.bytes[self.pos..].starts_with(expected) {
            self.pos += expected.len();
            Ok(())
        } else {
            Err("unexpected literal")
        }
    }

    fn parse_string(&mut self) -> Result<String, &'static str> {
        if self.peek() != Some(b'"') {
            return Err("expected '\"'");
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = *self.bytes.get(self.pos).ok_or("unterminated escape")?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\x08'),
                        b'f' => out.push('\x0c'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hex = self.bytes.get(self.pos..self.pos + 4).ok_or("bad \\u")?;
                            let s = std::str::from_utf8(hex).map_err(|_| "bad utf8")?;
                            let code = u32::from_str_radix(s, 16).map_err(|_| "bad hex")?;
                            if let Some(c) = char::from_u32(code) {
                                out.push(c);
                            }
                            self.pos += 4;
                        }
                        _ => return Err("unknown escape"),
                    }
                }
                _ => {
                    let start = self.pos - 1;
                    while self.pos < self.bytes.len()
                        && self.bytes[self.pos] != b'"'
                        && self.bytes[self.pos] != b'\\'
                    {
                        self.pos += 1;
                    }
                    let slice = std::str::from_utf8(&self.bytes[start..self.pos])
                        .map_err(|_| "invalid utf8")?;
                    out.push_str(slice);
                }
            }
        }
        Err("unterminated string")
    }

    fn parse_number(&mut self) -> Result<(), &'static str> {
        let start = self.pos;
        while self.pos < self.bytes.len()
            && matches!(
                self.bytes[self.pos],
                b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9'
            )
        {
            self.pos += 1;
        }
        if self.pos == start {
            Err("empty number")
        } else {
            Ok(())
        }
    }

    fn parse_array(&mut self) -> Result<JsonValue, &'static str> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonValue::Array(items));
                }
                _ => return Err("expected ',' or ']'"),
            }
        }
    }

    fn parse_object(&mut self) -> Result<JsonValue, &'static str> {
        self.pos += 1; // '{'
        let mut map = HashMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonValue::Object(map));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err("expected ':'");
            }
            self.pos += 1;
            let val = self.parse_value()?;
            map.insert(key, val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonValue::Object(map));
                }
                _ => return Err("expected ',' or '}'"),
            }
        }
    }
}

/// Count compiler warning diagnostics in `cargo clippy --message-format=json` output
/// using the same rule as `docs/budgets.md`:
/// `reason == "compiler-message"` and `message.level == "warning"`.
fn count_clippy_warnings(json_lines: &str) -> Result<usize, &'static str> {
    let mut warnings = 0usize;
    for line in json_lines.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parser = JsonParser::new(trimmed);
        let value = parser.parse_value()?;
        parser.skip_ws();
        if parser.pos != trimmed.len() {
            return Err("trailing characters after JSON object");
        }
        if let JsonValue::Object(root) = value
            && matches!(root.get("reason"), Some(JsonValue::String(r)) if r == "compiler-message")
            && let Some(JsonValue::Object(msg)) = root.get("message")
            && matches!(msg.get("level"), Some(JsonValue::String(l)) if l == "warning")
        {
            warnings += 1;
        }
    }
    Ok(warnings)
}

#[test]
fn adr0139_i1_a2_budgets_md_has_zero_clippy_warnings_row() {
    let lines: Vec<&str> = BUDGETS_MD.lines().map(str::trim).collect();
    let header_idx = lines
        .iter()
        .position(|line| *line == EXPECTED_BUDGETS_HEADER)
        .unwrap_or_else(|| {
            panic!("docs/budgets.md must contain exact header {EXPECTED_BUDGETS_HEADER:?}")
        });

    assert!(
        lines
            .get(header_idx + 1)
            .is_some_and(|sep| sep.starts_with("| ---")),
        "docs/budgets.md table header must be followed by a Markdown separator row"
    );

    let matching_rows: Vec<Vec<String>> = lines[header_idx + 2..]
        .iter()
        .take_while(|line| line.starts_with('|'))
        .filter_map(|line| split_markdown_row(line))
        .filter(|cells| {
            cells
                .first()
                .is_some_and(|name| name == "Clippy warning 数")
        })
        .collect();

    assert_eq!(
        matching_rows.len(),
        1,
        "docs/budgets.md must contain exactly one Clippy warning 数 row; found {matching_rows:?}"
    );

    let cells = &matching_rows[0];
    assert_eq!(
        cells.len(),
        6,
        "Clippy warning 数 row must have exactly 6 columns (no unescaped '|' inside cells): {cells:?}"
    );
    assert_eq!(cells[0], "Clippy warning 数");
    assert_eq!(cells[1], "warning 件数 (件)");
    assert_eq!(cells[2], "<=");
    assert_eq!(cells[3], "0");

    let cmd = &cells[4];
    assert!(
        cmd.starts_with('`') && cmd.ends_with('`') && cmd.len() > 2,
        "measurement command must be inline code: {cmd:?}"
    );
    assert!(
        cmd.contains("cargo")
            && cmd.contains("clippy")
            && cmd.contains("--workspace")
            && cmd.contains("--all-targets")
            && cmd.contains("--message-format=json")
            && cmd.contains("compiler-message")
            && cmd.contains("warning"),
        "measurement command must run cargo clippy --workspace --all-targets --message-format=json and count compiler-message warnings: {cmd:?}"
    );

    let adr_ref = &cells[5];
    assert!(
        adr_ref.contains("ADR 0139") && adr_ref.contains("A1"),
        "ADR column must reference ADR 0139 A1: {adr_ref:?}"
    );
}

#[test]
fn adr0139_i2_i3_clippy_json_warning_count_matches_diagnostics() {
    let zero_stream = r#"
{"reason":"compiler-artifact","package_id":"voxid 0.1.0","fresh":true}
{"reason":"build-finished","success":true}
"#;
    assert_eq!(count_clippy_warnings(zero_stream), Ok(0));

    let mixed_stream = r##"
{"reason":"compiler-artifact","package_id":"voxid 0.1.0","fresh":false}
{"reason":"compiler-message","package_id":"voxid 0.1.0","message":{"level":"warning","message":"unused variable"}}
{"reason":"compiler-message","package_id":"voxid 0.1.0","message":{"level":"note","message":"#[warn(unused_variables)] on by default"}}
{"reason":"compiler-message","package_id":"voxid 0.1.0","message":{"level":"help","message":"if this is intentional, prefix it with an underscore"}}
{"reason":"compiler-message","package_id":"voxid 0.1.0","message":{"level":"warning","message":"dead code"}}
{"reason":"compiler-message","package_id":"voxid 0.1.0","message":{"level":"error","message":"aborting due to previous error"}}
{"reason":"build-finished","success":false}
"##;
    assert_eq!(count_clippy_warnings(mixed_stream), Ok(2));

    assert_eq!(count_clippy_warnings(""), Ok(0));
    assert!(count_clippy_warnings("{not valid json}").is_err());
}
