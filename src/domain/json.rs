//! Lightweight, zero-dependency JSON parsing helpers used by settings, themes, and shortcuts.

/// Splits a JSON fragment at `delimiter` only at nesting depth 0 (outside strings, objects, and arrays),
/// returning `(byte_offset, slice)` for each part or `(byte_offset, error_message)` on syntax errors.
pub fn split_json_top_level_with_offsets(
    input: &str,
    delimiter: char,
) -> Result<Vec<(usize, &str)>, (usize, String)> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut start = 0usize;
    let mut last_open_string = 0usize;
    let mut last_open_bracket = 0usize;

    for (idx, ch) in input.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                last_open_string = idx;
            }
            '{' | '[' => {
                if depth == 0 {
                    last_open_bracket = idx;
                }
                depth += 1;
            }
            '}' | ']' => {
                depth = depth
                    .checked_sub(1)
                    .ok_or_else(|| (idx, "Unexpected closing bracket in JSON".to_string()))?;
            }
            c if c == delimiter && depth == 0 => {
                parts.push((start, &input[start..idx]));
                start = idx + ch.len_utf8();
            }
            _ => {}
        }
    }
    if in_string {
        return Err((last_open_string, "Unterminated string in JSON".to_string()));
    }
    if depth != 0 {
        return Err((
            last_open_bracket,
            "Unterminated bracket in JSON".to_string(),
        ));
    }
    parts.push((start, &input[start..]));
    Ok(parts)
}

/// Splits a JSON fragment at `delimiter` only at nesting depth 0 (outside strings, objects, and arrays).
pub fn split_json_top_level(input: &str, delimiter: char) -> Result<Vec<&str>, String> {
    split_json_top_level_with_offsets(input, delimiter)
        .map(|parts| parts.into_iter().map(|(_, s)| s).collect())
        .map_err(|(_, msg)| msg)
}

pub fn split_json_key_value(entry: &str) -> Result<(&str, &str), String> {
    let mut in_string = false;
    let mut escaped = false;
    for (idx, ch) in entry.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            ':' => return Ok((&entry[..idx], &entry[idx + 1..])),
            _ => {}
        }
    }
    Err(format!("Invalid entry: {entry}"))
}

pub fn unquote_json(s: &str) -> Result<&str, String> {
    s.strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .ok_or_else(|| format!("Expected quoted string: {s}"))
}

pub fn parse_json_string(val: &str) -> Result<String, String> {
    let inner = unquote_json(val)?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('/') => out.push('/'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(other) => {
                    return Err(format!("Unsupported escape sequence \\{other} in {val}"));
                }
                None => return Err(format!("Unterminated escape sequence in {val}")),
            }
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}
