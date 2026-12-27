//! Minimal Jupyter notebook (`nbformat`) I/O, `#|` directives, Markdown section hierarchy, output accumulation and rendering, and WebSocket binary framing in pure Rust.

pub mod directives;
pub mod nb;
pub mod output;
pub mod ws;

pub use nb::*;
pub use ws::{decode_ws_frame, encode_ws_frame};
