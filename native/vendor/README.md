# Vendored crates

Copies of crates from crates.io, patched so the app builds on stable Rust 1.99.
Drop them, and the `[patch.crates-io]` section of `../Cargo.toml`, once the
toolchain has these APIs.

| Crate | Version | What changed |
| --- | --- | --- |
| `gpui-macros` | 0.3.0 | `src/derive_inspector_reflection.rs`: `str::trim_prefix` became `strip_prefix(..).unwrap_or(..)`. |
| `gpui` | 0.3.0 | `src/app.rs`: `std::mem::DropGuard` became a local type of the same name, at the end of the file. `test_fonts/` and `docs/` are left out. `src/window.rs`, `prepaint_tooltip`: a tooltip goes above the pointer, not on it. This one is ours to keep: a newer gpui needs it again. |
