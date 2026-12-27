# nbmini

Minimal Jupyter notebook (nbformat) I/O, output rendering, and directive utilities in pure Rust

## Development

```bash
cargo test
```

## Release

```bash
cargo test
ship-release
```

`ship-release` pushes a `v<version>` tag, which starts the release workflow in GitHub Actions, then bumps the version. The workflow publishes the crate to crates.io and creates the GitHub release. For the first release, publish manually with a token (`cargo publish`), then add this repo's `ci.yml` as a trusted publisher in the crate's crates.io settings. Later tags publish through CI without a token.
