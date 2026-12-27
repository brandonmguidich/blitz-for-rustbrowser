# Vendored `selectors` 0.44.0

This is the `selectors` crate as published on crates.io (version 0.44.0, from
<https://github.com/servo/stylo>), with one change. The workspace patches crates.io to use
this copy (`[patch.crates-io]` in the root `Cargo.toml`), so Stylo matches selectors with it.

## The change

`:host(:host)` matched a shadow host. Inside the argument of `:host()` the host is an
ordinary element, and `:host` only ever matches a featureless host, so the inner `:host`
must not match (`css/css-shadow/host-in-host-selector.html` in web-platform-tests).

`matches_host` in `matching.rs` now records that it is matching the argument of `:host()`
(`MatchingContext::in_host_argument`, `context.rs`) and a nested `:host` or `:host()`
fails while that is set. Nothing else differs from the published crate.

Drop this copy once an upstream release has the fix.
