use nbmini::directives::{dir_tag, is_exported, meta_exported, nbdev_exported, parse_directive, strip_directives};
use nbmini::output::{
    RenderMode, TEXT_MAX, apply_out_msg, fenced, image_payload, keep_ends, normalize_text_latex, render, render_md, render_text, render_with, stored, strip_ansi
};
use nbmini::{
    ancestor_indices, cell_pos, cells_by_id, conform_cell, decode_ws_frame, empty_notebook, encode_ws_frame, heading_level, heading_line, is_truthy,
    merge_notebooks, nb_lang, nb_to_bytes, normalize_cell_text, parse_notebook, repair_ids, section_range, set_source, text_str, try_text_str,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[test]
fn notebook_text_normalization_serialization_and_ids() {
    assert_eq!(text_str(&json!(["a\n", "b"])), "a\nb");
    assert_eq!(try_text_str(&json!(["a", "b"])), Ok("ab".into()));
    assert!(try_text_str(&json!(["a", 1])).is_err());
    assert!(try_text_str(&json!(42)).is_err());

    let mut arr_cell = json!({"source": ["old\n"]});
    set_source(&mut arr_cell, "x\ny".into());
    assert_eq!(arr_cell["source"], json!(["x\n", "y"]));
    let mut str_cell = json!({"source": "old"});
    set_source(&mut str_cell, "x\ny".into());
    assert_eq!(str_cell["source"], json!("x\ny"));

    let mut code = json!({
        "cell_type": "code", "source": ["a\n", "b"], "metadata": null, "attachments": {"img.png": {"image/png": ["AA", "BB"], "application/json": ["keep"]}},
        "outputs": [
            {"output_type": "stream", "name": "stdout", "text": ["hi ", "there"]}, {"output_type": "display_data", "data": {
                "application/javascript": ["x=", "1"], "application/json": ["a", "b"], "application/vnd.tool+json": ["c"]
            }}, {"output_type": "error", "traceback": ["line1", "line2"]}
        ]
    });
    normalize_cell_text(&mut code);
    assert_eq!(code["source"], "a\nb");
    assert_eq!(code["attachments"]["img.png"]["image/png"], "AABB");
    assert_eq!(code["attachments"]["img.png"]["application/json"], json!(["keep"]));
    assert_eq!(code["outputs"][0]["text"], "hi there");
    assert_eq!(code["outputs"][1]["data"]["application/javascript"], "x=1");
    assert_eq!(code["outputs"][1]["data"]["application/json"], json!(["a", "b"]));
    assert_eq!(code["outputs"][1]["data"]["application/vnd.tool+json"], json!(["c"]));
    assert_eq!(code["outputs"][2]["traceback"], json!(["line1", "line2"]));

    conform_cell(&mut code);
    assert!(code["metadata"].is_object() && code["outputs"].is_array() && code.get("execution_count") == Some(&Value::Null));

    let mut md = json!({"cell_type": "markdown", "source": ["# hi"], "outputs": [], "execution_count": 3, "attachments": {}});
    conform_cell(&mut md);
    assert_eq!(md["source"], "# hi");
    assert!(md.get("outputs").is_none() && md.get("execution_count").is_none() && md.get("attachments").is_none());

    let mut nb = empty_notebook();
    nb["metadata"] = json!({"z": 1, "language_info": {"name": "rust"}, "a": 2});
    assert_eq!(nb_lang(&nb), Some("rust"));
    nb["metadata"]["kernelspec"] = json!({"language": "python"});
    assert_eq!(nb_lang(&nb), Some("python"));
    nb["cells"] = json!([{"id": ""}, {"id": "c1"}, {"id": "a"}, {"id": "a"}, {"cell_type": "code"}]);
    let mut seq = 0usize;
    assert!(repair_ids(&mut nb, || {
        seq += 1;
        format!("c{seq}")
    }));
    assert!(!repair_ids(&mut nb, || panic!("should not be called when unique")));
    let ids: Vec<&str> = nb["cells"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(ids, vec!["c2", "c1", "a", "c3", "c4"]);

    for v in [json!(null), json!(false), json!(0), json!(0.0), json!(""), json!([]), json!({})] { assert!(!is_truthy(&v)); }
    for v in [json!(true), json!(1), json!("x"), json!([0]), json!({"a": 0})] { assert!(is_truthy(&v)); }

    let bytes = nb_to_bytes(&json!({"b": [{"d": 1, "c": 2}, {}], "a": []}));
    assert_eq!(std::str::from_utf8(&bytes).unwrap(), "{\n \"a\": [],\n \"b\": [\n  {\n   \"c\": 2,\n   \"d\": 1\n  },\n  {}\n ]\n}\n");
}

#[test]
fn parse_notebook_and_section_hierarchy() {
    let raw = br#"{
        "metadata": {"language_info": {"name": "ruby"}, "attachments": {"big": {"image/png": "AAAA"}}},
        "cells": [
            {"cell_type": "code", "metadata": {"solveit_ai": 1, "nbdev": {"export": true, "ignored": [1]}},
             "source": ["%%prompt\n", "ask"],
             "outputs": [
                {"output_type": "display_data", "data": {"image/png": "HUGE_IGNORED"}},
                {"output_type": "display_data", "data": {"text/markdown": []}},
                {"output_type": "execute_result", "data": {"text/markdown": ["reply ", "md"]}}
             ]},
            {"id": "h1", "cell_type": "markdown", "source": "\n#| hide\n## Intro\nbody"}
        ]
    }"#;
    let parsed = parse_notebook(raw).unwrap();
    assert_eq!(parsed.language.as_deref(), Some("ruby"));
    assert_eq!(parsed.cells[0].id, "0");
    assert!(parsed.cells[0].solveit_ai);
    assert_eq!(parsed.cells[0].nbdev.get("export").map(String::as_str), Some("true"));
    assert!(!parsed.cells[0].nbdev.contains_key("ignored"));
    assert_eq!(parsed.cells[0].md_output.as_deref(), Some("reply md"));
    assert_eq!(parsed.cells[1].id, "h1");

    assert_eq!(heading_line("\n#| hide\n## Intro\nbody"), Some((2, "## Intro")));
    assert_eq!(heading_line("  #| indented\n# Title"), None);
    assert_eq!(heading_line("## !punct"), None);
    assert_eq!(heading_line("####### seven"), None);
    assert_eq!(heading_level("# _ok"), 1);

    let md = |id, s: Value| json!({"id": id, "cell_type": "markdown", "source": s});
    let cells = [
        md("h1", "# Top".into()), json!({"id": "c1", "cell_type": "code", "source": "# Not markdown"}), md("h2", json!(["\n#| hide\n", "## Sub\nbody"])),
        json!({"id": "p1", "cell_type": "markdown", "source": "# Prompt", "metadata": {"solveit_ai": true}}), md("h3", "### Leaf".into()),
        md("h4", "## Sibling".into()), md("h5", "# Next".into()),
    ];
    assert_eq!((cell_pos(&cells, "h2"), cell_pos(&cells, ""), cell_pos(&cells, "missing")), (Some(2), None, None));
    assert_eq!((section_range(&cells, 0), section_range(&cells, 2), section_range(&cells, 1), section_range(&cells, 9)), (0..6, 2..5, 1..2, 0..0));
    assert_eq!(
        (ancestor_indices(&cells, 4), ancestor_indices(&cells, 3), ancestor_indices(&cells, 6), ancestor_indices(&cells, 9)),
        (vec![0, 2], vec![0, 2], Vec::new(), Vec::new())
    );
}

#[test]
fn directives_and_export_detection() {
    assert_eq!(parse_directive("  # | default_exp: core "), Some(("default_exp", "core")));
    assert_eq!((parse_directive("#|"), parse_directive("#| : x"), parse_directive("# comment")), (None, None, None));

    let src = "\n%%bash\n#|\n#| export utils\n#| exporti\necho hi\n#| hide\n";
    let (body, dirs) = strip_directives(src);
    assert_eq!(body, "%%bash\necho hi\n#| hide\n");
    assert_eq!((dirs["export"].as_str(), dirs["exporti"].as_str()), (Some("utils"), Some("true")));

    assert!(meta_exported(&json!({"metadata": {"nbdev": {"exports": ""}}})));
    assert!(meta_exported(&json!({"metadata": {"nbdev": {"export": 1}}})));
    for off in [json!("false"), json!("0"), json!(false), json!(0)] {
        let cell = json!({"metadata": {"nbdev": {"export": off}}});
        assert!(!meta_exported(&cell) && !is_exported(&cell));
    }
    assert!(is_exported(&json!({"source": "%%prompt\n#| export\nhi"})));
    assert!(!is_exported(&json!({"source": "#| export false\nx = 1"})));
    assert!(!is_exported(&json!({"source": "x = 1\n#| export"})));

    let map_exports = BTreeMap::from([("exports".into(), "true".into())]);
    let map_false = BTreeMap::from([("export".into(), "0".into())]);
    assert!(nbdev_exported(&map_exports, "x = 1", false));
    assert!(!nbdev_exported(&map_false, "x = 1", false));
    assert!(!nbdev_exported(&BTreeMap::new(), "%%time\n#| exporti\nx = 1", false));
    assert!(nbdev_exported(&BTreeMap::new(), "%%time\n#| exporti\nx = 1", true));
    assert!(nbdev_exported(&BTreeMap::new(), "%%time\n#| export\nx = 1", false));

    assert_eq!((dir_tag(&json!({})), dir_tag(&json!({"metadata": {"nbdev": {"ignored": [1]}}}))), (String::new(), String::new()));
    assert_eq!(
        dir_tag(&json!({"metadata": {"nbdev": {"export": "utils", "eval": false, "hide": true, "bare": "", "flag": "true", "n": 2, "skip": null}}})),
        "[bare eval=false export=utils flag hide n=2]"
    );
}

#[test]
fn cell_indexing_and_three_way_merge() {
    let mk = |cells: &[(&str, &str)], x: i64, y: i64| {
        let cells: Vec<_> = cells.iter().map(|(id, s)| json!({"id": id, "source": s})).collect();
        json!({"cells": cells, "metadata": {"k": {"x": x, "y": y}}, "nbformat": 4})
    };
    let (base, ours, theirs) = (mk(&[("a", "1"), ("b", "2")], 1, 2), mk(&[("a", "1a"), ("b", "2")], 10, 2), mk(&[("b", "2b"), ("a", "1"), ("c", "3")], 1, 20));
    let (ids, by_id) = cells_by_id(&base).unwrap();
    assert_eq!((ids, by_id["b"]["source"].as_str()), (vec!["a", "b"], Some("2")));
    for bad in [json!({"cells": [{"id": "a"}, {"id": "a"}]}), json!({"cells": [{}]}), json!({"cells": [{"id": ""}]})] { assert!(cells_by_id(&bad).is_none()); }
    assert_eq!(merge_notebooks(&base, &ours, &theirs).unwrap(), mk(&[("b", "2b"), ("a", "1a"), ("c", "3")], 10, 20));
    for (o, t) in [
        (&ours, &mk(&[("a", "1b"), ("b", "2")], 1, 2)), (&ours, &mk(&[("a", "1"), ("b", "2")], 99, 2)), (&mk(&[("b", "2"), ("a", "1")], 1, 2), &theirs),
        (&ours, &mk(&[("b", "2")], 1, 2)),
    ] { assert!(merge_notebooks(&base, o, t).is_none()); }
}

#[test]
fn output_accumulation_primitives_and_rendering() {
    let fold = |msgs: &[(&str, Value)], max: Option<usize>| -> Vec<Value> {
        let (mut outs, mut pending) = (Vec::new(), false);
        for (mt, c) in msgs { pending = apply_out_msg(&mut outs, mt, c, pending, max); }
        outs
    };

    let mut outs = Vec::new();
    let mut pending = false;
    for (mt, c) in [
        ("stream", json!({"name": "stdout", "text": "hello "})), ("stream", json!({"name": "stdout", "text": "world"})),
        ("execute_result", json!({"data": {"text/plain": "v1"}, "execution_count": 7, "transient": {"display_id": "d1"}})),
        ("display_data", json!({"data": {"text/plain": "v1b"}, "transient": {"display_id": "d1"}})),
        ("update_display_data", json!({"data": {"text/plain": "v2"}, "transient": {"display_id": "d1"}})),
        ("update_display_data", json!({"data": {"text/plain": "new"}, "transient": {"display_id": "d2"}})), ("clear_output", json!({"wait": true})),
        ("status", json!({"execution_state": "busy"})),
    ] { pending = apply_out_msg(&mut outs, mt, &c, pending, None); }
    assert!(pending && outs.len() == 4);
    assert_eq!(outs[0]["text"], "hello world");
    assert_eq!(
        (outs[1]["output_type"].as_str(), outs[1]["execution_count"].as_u64(), outs[1]["data"]["text/plain"].as_str()),
        (Some("execute_result"), Some(7), Some("v2"))
    );
    assert_eq!((outs[2]["output_type"].as_str(), outs[2]["data"]["text/plain"].as_str()), (Some("display_data"), Some("v2")));
    assert_eq!((outs[3]["output_type"].as_str(), outs[3]["data"]["text/plain"].as_str()), (Some("display_data"), Some("new")));
    pending = apply_out_msg(&mut outs, "stream", &json!({"name": "stdout", "text": "fresh"}), pending, None);
    assert!(!pending && outs.len() == 1 && outs[0]["text"] == "fresh");
    assert!(!apply_out_msg(&mut outs, "clear_output", &json!({"wait": false}), false, None) && outs.is_empty());

    let capped = fold(&[
        ("stream", json!({"name": "stdout", "text": "abcdef"})), ("stream", json!({"name": "stdout", "text": "ghijkl"})),
        ("stream", json!({"name": "stdout", "text": "dropped"})), ("execute_result", json!({"data": {"text/plain": "123456789"}})),
        ("execute_result", json!({"data": {"text/plain": "0123456789"}})),
    ], Some(9));
    assert_eq!(capped[0]["text"], "abcdefghi\n[output truncated]");
    assert_eq!(capped[1]["data"]["text/plain"], "123456789");
    assert_eq!(capped[2]["data"]["text/plain"], "0123\n[1 bytes of output removed]\n56789");
    let mut pre = vec![json!({"output_type": "stream", "name": "stdout", "text": "0123456789ab"})];
    apply_out_msg(&mut pre, "stream", &json!({"name": "stdout", "text": "cd"}), false, Some(8));
    assert_eq!(pre[0]["text"], "01234567\n[output truncated]");

    assert_eq!(strip_ansi("\x1b[31mred\x1b[0m\x1b]0;title\x07!"), "red!");
    let stream = |s: &str| render_with(stored(&[json!({"output_type": "stream", "name": "stdout", "text": s})]), RenderMode::Code, false).text;
    assert_eq!(stream("a\x1b[?1049halt\x1b[?1049lxy\rz\x08w\r\n"), "w\n");
    assert_eq!(stream("a\x1b[?1049halt1\x1b[?1049lb\x1b[?1049halt2"), "");
    assert_eq!(stream("abc\x08"), "abc");
    assert_eq!(stream("abc\x08\x08"), "ab");
    let res = |s: &str| render_with(stored(&[json!({"output_type": "execute_result", "data": {"text/plain": s}})]), RenderMode::Code, false).text;
    assert_eq!(res(r"'\x41\u00e9\U0001f600'"), "Aé😀");
    for bad in ["'a' + 'b'", r"'\q'", r"'\ud800'"] { assert_eq!(res(bad), bad); }
    assert_eq!(keep_ends("€ab€cd€".into(), 4, 5), "€a\n[4 bytes of output removed]\ncd€");
    assert_eq!(image_payload(&json!({"data": {"image/png": "AA\n BB"}})), Some(("image/png", "AABB".into())));
    assert_eq!(normalize_text_latex(r"\begin{align*}x\end{align*}", true), r"$$\begin{align*}x\end{align*}$$");
    assert_eq!(normalize_text_latex("$x$", false), r"\(x\)");
    assert_eq!(fenced("```code```", "md", '`'), "````md\n```code```\n````");

    let err_raw = [
        json!({"output_type": "error", "ename": "\x1b[31mE\x1b[0m", "evalue": "a\rb\x08\x1b[?1049hc", "traceback": []}),
        json!({"output_type": "stream", "name": "error", "text": "s"}), json!({"output_type": "error", "ename": "", "evalue": "", "traceback": []}),
    ];
    assert_eq!(render_with(stored(&err_raw), RenderMode::Code, false).text, "<error>\nE: a\rb\x08c\n</error>\n<error>\ns\n</error>");

    let (long_code, long_carets, long_file, long_exc) =
        ("x".repeat(200), format!("  {}^", "~".repeat(190)), format!("  File \"{}\"", "a".repeat(200)), format!("Err: {}", "z".repeat(200)));
    let tb =
        [json!({"output_type": "error", "ename": "Err", "evalue": "", "traceback": [format!("{long_file}\n{long_code}\n{long_carets}"), long_exc.clone()]})];
    let tb_text = render_with(stored(&tb), RenderMode::Mcp, false).text;
    let tb_lines: Vec<&str> = tb_text.lines().collect();
    assert_eq!(tb_lines.len(), 3);
    assert_eq!((tb_lines[0], tb_lines[1].chars().count(), tb_lines[2]), (long_file.as_str(), 181, long_exc.as_str()));
    assert!(tb_lines[1].ends_with('…'));

    let mixed = [
        json!({"output_type": "execute_result", "data": {"text/plain": "'hi'"}, "metadata": {"full": true}}),
        json!({"output_type": "display_data", "data": {"image/png": "AA\nAA", "text/markdown": "**ok**"}}),
    ];
    let r_mcp = render(stored(&mixed), RenderMode::Mcp);
    assert!(r_mcp.full && !r_mcp.md && r_mcp.images == vec![("image/png", "AAAA".into())]);
    assert!(r_mcp.text.contains("𝍁hi𝍁") && r_mcp.text.contains("<display_data mime=\"text/markdown\">"));
    assert_eq!(render_with(stored(&mixed[..1]), RenderMode::Call, false).text, "'hi'");
    assert_eq!(render_with(stored(&mixed[..1]), RenderMode::Code, false).text, "hi");

    let big = [json!({"output_type": "execute_result", "data": {"text/plain": "x".repeat(TEXT_MAX + 100)}, "metadata": {"full": true}})];
    let clipped = render(stored(&big), RenderMode::Mcp);
    assert!(clipped.text.starts_with('𝍁') && clipped.text.ends_with('𝍁') && clipped.text.matches('𝍁').count() == 2);

    let doc_outs = [
        json!({"output_type": "stream", "name": "stdout", "text": "one\n"}),
        json!({"output_type": "execute_result", "data": {"text/latex": "$a$", "text/plain": "a"}}),
        json!({"output_type": "stream", "name": "stdout", "text": "two\n"}), json!({"output_type": "display_data", "data": {"image/png": "AA BB"}}),
    ];
    assert_eq!(render_text(&doc_outs, false, false), "<stdout>\none\ntwo\n</stdout>\n<execute_result mime=\"text/latex\">\n$a$\n</execute_result>");
    assert_eq!(render_md(&doc_outs, false), "![](data:image/png;base64,AABB)\n\n```output\none\ntwo\n```\n\n$a$");
}

#[test]
fn websocket_binary_frame_roundtrip_and_validation() {
    let body = br#"{"header":{"msg_type":"comm_msg"}}"#;
    let empty_frame = encode_ws_frame(body, &[]);
    let (b, bufs) = decode_ws_frame(&empty_frame).unwrap();
    assert_eq!((&empty_frame[b], bufs.len()), (body.as_slice(), 0));

    let multi = encode_ws_frame(body, &[b"abc", b"", b"xy"]);
    let (b, bufs) = decode_ws_frame(&multi).unwrap();
    assert_eq!(&multi[b], body.as_slice());
    let parts: Vec<&[u8]> = bufs.into_iter().map(|r| &multi[r]).collect();
    assert_eq!(parts, vec![b"abc".as_slice(), b"".as_slice(), b"xy".as_slice()]);

    // Valid padding between header and first part.
    let padded = [0, 0, 0, 1, 0, 0, 0, 10, 0, 0, b'{', b'}'];
    let (b, bufs) = decode_ws_frame(&padded).unwrap();
    assert_eq!((&padded[b], bufs.len()), (b"{}".as_slice(), 0));

    // Malformed frames: too short, zero parts, header overflow, truncated, overlapping header, non-monotonic, past EOF.
    for bad in [
        &b""[..], &[0, 0, 0][..], &[0, 0, 0, 0][..], &[0xff, 0xff, 0xff, 0xff][..], &[0, 0, 0, 2, 0, 0, 0, 12][..], &[0, 0, 0, 1, 0, 0, 0, 4, b'{', b'}'][..],
        &[0, 0, 0, 2, 0, 0, 0, 14, 0, 0, 0, 12, b'a', b'b'][..], &[0, 0, 0, 1, 0, 0, 0, 99, b'a'][..],
    ] { assert!(decode_ws_frame(bad).is_err(), "expected error for {bad:?}"); }
}
