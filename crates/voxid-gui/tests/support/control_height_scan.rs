//! Source scanner backing the root ADR 0235 `I6` tests.
//!
//! Blanks comments, string contents, and `#[cfg(test)]` items, then follows the bracket structure
//! of every element expression: `div()` or a `ui::controls` component call, its method chain, and
//! the `apply_*` / `with_*` calls wrapped around it.

/// Components of `ui/controls.rs` whose height comes from `apply_control_height`.
const COMPONENTS: &[&str] = &[
    "add_node_palette_trigger",
    "button",
    "button_disabled",
    "button_scaled",
    "button_shell",
    "button_with_icon",
    "collapsible_details_toggle",
    "icon_button",
    "on_off_toggle",
    "on_off_toggle_button",
    "on_off_toggle_scaled",
    "overflow_menu_trigger",
    "pill_button",
    "pill_button_danger",
    "pill_button_disabled",
    "pill_button_menu_item",
    "pill_button_scaled",
    "pill_button_with_icon",
    "pill_icon_button",
    "route_column_toggle",
    "small_icon_toggle",
    "small_toggle",
    "small_toggle_disabled",
    "small_toggle_scaled",
    "small_toggle_with_icon",
    "toggle_button",
];

const CONTROL_ROLES: &[&str] = &[
    "Button",
    "Switch",
    "Link",
    "TextInput",
    "SearchInput",
    "MenuItem",
];

const HEIGHT_METHODS: &[&str] = &[
    "h", "min_h", "max_h", "p", "py", "pt", "pb", "size", "min_size", "max_size",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Violation {
    /// A clickable or text-accepting `div()` that bypasses `apply_control_height`.
    BypassesControlHeight,
    /// A control whose caller overrides the height or the vertical padding.
    OverridesHeight,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub violation: Violation,
    pub line: usize,
    /// Source text that identifies the element: the `.id(` argument, or the component arguments.
    pub id_source: String,
}

/// Returns every violation in `source`, before the exception list is applied.
pub fn scan(source: &str) -> Vec<Finding> {
    let original: Vec<char> = source.chars().collect();
    let code = blank_test_items(blank_comments_and_strings(&original));
    let mut findings = Vec::new();
    for pos in 0..code.len() {
        let Some(name) = ident_at(&code, pos) else {
            continue;
        };
        let is_div = name == "div";
        if !is_div && !COMPONENTS.contains(&name.as_str()) {
            continue;
        }
        let open = pos + name.len();
        if code.get(open) != Some(&'(') || is_definition_or_method(&code, pos) {
            continue;
        }
        let Some(close) = matching_close(&code, open) else {
            continue;
        };
        if is_div && close != open + 1 {
            continue;
        }
        let element = follow_element(&code, pos, close + 1);
        let id_source = if is_div {
            // Elements without an `id` cannot be clicked, so they are not controls.
            match element.methods.iter().find(|m| m.name == "id") {
                Some(m) => original[m.args.0..m.args.1].iter().collect(),
                None => continue,
            }
        } else {
            original[open + 1..close].iter().collect::<String>()
        };
        let line = 1 + code[..pos].iter().filter(|c| **c == '\n').count();
        let through = !is_div || element.wrappers.iter().any(|w| w == "apply_control_height");
        if through {
            if element.methods.iter().any(|m| is_height_method(&m.name)) {
                findings.push(Finding {
                    violation: Violation::OverridesHeight,
                    line,
                    id_source,
                });
            }
        } else if element.methods.iter().any(|m| is_control_method(m, &code)) {
            findings.push(Finding {
                violation: Violation::BypassesControlHeight,
                line,
                id_source,
            });
        }
    }
    findings
}

/// Returns the source of every `.id(` argument and of every component call's arguments.
pub fn id_sources(source: &str) -> Vec<String> {
    let original: Vec<char> = source.chars().collect();
    let code = blank_test_items(blank_comments_and_strings(&original));
    (0..code.len())
        .filter_map(|pos| {
            let name = ident_at(&code, pos)?;
            let is_id = name == "id" && pos > 0 && code[pos - 1] == '.';
            let open = pos + name.len();
            if code.get(open) != Some(&'(') || !(is_id || COMPONENTS.contains(&name.as_str())) {
                return None;
            }
            let close = matching_close(&code, open)?;
            Some(original[open + 1..close].iter().collect())
        })
        .collect()
}

struct Method {
    name: String,
    /// Range of the argument source, without the parentheses.
    args: (usize, usize),
}

struct Element {
    methods: Vec<Method>,
    wrappers: Vec<String>,
}

fn is_height_method(name: &str) -> bool {
    HEIGHT_METHODS
        .iter()
        .any(|m| name == *m || name.strip_prefix(m).is_some_and(|r| r.starts_with('_')))
}

fn is_control_method(method: &Method, code: &[char]) -> bool {
    match method.name.as_str() {
        "on_click" | "track_focus" | "cursor_text" => true,
        "role" => {
            let args: String = code[method.args.0..method.args.1].iter().collect();
            let role = args.trim().rsplit("::").next().unwrap_or_default().trim();
            CONTROL_ROLES.contains(&role)
        }
        _ => false,
    }
}

/// Follows the method chain from `end`, then each wrapping call that takes the element first.
fn follow_element(code: &[char], start: usize, end: usize) -> Element {
    let mut element = Element {
        methods: Vec::new(),
        wrappers: Vec::new(),
    };
    let (mut start, mut end) = (start, end);
    loop {
        end = follow_methods(code, end, &mut element.methods);
        let Some((name, name_pos, open)) = wrapping_call(code, start) else {
            return element;
        };
        let Some(close) = matching_close(code, open) else {
            return element;
        };
        if !matches!(code.get(skip_ws(code, end)), Some(',' | ')')) {
            return element;
        }
        element.wrappers.push(name);
        start = name_pos;
        end = close + 1;
    }
}

fn follow_methods(code: &[char], mut end: usize, methods: &mut Vec<Method>) -> usize {
    loop {
        let dot = skip_ws(code, end);
        if code.get(dot) != Some(&'.') {
            return end;
        }
        let name_pos = skip_ws(code, dot + 1);
        let Some(name) = ident_at(code, name_pos) else {
            return end;
        };
        let mut open = name_pos + name.len();
        if code.get(open) == Some(&':') && code.get(open + 1) == Some(&':') {
            // Turbofish such as `drag_over::<T>(`.
            while open < code.len() && code[open] != '(' {
                open += 1;
            }
        }
        if code.get(open) != Some(&'(') {
            return end;
        }
        let Some(close) = matching_close(code, open) else {
            return end;
        };
        methods.push(Method {
            name,
            args: (open + 1, close),
        });
        end = close + 1;
    }
}

/// Finds `name(` directly before `start`, where `name` is an `apply_*` or `with_*` function.
fn wrapping_call(code: &[char], start: usize) -> Option<(String, usize, usize)> {
    let mut start = start;
    // Skip a path prefix such as `crate::ui::`.
    while start > 0 && (is_ident(code[start - 1]) || code[start - 1] == ':') {
        start -= 1;
    }
    let open = (0..start).rev().find(|i| !code[*i].is_whitespace())?;
    if code[open] != '(' {
        return None;
    }
    let mut name_pos = open;
    while name_pos > 0 && is_ident(code[name_pos - 1]) {
        name_pos -= 1;
    }
    let name: String = code[name_pos..open].iter().collect();
    let is_method = name_pos > 0 && code[name_pos - 1] == '.';
    ((name.starts_with("apply_") || name.starts_with("with_")) && !is_method)
        .then_some((name, name_pos, open))
}

fn is_definition_or_method(code: &[char], pos: usize) -> bool {
    let before: String = code[pos.saturating_sub(8)..pos].iter().collect();
    before.ends_with('.') || before.trim_end().ends_with("fn")
}

fn ident_at(code: &[char], pos: usize) -> Option<String> {
    let first = *code.get(pos)?;
    if !is_ident(first) || first.is_ascii_digit() || (pos > 0 && is_ident(code[pos - 1])) {
        return None;
    }
    Some(code[pos..].iter().take_while(|c| is_ident(**c)).collect())
}

fn is_ident(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn skip_ws(code: &[char], mut pos: usize) -> usize {
    while code.get(pos).is_some_and(|c| c.is_whitespace()) {
        pos += 1;
    }
    pos
}

fn matching_close(code: &[char], open: usize) -> Option<usize> {
    let mut depth = 0_usize;
    for (i, c) in code.iter().enumerate().skip(open) {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Replaces comments and the contents of string and char literals with spaces, keeping offsets.
fn blank_comments_and_strings(src: &[char]) -> Vec<char> {
    let mut out = src.to_vec();
    let mut i = 0;
    while i < src.len() {
        let next = src.get(i + 1).copied();
        let end = match (src[i], next) {
            ('/', Some('/')) => (i..src.len())
                .find(|j| src[*j] == '\n')
                .unwrap_or(src.len()),
            ('/', Some('*')) => block_comment_end(src, i),
            ('"', _) => string_end(src, i + 1),
            ('r', Some('"' | '#')) if i == 0 || !is_ident(src[i - 1]) => {
                match raw_string_end(src, i) {
                    Some(end) => end,
                    None => {
                        i += 1;
                        continue;
                    }
                }
            }
            // A char literal; a lifetime has no closing quote right after it.
            ('\'', Some('\\')) => (i + 3..src.len())
                .find(|j| src[*j] == '\'')
                .map_or(src.len(), |j| j + 1),
            ('\'', _) if src.get(i + 2) == Some(&'\'') => i + 3,
            _ => {
                i += 1;
                continue;
            }
        };
        for c in &mut out[i..end] {
            if *c != '\n' {
                *c = ' ';
            }
        }
        i = end;
    }
    out
}

fn block_comment_end(src: &[char], start: usize) -> usize {
    let mut depth = 0_usize;
    let mut i = start;
    while i < src.len() {
        match (src[i], src.get(i + 1)) {
            ('/', Some('*')) => {
                depth += 1;
                i += 2;
            }
            ('*', Some('/')) => {
                depth -= 1;
                i += 2;
                if depth == 0 {
                    return i;
                }
            }
            _ => i += 1,
        }
    }
    src.len()
}

fn string_end(src: &[char], mut i: usize) -> usize {
    while i < src.len() {
        match src[i] {
            '\\' => i += 2,
            '"' => return i + 1,
            _ => i += 1,
        }
    }
    src.len()
}

fn raw_string_end(src: &[char], start: usize) -> Option<usize> {
    let hashes = src[start + 1..].iter().take_while(|c| **c == '#').count();
    let open = start + 1 + hashes;
    if src.get(open) != Some(&'"') {
        return None;
    }
    let end = (open + 1..src.len())
        .find(|i| src[*i] == '"' && (1..=hashes).all(|k| src.get(*i + k) == Some(&'#')));
    Some(end.map_or(src.len(), |i| i + 1 + hashes))
}

/// Blanks each item that follows `#[cfg(test)]`.
fn blank_test_items(mut code: Vec<char>) -> Vec<char> {
    let marker: Vec<char> = "#[cfg(test)]".chars().collect();
    let mut i = 0;
    while i + marker.len() <= code.len() {
        if code[i..i + marker.len()] != marker[..] {
            i += 1;
            continue;
        }
        let mut end = i + marker.len();
        while end < code.len() {
            match code[end] {
                ';' | ',' => {
                    end += 1;
                    break;
                }
                '{' => {
                    end = matching_close(&code, end).map_or(code.len(), |c| c + 1);
                    break;
                }
                '(' | '[' => end = matching_close(&code, end).map_or(code.len(), |c| c + 1),
                _ => end += 1,
            }
        }
        for c in &mut code[i..end] {
            if *c != '\n' {
                *c = ' ';
            }
        }
        i = end;
    }
    code
}
