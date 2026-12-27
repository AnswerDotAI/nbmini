//! Jupyter `iopub` output accumulation and text or Markdown output rendering.

use crate::nb::text_str;
use serde_json::{Map, Value, json};
use std::mem;

/// Text MIME types in reading preference order.
pub const TEXT_MIMES: [&str; 5] = ["text/markdown", "text/html", "application/javascript", "text/latex", "text/plain"];
/// Raster image MIME types accepted by vision APIs, in `fastcore.nbio.IMG_MIMES` order.
pub const IMG_MIMES: [&str; 3] = ["image/jpeg", "image/png", "image/webp"];
/// Byte ceiling for one rendered reply (`1 MiB`). Longer text keeps its end.
pub const TEXT_MAX: usize = 1 << 20;

const TB_MAXLEN: usize = 180;
const CUT_MARK: &str = "\n[output truncated]";

/// First MIME type from `mimes` that has a non-empty string or line-array value in `data`.
pub fn first_mime<'a>(data: &'a Map<String, Value>, mimes: &[&'static str]) -> Option<(&'static str, &'a Value)> {
    let full = |v: &&Value| match v {
        Value::String(s) => !s.is_empty(), Value::Array(a) => a.iter().filter_map(Value::as_str).any(|s| !s.is_empty()), _ => false
    };
    mimes.iter().find_map(|m| data.get(*m).filter(full).map(|v| (*m, v)))
}

/// Remove ANSI CSI and OSC escape sequences from `s`.
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' { out.push(c); continue; }
        match chars.next() {
            Some('[') => { for x in chars.by_ref() { if ('@'..='~').contains(&x) { break; } } }
            Some(']') => { while let Some(x) = chars.next() { if x == '\x07' || (x == '\x1b' && chars.next_if_eq(&'\\').is_some()) { break; } } }
            Some(_) | None => {}
        }
    }
    out
}

fn clean_cli(s: &str) -> String {
    let s = match s.rsplit_once("\x1b[?1049h") {
        Some((_, a)) => match a.rsplit_once("\x1b[?1049l") { Some((_, t)) => t, None => return String::new() }, None => s
    };
    s.replace("\r\n", "\n").split('\n').map(|l| {
        let l = l.trim_end_matches('\r');
        let l = l.rsplit('\r').next().unwrap_or(l);
        let mut out = String::with_capacity(l.len());
        for c in l.strip_suffix('\x08').unwrap_or(l).chars() { if c == '\x08' { out.pop(); } else { out.push(c); } }
        out
    }).collect::<Vec<_>>().join("\n")
}

fn py_str(s: &str) -> Option<String> {
    let q = s.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
    let inner = s.strip_prefix(q)?.strip_suffix(q)?;
    if !inner.contains(['\\', q]) { return Some(inner.to_owned()); }
    let mut cs = inner.chars();
    let hex = |cs: &mut std::str::Chars<'_>, n: usize| (0..n).try_fold(0u32, |acc, _| Some(acc * 16 + cs.next()?.to_digit(16)?)).and_then(char::from_u32);
    let mut out = String::with_capacity(inner.len());
    while let Some(c) = cs.next() {
        if c == q { return None; }
        out.push(if c != '\\' { c } else {
            match cs.next()? {
                'n' => '\n', 't' => '\t', 'r' => '\r', e @ ('\\' | '\'' | '"') => e, 'x' => hex(&mut cs, 2)?, 'u' => hex(&mut cs, 4)?, 'U' => hex(&mut cs, 8)?,
                _ => return None
            }
        });
    }
    Some(out)
}

fn tb_line(l: &str) -> Option<String> {
    if l.chars().count() <= TB_MAXLEN { return Some(l.to_string()); }
    if !l.trim().is_empty() && l.chars().all(|c| "~^ ".contains(c)) { return None; }
    if l.trim_start().starts_with("File ") || l.trim_start().starts_with("Cell ") { return Some(l.to_string()); }
    Some(l.chars().take(TB_MAXLEN).collect::<String>() + "…")
}

fn traceback(tb: &[Value], cap: bool) -> String {
    let chunks: Vec<String> = tb.iter().map(|c| strip_ansi(&text_str(c))).collect();
    if !cap { return chunks.join("\n"); }
    let Some((last, rest)) = chunks.split_last() else { return String::new() };
    rest.iter().map(|c| c.split('\n').filter_map(tb_line).collect::<Vec<_>>().join("\n")).chain([last.clone()]).collect::<Vec<_>>().join("\n")
}

fn error_text(out: &Value, cap: bool) -> String {
    if let Some(tb) = out["traceback"].as_array().map(|v| traceback(v, cap)).filter(|s| !s.is_empty()) { return tb; }
    let (name, val) = (strip_ansi(&text_str(&out["ename"])), strip_ansi(&text_str(&out["evalue"])));
    match (name.is_empty(), val.is_empty()) {
        (true, true) => String::new(), (true, false) => val, (false, true) => name, (false, false) => format!("{name}: {val}")
    }
}

fn strip_ws(mut s: String) -> String { s.retain(|c| !c.is_whitespace()); s }

/// First raster image in `out["data"]` (in `IMG_MIMES` order) with whitespace removed from its base64 payload.
pub fn image_payload(out: &Value) -> Option<(&'static str, String)> {
    let (mime, val) = first_mime(out["data"].as_object()?, &IMG_MIMES)?;
    let b64 = strip_ws(text_str(val));
    (!b64.is_empty()).then_some((mime, b64))
}

/// Keep the first `head` and last `tail` bytes of `text` at character boundaries, inserting a removed-byte marker in the middle when longer than `head + tail`.
pub fn keep_ends(text: String, head: usize, tail: usize) -> String {
    if text.len() <= head.saturating_add(tail) { return text; }
    let (a, b) = (text.floor_char_boundary(head), text.ceil_char_boundary(text.len() - tail));
    let sep = if a > 0 { "\n" } else { "" };
    format!("{}{sep}[{} bytes of output removed]\n{}", &text[..a], b - a, &text[b..])
}

fn is_display_env(s: &str) -> bool {
    s.strip_prefix(r"\begin{").is_some_and(|r| ["align", "equation", "gather", "multline", "eqnarray"].iter().any(|e| r.starts_with(e)))
}

/// Canonicalize `text/latex` delimiters to `\(...\)` and `\[...\]`, or `$...$` and `$$...$$` when `dollars` is `true`.
pub fn normalize_text_latex(s: &str, dollars: bool) -> String {
    if s.is_empty() { return String::new(); }
    let (disp, tex) = if let Some(inner) = s.strip_prefix(r"\[").and_then(|t| t.strip_suffix(r"\]")) {
        (true, inner)
    } else if let Some(inner) = s.strip_prefix(r"\(").and_then(|t| t.strip_suffix(r"\)")) {
        (false, inner)
    } else if let Some(inner) = s.strip_prefix("$$").and_then(|t| t.strip_suffix("$$")) {
        (true, inner)
    } else if let Some(inner) = s.strip_prefix('$').and_then(|t| t.strip_suffix('$')) { (false, inner) }
    else { (is_display_env(s), s) };
    match (dollars, disp) {
        (true, true) => format!("$${tex}$$"), (true, false) => format!("${tex}$"), (false, true) => format!(r"\[{tex}\]"),
        (false, false) => format!(r"\({tex}\)")
    }
}

/// Wrap `text` in a fence of at least three `ch` characters longer than any `ch` run inside `text`.
pub fn fenced(text: &str, info: &str, ch: char) -> String {
    let n = text.split(|c| c != ch).map(|r| r.chars().count()).max().unwrap_or(0).max(2) + 1;
    let fence: String = std::iter::repeat_n(ch, n).collect();
    format!("{fence}{info}\n{}\n{fence}", text.trim_end_matches('\n'))
}

fn msg2out(msg_type: &str, content: &Value) -> Option<Value> {
    let with_did = |c: &Value| {
        let mut meta = c.get("metadata").and_then(Value::as_object).cloned().unwrap_or_default();
        if let Some(did) = c["transient"]["display_id"].as_str().filter(|s| !s.is_empty()) { meta.insert("did".into(), did.into()); }
        Value::Object(meta)
    };
    let data = |c: &Value| c.get("data").filter(|v| v.is_object()).cloned().unwrap_or_else(|| json!({}));
    match msg_type {
        "stream" => Some(json!({"output_type": "stream", "name": content["name"].as_str().unwrap_or("stdout"), "text": text_str(&content["text"])})),
        "display_data" | "update_display_data" => Some(json!({"output_type": "display_data", "data": data(content), "metadata": with_did(content)})),
        "execute_result" => Some(json!({
            "output_type": "execute_result", "data": data(content), "metadata": with_did(content),
            "execution_count": content.get("execution_count").cloned().unwrap_or(Value::Null),
        })),
        "error" => Some(json!({
            "output_type": "error", "ename": text_str(&content["ename"]), "evalue": text_str(&content["evalue"]),
            "traceback": content.get("traceback").filter(|v| v.is_array()).cloned().unwrap_or_else(|| json!([])),
        })),
        _ => None,
    }
}

fn keep_start(s: &mut String, max_bytes: usize) {
    if s.len() > max_bytes {
        s.truncate(s.floor_char_boundary(max_bytes));
        s.push_str(CUT_MARK);
    }
}

fn cut_out(mut out: Value, max_bytes: usize) -> Value {
    if let Some(v) = out.get_mut("text") {
        let mut s = text_str(v);
        keep_start(&mut s, max_bytes);
        *v = s.into();
    }
    let (head, tail) = (max_bytes / 2, max_bytes - max_bytes / 2);
    let cap = |v: &mut Value| *v = keep_ends(text_str(v), head, tail).into();
    if let Some(v) = out.get_mut("evalue") { cap(v); }
    if let Some(v) = out.get_mut("data").and_then(|d| d.get_mut("text/plain")) { cap(v); }
    for v in out.get_mut("traceback").and_then(Value::as_array_mut).into_iter().flatten() { cap(v); }
    out
}

fn append_stream(text: &mut String, chunk: &str, max_bytes: Option<usize>) {
    let Some(max) = max_bytes else { text.push_str(chunk); return; };
    if text.len() > max { if text.len() > max.saturating_add(CUT_MARK.len()) || !text.ends_with(CUT_MARK) { keep_start(text, max); } return; }
    let room = max - text.len();
    if chunk.len() <= room { text.push_str(chunk); } else {
        text.push_str(&chunk[..chunk.floor_char_boundary(room)]);
        text.push_str(CUT_MARK);
    }
}

/// Apply one `iopub` message to `outs` in place, handling `clear_output(wait)`, `update_display_data` by `metadata.did`, adjacent same-name stream merging, and optional per-output `max_bytes` truncation. Returns the updated `clear_pending` state.
pub fn apply_out_msg(outs: &mut Vec<Value>, msg_type: &str, content: &Value, clear_pending: bool, max_bytes: Option<usize>) -> bool {
    if msg_type == "clear_output" {
        if content["wait"].as_bool().unwrap_or(false) { return true; }
        outs.clear();
        return false;
    }
    let Some(mut out) = msg2out(msg_type, content) else { return clear_pending };
    if clear_pending { outs.clear(); }
    if msg_type == "stream" && let Some(last) = outs.last_mut() && last["output_type"] == "stream" && last["name"] == out["name"] {
        if !last["text"].is_string() { last["text"] = text_str(&last["text"]).into(); }
        if let Value::String(text) = &mut last["text"] { append_stream(text, out["text"].as_str().unwrap_or_default(), max_bytes); }
        return false;
    }
    if let Some(max) = max_bytes { out = cut_out(out, max); }
    if msg_type == "update_display_data" && let Some(did) = content["transient"]["display_id"].as_str().filter(|s| !s.is_empty()) {
        let mut updated = false;
        for o in outs.iter_mut().filter(|o| o["metadata"]["did"] == did) {
            o["data"] = out["data"].clone();
            o["metadata"] = out["metadata"].clone();
            updated = true;
        }
        if updated { return false; }
    }
    outs.push(out);
    false
}

/// Rendered kernel outputs for model or tool consumption.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    /// Combined text outputs, tagged when multiple or non-plain/Markdown, capped to the last `TEXT_MAX` bytes.
    pub text: String,
    /// Raster `(mime, base64)` payloads extracted from display and result outputs.
    pub images: Vec<(&'static str, String)>,
    /// Whether any output carried `metadata.full == true`.
    pub full: bool,
    /// Whether `text` came from a single `text/markdown` output.
    pub md: bool,
}

/// Rendering mode controlling Python string `repr` unwrapping, traceback capping, and `𝍁` full-output markers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderMode { Mcp, Code, Call }

/// Iterate stored `nbformat` outputs as `(output_type, output)` pairs for `render` and `render_with`.
pub fn stored(outs: &[Value]) -> impl Iterator<Item = (&str, &Value)> { outs.iter().map(|o| (o["output_type"].as_str().unwrap_or_default(), o)) }

fn tag_output(tag: &str, mime: Option<&str>, body: &str) -> String {
    let attr = mime.filter(|&m| m != "text/plain").map(|m| format!(" mime=\"{m}\"")).unwrap_or_default();
    format!("<{tag}{attr}>\n{}\n</{tag}>", body.trim_end_matches('\n'))
}

/// Render outputs chronologically as text and extracted raster images.
pub fn render<'a>(outs: impl Iterator<Item = (&'a str, &'a Value)>, mode: RenderMode) -> Rendered { render_with(outs, mode, true) }

fn render_rich_text(typ: &str, data: &Map<String, Value>, mode: RenderMode, marked: bool) -> Option<(&'static str, String)> {
    let (mime, value) = first_mime(data, &TEXT_MIMES)?;
    let mut s = text_str(value);
    if mode != RenderMode::Call && typ == "execute_result" && mime == "text/plain" && data.len() == 1 && let Some(shown) = py_str(&s) { s = shown; }
    s = strip_ansi(&s);
    if marked && mode == RenderMode::Mcp && !s.is_empty() { s = format!("𝍁{s}𝍁"); }
    Some((mime, s))
}

/// Render outputs chronologically, optionally skipping image extraction when `with_images` is `false`.
pub fn render_with<'a>(outs: impl Iterator<Item = (&'a str, &'a Value)>, mode: RenderMode, with_images: bool) -> Rendered {
    let mcp = mode == RenderMode::Mcp;
    let mut texts: Vec<(&str, Option<&str>, bool, String)> = vec![];
    let (mut images, mut full) = (vec![], false);
    for (typ, o) in outs {
        match typ {
            "stream" => {
                let (tag, text) = (o["name"].as_str().unwrap_or("stdout"), text_str(&o["text"]));
                if let Some((last, None, true, body)) = texts.last_mut() && *last == tag { body.push_str(&text) } else { texts.push((tag, None, true, text)) }
            }
            "error" => texts.push((typ, None, false, error_text(o, mcp))),
            "display_data" | "execute_result" => {
                let Some(data) = o["data"].as_object() else { continue };
                let marked = o["metadata"]["full"] == true;
                full |= marked;
                if let Some((mime, s)) = render_rich_text(typ, data, mode, marked) { texts.push((typ, Some(mime), false, s)); }
                if with_images && let Some(img) = image_payload(o) { images.push(img) }
            }
            _ => {}
        }
    }
    for (_, _, is_stream, body) in &mut texts { if *is_stream { *body = strip_ansi(&clean_cli(body)) } }
    texts.retain(|(_, _, _, body)| !body.is_empty());
    let md = matches!(texts[..], [(_, Some("text/markdown"), _, _)]);
    let text = if let [(_, None | Some("text/plain" | "text/markdown"), _, body)] = &mut texts[..] { mem::take(body) }
    else { texts.iter().map(|(tag, mime, _, body)| tag_output(tag, *mime, body)).collect::<Vec<_>>().join("\n") };
    let clipped = text.len() > TEXT_MAX;
    let mut text = keep_ends(text, 0, TEXT_MAX);
    // A cut inside a marked result leaves only the closing marker in the retained tail.
    if clipped && mcp && full && text.matches('𝍁').count() % 2 == 1 { text.insert(0, '𝍁'); }
    Rendered { text, images, full, md }
}

fn collect_outs<'a>(outputs: &'a [Value], html1st: bool, imgs: bool, cap_tb: bool) -> Vec<(&'a str, &'static str, String)> {
    let (mut res, mut last) = (vec![], vec![]);
    let mut streams = ["stdout", "stderr", "markdown"].map(|n| (n, String::new()));
    let mut mimes = [TEXT_MIMES[0], TEXT_MIMES[1], TEXT_MIMES[2], TEXT_MIMES[3]];
    if html1st { mimes.swap(0, 1); }
    let extract = |out: &'a Value| -> (&'a str, &'static str, String) {
        match out["output_type"].as_str().unwrap_or("") {
            "stream" => (out["name"].as_str().unwrap_or("stream"), "text/plain", text_str(&out["text"])),
            "error" => ("error", "text/plain", error_text(out, cap_tb)),
            typ @ ("execute_result" | "display_data") => {
                let (m, s) = out["data"].as_object().and_then(|d| {
                    first_mime(d, &mimes).or_else(|| imgs.then(|| first_mime(d, &IMG_MIMES).or_else(|| first_mime(d, &["image/svg+xml"]))).flatten())
                        .or_else(|| first_mime(d, &["text/plain"]))
                }).map(|(m, v)| (m, text_str(v))).unwrap_or(("text/plain", String::new()));
                (typ, m, s)
            }
            typ => (typ, "text/plain", format!("Error: Failed to parse unknown output - {out}")),
        }
    };
    for out in outputs {
        let typ = out["output_type"].as_str().unwrap_or("");
        if typ == "stream" && let Some((_, t)) = streams.iter_mut().find(|(n, _)| out["name"] == *n) {
            t.push_str(&text_str(&out["text"]));
        } else if matches!(typ, "error" | "execute_result") { last.push(extract(out)); }
        else { res.push(extract(out)); }
    }
    res.extend(streams.into_iter().filter(|(_, t)| !t.is_empty()).map(|(n, t)| match n {
        "markdown" => ("display_data", "text/markdown", t), _ => (n, "text/plain", clean_cli(&t))
    }));
    res.extend(last);
    res
}

/// Concise ANSI-stripped text for stored outputs, merging streams globally and wrapping multiple outputs in tags.
pub fn render_text(outputs: &[Value], html1st: bool, cap_tb: bool) -> String {
    let mut items: Vec<_> = collect_outs(outputs, html1st, false, cap_tb).into_iter()
        .map(|(tag, mime, raw)| (tag, matches!(tag, "execute_result" | "display_data").then_some(mime), strip_ansi(&raw))).filter(|(_, _, d)| !d.is_empty())
        .collect();
    if items.len() <= 1 { return items.pop().map_or_else(String::new, |(_, _, d)| d); }
    items.iter().map(|(tag, mime, d)| tag_output(tag, *mime, d)).collect::<Vec<_>>().join("\n")
}

/// Render stored outputs as Markdown: plain text in `output` fences, HTML and SVG in `{=html}`, Markdown inlined, and raster images as data URIs.
pub fn render_md(outputs: &[Value], html1st: bool) -> String {
    let (mut parts, mut buf) = (Vec::new(), String::new());
    let flush = |buf: &mut String, parts: &mut Vec<String>| {
        let t = buf.trim_end();
        if !t.is_empty() { parts.push(fenced(t, "output", '`')); }
        buf.clear();
    };
    for (_, mime, d) in collect_outs(outputs, html1st, true, false) {
        if d.is_empty() { continue; }
        if mime == "text/plain" {
            let s = strip_ansi(&d);
            buf.push_str(&s);
            if !s.ends_with('\n') { buf.push('\n'); }
            continue;
        }
        let block = match mime {
            "text/html" | "image/svg+xml" => fenced(d.trim(), "{=html}", '`'),
            "application/javascript" => fenced(&format!("<script>{d}</script>"), "{=html}", '`'), "text/markdown" | "text/latex" => d.trim().to_owned(),
            m if IMG_MIMES.contains(&m) => match strip_ws(d) { b if !b.is_empty() => format!("![](data:{m};base64,{b})"), _ => continue }, _ => continue
        };
        flush(&mut buf, &mut parts);
        parts.push(block);
    }
    flush(&mut buf, &mut parts);
    parts.join("\n\n")
}

/// Plain-text rendering of stored outputs for AI context, matching `aidialog.dialog.render_outputs_ai`.
pub fn render_outputs_ai(outputs: &[Value], dollars: bool) -> String {
    collect_outs(outputs, false, false, false).into_iter().map(|(_, mime, d)| match mime {
        "text/plain" => strip_ansi(&d), "text/html" | "text/markdown" => d, "text/latex" => normalize_text_latex(&d, dollars),
        "application/javascript" => format!("<script>{d}</script>"), _ => String::new()
    }).collect::<Vec<_>>().join("\n")
}
