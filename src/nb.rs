//! Notebook (`nbformat`) text, canonical serialization, cell normalization, ID repair, Markdown section hierarchy, and image-skipping read-only parsing.

use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;

/// Multiline `nbformat` text (a JSON string or array of strings) joined into one string.
pub fn text_str(v: &Value) -> String {
    match v { Value::String(s) => s.clone(), Value::Array(a) => a.iter().filter_map(Value::as_str).collect(), _ => String::new() }
}

/// Strict version of `text_str` that rejects non-string values and arrays containing non-strings.
pub fn try_text_str(v: &Value) -> Result<String, &'static str> {
    match v {
        Value::String(s) => Ok(s.clone()), Value::Array(a) => a.iter().map(|e| e.as_str().ok_or("multiline text array must contain strings")).collect(),
        _ => Err("multiline text must be a string or array of strings")
    }
}

/// Replace `cell["source"]` with `text`, preserving line-array storage when the existing source is an array.
pub fn set_source(cell: &mut Value, text: String) {
    cell["source"] =
        if cell["source"].is_array() { Value::Array(text.split_inclusive('\n').map(|s| Value::String(s.into())).collect()) } else { Value::String(text) };
}

/// Empty `nbformat` 4.5 notebook JSON value.
pub fn empty_notebook() -> Value { json!({"cells": [], "metadata": {}, "nbformat": 4, "nbformat_minor": 5}) }

/// Notebook language from `metadata.kernelspec.language`, falling back to `metadata.language_info.name`.
pub fn nb_lang(nb: &Value) -> Option<&str> {
    let m = &nb["metadata"];
    m["kernelspec"]["language"].as_str().filter(|s| !s.is_empty()).or_else(|| m["language_info"]["name"].as_str().filter(|s| !s.is_empty()))
}

struct Sorted<'a>(&'a Value);

impl Serialize for Sorted<'_> {
    fn serialize<S: Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Value::Array(a) => ser.collect_seq(a.iter().map(Sorted)),
            Value::Object(m) => {
                let mut pairs: Vec<_> = m.iter().collect();
                pairs.sort_by_key(|(a, _)| *a);
                ser.collect_map(pairs.into_iter().map(|(k, v)| (k, Sorted(v))))
            }
            v => v.serialize(ser),
        }
    }
}

/// Canonical `nbformat` JSON bytes with recursively sorted keys, one-space indentation, and a trailing newline.
pub fn nb_to_bytes(nb: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut out, serde_json::ser::PrettyFormatter::with_indent(b" "));
    Sorted(nb).serialize(&mut ser).expect("Value serializes");
    out.push(b'\n');
    out
}

fn is_json_mime(mime: &str) -> bool { mime == "application/json" || (mime.starts_with("application/") && mime.ends_with("+json")) }

fn norm_text(v: &mut Value) { if let Value::Array(arr) = v && arr.iter().all(Value::is_string) { *v = Value::String(text_str(v)); } }

fn norm_mime_map(map: &mut Map<String, Value>) { for (mime, v) in map { if !is_json_mime(mime) { norm_text(v); } } }

/// Rejoin string-array text fields (`source`, non-JSON `attachments` values, stream `text`, and non-JSON `data` values) into strings in place without touching `traceback` arrays.
pub fn normalize_cell_text(cell: &mut Value) {
    let Some(obj) = cell.as_object_mut() else { return };
    if let Some(src) = obj.get_mut("source") { norm_text(src); }
    if let Some(Value::Object(atts)) = obj.get_mut("attachments") {
        for att in atts.values_mut() { if let Some(by_mime) = att.as_object_mut() { norm_mime_map(by_mime); } }
    }
    if let Some(Value::Array(outs)) = obj.get_mut("outputs") {
        for out in outs {
            let Some(o) = out.as_object_mut() else { continue };
            if let Some(t) = o.get_mut("text") { norm_text(t); }
            if let Some(Value::Object(data)) = o.get_mut("data") { norm_mime_map(data); }
        }
    }
}

/// Reconcile a cell's fields with its `cell_type`: ensure `metadata` is an object, keep `outputs` and `execution_count` only on code cells, drop null or empty `attachments`, and normalize multiline text.
pub fn conform_cell(cell: &mut Value) {
    let Some(obj) = cell.as_object_mut() else { return };
    if !obj.get("metadata").is_some_and(Value::is_object) { obj.insert("metadata".into(), json!({})); }
    if obj.get("cell_type").and_then(Value::as_str) == Some("code") {
        if !obj.get("outputs").is_some_and(Value::is_array) { obj.insert("outputs".into(), json!([])); }
        obj.entry("execution_count").or_insert(Value::Null);
    } else {
        obj.remove("outputs");
        obj.remove("execution_count");
    }
    if obj.get("attachments").is_some_and(|a| a.is_null() || a.as_object().is_some_and(Map::is_empty)) { obj.remove("attachments"); }
    normalize_cell_text(cell);
}

/// Replace missing, empty, or duplicate cell IDs in place using `new_id`, keeping the first occurrence of each existing ID. Returns `true` when any cell changes. `new_id` must eventually produce non-empty IDs not already in the notebook.
pub fn repair_ids(nb: &mut Value, mut new_id: impl FnMut() -> String) -> bool {
    let Some(cells) = nb["cells"].as_array_mut() else { return false };
    let mut reserved: HashSet<String> = cells.iter().filter_map(|c| c["id"].as_str().filter(|s| !s.is_empty()).map(str::to_owned)).collect();
    let mut seen = HashSet::with_capacity(cells.len());
    let mut changed = false;
    for c in cells {
        let Some(obj) = c.as_object_mut() else { continue };
        let existing = obj.get("id").and_then(Value::as_str).filter(|s| !s.is_empty());
        if let Some(id) = existing && seen.insert(id.to_owned()) { continue; }
        let fresh = loop { let cand = new_id(); if !cand.is_empty() && reserved.insert(cand.clone()) { break cand; } };
        obj.insert("id".into(), fresh.into());
        changed = true;
    }
    changed
}

/// Heading level (`1..=6`) and line of the first non-blank line not starting with `#|` at column 0, when it matches `#{1,6} <word-char>`.
pub fn heading_line(source: &str) -> Option<(usize, &str)> {
    let line = source.lines().find(|l| !l.trim().is_empty() && !l.starts_with("#|"))?;
    let level = line.bytes().take_while(|&b| b == b'#').count();
    let first = line.get(level..)?.strip_prefix(' ')?.chars().next()?;
    ((1..=6).contains(&level) && (first.is_alphanumeric() || first == '_')).then_some((level, line))
}

/// Heading level (`1..=6`) from `heading_line`, or `0` when the cell does not start with a heading.
pub fn heading_level(source: &str) -> usize { heading_line(source).map_or(0, |(lvl, _)| lvl) }

/// Zero-based index of the first cell with non-empty `id`.
pub fn cell_pos(cells: &[Value], id: &str) -> Option<usize> { (!id.is_empty()).then(|| cells.iter().position(|c| c["id"].as_str() == Some(id))).flatten() }

/// The notebook's cell IDs in order and its cells keyed by ID. Returns `None` if `cells` is not an array or any cell ID is missing, empty, or repeated.
pub fn cells_by_id(nb: &Value) -> Option<(Vec<&str>, HashMap<&str, &Value>)> {
    let cells = nb["cells"].as_array()?;
    let ids: Vec<_> = cells.iter().map(|c| c["id"].as_str().filter(|s| !s.is_empty())).collect::<Option<_>>()?;
    let map: HashMap<_, _> = ids.iter().copied().zip(cells.iter()).collect();
    (map.len() == ids.len()).then_some((ids, map))
}

fn merge3<T: PartialEq>(base: T, ours: T, theirs: T) -> Option<T> {
    if ours == theirs || theirs == base { Some(ours) } else { (ours == base).then_some(theirs) }
}

fn merge_objects(base: &Map<String, Value>, ours: &Map<String, Value>, theirs: &Map<String, Value>, skip: Option<&str>) -> Option<Map<String, Value>> {
    let keys: BTreeSet<&String> = base.keys().chain(ours.keys()).chain(theirs.keys()).filter(|k| Some(k.as_str()) != skip).collect();
    let mut out = Map::new();
    for k in keys {
        let sides = (base.get(k), ours.get(k), theirs.get(k));
        let chosen = match (merge3(sides.0, sides.1, sides.2), sides) {
            (Some(v), _) => v.cloned(),
            (None, (Some(Value::Object(b)), Some(Value::Object(o)), Some(Value::Object(t)))) => Some(merge_objects(b, o, t, None)?.into()), _ => return None
        };
        if let Some(v) = chosen { out.insert(k.clone(), v); }
    }
    Some(out)
}

/// Cell-level 3-way merge from `base`. Keeps disjoint cell and metadata edits and one side's cell order; returns `None` on conflicts or invalid cell IDs.
pub fn merge_notebooks(base: &Value, ours: &Value, theirs: &Value) -> Option<Value> {
    let mut merged = merge_objects(base.as_object()?, ours.as_object()?, theirs.as_object()?, Some("cells"))?;
    let ((b_ids, b), (o_ids, o), (t_ids, t)) = (cells_by_id(base)?, cells_by_id(ours)?, cells_by_id(theirs)?);
    let all: BTreeSet<&str> = b_ids.iter().chain(&o_ids).chain(&t_ids).copied().collect();
    let mut kept = HashMap::new();
    for id in all { if let Some(cell) = merge3(b.get(id), o.get(id), t.get(id))? { kept.insert(id, *cell); } }
    let ids = merge3(b_ids, o_ids, t_ids)?;
    if ids.len() != kept.len() { return None; }
    let cells: Vec<_> = ids.iter().map(|id| kept.get(id).map(|c| (*c).clone())).collect::<Option<_>>()?;
    merged.insert("cells".into(), cells.into());
    Some(merged.into())
}

/// Heading level (`1..=6`) for a non-prompt Markdown cell, or `0` otherwise.
pub fn cell_heading_level(cell: &Value) -> usize {
    if is_truthy(&cell["metadata"]["solveit_ai"]) || cell["cell_type"].as_str() != Some("markdown") { return 0; }
    match &cell["source"] { Value::String(s) => heading_level(s), _ => heading_level(&text_str(&cell["source"])) }
}

/// Range covering a Markdown heading cell at `idx` and its descendant cells; a non-heading selects `idx..idx + 1`, out-of-bounds returns `0..0`.
pub fn section_range(cells: &[Value], idx: usize) -> Range<usize> {
    let Some(level) = cells.get(idx).map(cell_heading_level) else { return 0..0; };
    if level == 0 { return idx..idx + 1; }
    let end = (idx + 1..cells.len()).find(|&i| (1..=level).contains(&cell_heading_level(&cells[i]))).unwrap_or(cells.len());
    idx..end
}

/// Enclosing Markdown heading indices for `idx`, outermost first, excluding `idx`.
pub fn ancestor_indices(cells: &[Value], idx: usize) -> Vec<usize> {
    let Some(start) = cells.get(idx).map(cell_heading_level) else { return Vec::new(); };
    let (mut level, mut parents) = (if start == 0 { usize::MAX } else { start }, Vec::new());
    for i in (0..idx).rev() {
        let l = cell_heading_level(&cells[i]);
        if (1..level).contains(&l) {
            parents.push(i);
            level = l;
            if level == 1 { break; }
        }
    }
    parents.reverse();
    parents
}

/// Lightweight read-only notebook parsed without allocating embedded images, HTML, or attachments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedNb { pub language: Option<String>, pub cells: Vec<ParsedCell> }

/// One cell from `parse_notebook`. `id` falls back to the zero-based cell index when absent. `md_output` holds the first non-empty `text/markdown` output from `display_data` or `execute_result`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCell {
    pub id: String, pub cell_type: String, pub source: String, pub nbdev: BTreeMap<String, String>, pub solveit_ai: bool, pub md_output: Option<String>
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawKernelspec { language: Option<String> }

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawLangInfo { name: Option<String> }

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawNbMeta { kernelspec: Option<RawKernelspec>, language_info: Option<RawLangInfo> }

#[derive(Deserialize)]
struct RawNb { #[serde(default)] cells: Vec<RawCell>, #[serde(default)] metadata: Option<RawNbMeta> }

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawMeta { nbdev: Value, solveit_ai: Value }

#[derive(Deserialize)]
struct RawData { #[serde(rename = "text/markdown")] markdown: Option<Source> }

#[derive(Deserialize)]
struct RawOutput { #[serde(default)] output_type: Option<String>, data: Option<RawData> }

#[derive(Deserialize)]
struct RawCell {
    id: Option<Value>, cell_type: Option<String>, metadata: Option<RawMeta>, #[serde(default)] source: Source, #[serde(default)] outputs: Option<Vec<RawOutput>>
}

#[derive(Deserialize, Default)]
#[serde(untagged)]
enum Source { Lines(Vec<String>), Text(String), #[default] Empty }

impl Source {
    fn into_text(self) -> String { match self { Self::Lines(v) => v.concat(), Self::Text(s) => s, Self::Empty => String::new() } }
}

/// Python-style JSON truthiness: false for null, false, numeric 0, and empty strings, arrays, or objects.
pub fn is_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false, Value::Bool(b) => *b, Value::Number(n) => n.as_f64() != Some(0.0), Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(), Value::Object(o) => !o.is_empty()
    }
}

/// Parse notebook JSON bytes into `ParsedNb`, skipping embedded images, plots, and attachments without allocating them.
pub fn parse_notebook(bytes: &[u8]) -> Result<ParsedNb, serde_json::Error> {
    let raw: RawNb = serde_json::from_slice(bytes)?;
    let language = raw.metadata.and_then(|m| {
        m.kernelspec.and_then(|k| k.language).filter(|s| !s.is_empty()).or_else(|| m.language_info.and_then(|l| l.name).filter(|s| !s.is_empty()))
    });
    let cells = raw.cells.into_iter().enumerate().map(|(index, c)| {
        let (solveit_ai, nbdev) = match c.metadata {
            Some(m) => (is_truthy(&m.solveit_ai), match m.nbdev {
                Value::Object(map) => map.into_iter().filter_map(|(k, v)| match v {
                    Value::String(s) => Some((k, s)), Value::Bool(b) => Some((k, b.to_string())), Value::Number(n) => Some((k, n.to_string())), _ => None
                }).collect(),
                _ => BTreeMap::new(),
            }),
            None => (false, BTreeMap::new()),
        };
        let id = match c.id { Some(Value::String(s)) => s, Some(Value::Null) | None => index.to_string(), Some(v) => v.to_string() };
        let md_output = c.outputs.into_iter().flatten().filter(|o| matches!(o.output_type.as_deref(), Some("display_data" | "execute_result")))
            .find_map(|o| Some(o.data?.markdown?.into_text()).filter(|s| !s.is_empty()));
        ParsedCell { id, cell_type: c.cell_type.unwrap_or_default(), source: c.source.into_text(), nbdev, solveit_ai, md_output }
    }).collect();
    Ok(ParsedNb { language, cells })
}
