# Vendored `fontique` 0.14.0

This is the `fontique` crate as published on crates.io (version 0.14.0, from
<https://github.com/linebender/parley>), with one change. The workspace patches crates.io to
use this copy (`[patch.crates-io]` in the root `Cargo.toml`), so Parley finds fonts with it.

## The change

Parley 0.14 asks for the fallback fonts of each text segment by script and language
(`FontSelector::begin_segment`). Fontique keeps the answers only for the pairs in its table
(`FallbackKey::is_tracked`); for any other pair, such as Latin text in a `lang="en"`
document, `Collection::fallback_families` asked the system again on every call: a fontconfig
match behind the mutex that every clone of the collection shares. A first layout of a
Wikipedia article took 280 ms instead of 55 ms, most of it waiting for that lock, and
shaping on several threads gained nothing.

An untracked key carries no locale, so the system's answer for it is the one for the script
alone. `fallback_families` in `src/collection/mod.rs` now looks that key up instead, which
is cached. Nothing else differs from the published crate.

Drop this copy once an upstream release has the fix.
