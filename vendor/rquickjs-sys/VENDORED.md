# Vendored `rquickjs-sys` 0.14.0

This is the `rquickjs-sys` crate as published on crates.io (version 0.14.0, from
<https://github.com/DelSkayn/rquickjs>, bundling quickjs-ng 0.16.2), with one change to
`quickjs/quickjs.c`. rustbrowser patches crates.io to use this copy (`[patch.crates-io]` in
its root `Cargo.toml`). `quickjs/tests` and `quickjs/docs` are left out: the build doesn't
use them.

## The change

QuickJS keeps the source text of every function it compiles, for
`Function.prototype.toString`, as a copy of its own per function. The text of a nested
function is also part of each function around it, so a script is held several times over:
on a news front page with 59,000 functions, 30 MB of an 87 MB heap was these copies.

Now a script's text is copied once (`JSSourceBuf`, reference counted) when the first
function in it is compiled, and each function's `source` points into that copy
(`js_set_function_source`). `toString` returns the same text as before. A function whose
text comes from somewhere else (a default class constructor, bytecode read back from a
file) keeps a copy of its own, as upstream. `JS_ComputeMemoryUsage` no longer counts the
shared text under functions.

The trade: one function that stays alive keeps the whole text of its script alive, where
upstream kept only that function's part. Other engines make the same trade.

The new code and the fields are marked `rustbrowser:` in `quickjs.c`; the call sites use
`js_set_function_source` and `js_source_buf_free_rt`. Drop this copy if upstream gains a
way to share or drop function source.
