//! Parsing and metadata inspection for `#|` nbdev cell directives.

use crate::nb::{is_truthy, text_str};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

fn directive_body(line: &str) -> Option<&str> { Some(line.trim_start().strip_prefix('#')?.trim_start().strip_prefix('|')?.trim()) }

/// Parse one `#| key[: value]` directive line into `(key, value)`. Returns `None` for non-directive or bare `#|` lines.
pub fn parse_directive(line: &str) -> Option<(&str, &str)> {
    let d = directive_body(line)?;
    let end = d.find(|c: char| c.is_whitespace() || c == ':').unwrap_or(d.len());
    let (k, v) = (&d[..end], d[end..].trim_start());
    (!k.is_empty()).then_some((k, v.strip_prefix(':').unwrap_or(v).trim()))
}

fn scan_leading<'a>(source: &'a str, mut on_dir: impl FnMut(&'a str, &'a str), mut out: Option<&mut String>) {
    let mut pos = 0;
    for line in source.split_inclusive('\n') {
        if directive_body(line).is_some() { if let Some((k, v)) = parse_directive(line) { on_dir(k, v); } } else {
            let s = line.trim_start();
            if s.is_empty() { }
            else if s.starts_with("%%") { if let Some(buf) = out.as_deref_mut() { buf.push_str(line); } }
            else { if let Some(buf) = out { buf.push_str(&source[pos..]); } break; }
        }
        pos += line.len();
    }
}

/// Strip leading `#|` directives (including bare `#|`) and blank lines from `source`, continuing past `%%` cell magics. Bare directives are stored as `"true"`.
pub fn strip_directives(source: &str) -> (String, Map<String, Value>) {
    let (mut text, mut dirs) = (String::new(), Map::new());
    scan_leading(source, |k, v| {
        dirs.insert(k.into(), if v.is_empty() { "true" } else { v }.into());
    }, Some(&mut text));
    (text, dirs)
}

fn flag_str(s: &str) -> bool { !matches!(s, "false" | "0") }
fn flag(v: &Value) -> bool { match v { Value::String(s) => flag_str(s), _ => is_truthy(v) } }
fn is_export_key(k: &str, include_internal: bool) -> bool { matches!(k, "export" | "exports") || (include_internal && k == "exporti") }

fn has_export_directive(source: &str, include_internal: bool) -> bool {
    let mut found = false;
    scan_leading(source, |k, v| found |= is_export_key(k, include_internal) && flag_str(v), None);
    found
}

/// Whether `cell["metadata"]["nbdev"]` marks `export` or `exports` active (truthy and not `"false"` or `"0"`).
pub fn meta_exported(cell: &Value) -> bool { let nbdev = &cell["metadata"]["nbdev"]; flag(&nbdev["export"]) || flag(&nbdev["exports"]) }

/// Whether `cell` carries an `export` or `exports` directive in `metadata.nbdev` or leading `#|` comments.
pub fn is_exported(cell: &Value) -> bool { meta_exported(cell) || has_export_directive(&text_str(&cell["source"]), false) }

/// Whether parsed `nbdev` metadata or leading `#|` directives in `source` mark a cell exported (`export` or `exports`, plus `exporti` when `include_internal`).
pub fn nbdev_exported(nbdev: &BTreeMap<String, String>, source: &str, include_internal: bool) -> bool {
    nbdev.iter().any(|(k, v)| is_export_key(k, include_internal) && flag_str(v)) || has_export_directive(source, include_internal)
}

/// Compact `[k k=v]` tag for `cell["metadata"]["nbdev"]` directives sorted by key, or `""` when none are present.
pub fn dir_tag(cell: &Value) -> String {
    let Some(map) = cell["metadata"]["nbdev"].as_object() else { return String::new() };
    let mut entries: Vec<_> = map.iter().collect();
    entries.sort_by_key(|(k, _)| *k);
    let parts: Vec<_> = entries.into_iter().filter_map(|(k, v)| match v {
        Value::Bool(true) => Some(k.clone()), Value::Bool(false) => Some(format!("{k}=false")),
        Value::String(s) => Some(if s.is_empty() || s == "true" { k.clone() } else { format!("{k}={s}") }), Value::Number(n) => Some(format!("{k}={n}")),
        _ => None
    }).collect();
    if parts.is_empty() { String::new() } else { format!("[{}]", parts.join(" ")) }
}
