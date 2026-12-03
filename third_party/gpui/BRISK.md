gpui 0.2.2, patched
===================

GPUI from https://github.com/zed-industries/zed (`gpui` on crates.io),
Apache-2.0, as released, without its examples, plus one fix. Brisk wires it in
through `[patch.crates-io]` in the root `Cargo.toml`. `README.md` is GPUI's own
(the crate's docs include it).

`App::window_invalidators_by_entity` kept an entry for every entity that was
ever drawn or notified, released ones too: in a long session that opens and
closes files it grew by about 3 KB a minute and never shrank. `src/app.rs` now
removes an entry when no window tracks the entity any more, when a notified
entity has no window, and when the entity is released. The changed lines are
marked `brisk:`.

`src/taffy.rs` line 312 spells two literals as `0.0_f32` and `1.0_f32`: as a path
dependency GPUI's warnings show in every build, and the current compiler warns
about the untyped ones.

This copy goes once a GPUI release has the fix.
