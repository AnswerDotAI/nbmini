# nbmini

Minimal Jupyter notebook (`nbformat`) I/O, `#|` directives, Markdown section hierarchy, output accumulation and rendering, and WebSocket binary framing in pure Rust.

`nbmini` depends only on `serde` and `serde_json` and compiles for `wasm32-unknown-unknown`. It leaves `serde_json` features (`preserve_order`, `arbitrary_precision`) to downstream crates.

Includes Answer.AI / Solveit notebook conventions (`solveit_ai`, `nbdev`, `𝍁` full-output markers, and `"markdown"` streams).

## Usage

```toml
[dependencies]
nbmini = "0.1"
```

```rust
use nbmini::{empty_notebook, nb_to_bytes, parse_notebook};
use nbmini::output::{apply_out_msg, render_text};
use serde_json::json;

let mut nb = empty_notebook();
let mut outs = Vec::new();
apply_out_msg(&mut outs, "stream", &json!({"name": "stdout", "text": "hello\n"}), false, None);
assert_eq!(render_text(&outs, false, false), "hello\n");
nb["cells"] = json!([{"id": "c1", "cell_type": "code", "source": "print('hello')", "metadata": {}, "outputs": outs, "execution_count": 1}]);
let parsed = parse_notebook(&nb_to_bytes(&nb)).unwrap();
assert_eq!(parsed.cells[0].id, "c1");
```

## Modules

- `nb` (re-exported at crate root): multiline text (`text_str`, `try_text_str`, `set_source`), canonical 1-space sorted JSON (`nb_to_bytes`), cell normalization (`normalize_cell_text`, `conform_cell`), JSON truthiness (`is_truthy`), ID repair (`repair_ids`), cell lookup (`cell_pos`, `cells_by_id`), 3-way merge (`merge_notebooks`), Markdown section hierarchy (`heading_line`, `heading_level`, `cell_heading_level`, `section_range`, `ancestor_indices`), and image-skipping read-only parsing (`parse_notebook`, `ParsedNb`, `ParsedCell`).
- `directives`: `#|` directive parsing (`parse_directive`, `strip_directives`), metadata tag formatting (`dir_tag`), and export checks (`meta_exported`, `is_exported`, `nbdev_exported`).
- `output`: live `iopub` accumulation (`apply_out_msg`), chronological model/MCP rendering (`render`, `render_with`, `stored`, `Rendered`, `RenderMode`, `TEXT_MIMES`, `IMG_MIMES`, `TEXT_MAX`), document rendering (`render_text`, `render_md`), and output primitives (`first_mime`, `strip_ansi`, `image_payload`, `keep_ends`, `normalize_text_latex`, `fenced`).
- `ws` (re-exported at crate root): Jupyter v1 WebSocket binary frame encoding and decoding (`encode_ws_frame`, `decode_ws_frame`).

## Development

```bash
cargo test
cargo check --target wasm32-unknown-unknown
```

## Release

```bash
cargo test
ship-release
```

`ship-release` pushes a `v<version>` tag, which starts the release workflow in GitHub Actions, then bumps the version. The workflow publishes the crate to crates.io and creates the GitHub release. For the first release, publish manually with a token (`cargo publish`), then add this repo's `ci.yml` as a trusted publisher in the crate's crates.io settings. Later tags publish through CI without a token.
