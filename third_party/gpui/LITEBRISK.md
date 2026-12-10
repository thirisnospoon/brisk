gpui 0.2.2, patched
===================

GPUI from https://github.com/zed-industries/zed (`gpui` on crates.io),
Apache-2.0, as released, without its examples, plus the fixes below. Litebrisk IDE wires it in
through `[patch.crates-io]` in the root `Cargo.toml`. `README.md` is GPUI's own
(the crate's docs include it).

`App::window_invalidators_by_entity` kept an entry for every entity that was
ever drawn or notified, released ones too: in a long session that opens and
closes files it grew by about 3 KB a minute and never shrank. `src/app.rs` now
removes an entry when no window tracks the entity any more, when a notified
entity has no window, and when the entity is released. The changed lines are
marked `litebrisk:`.

Startup on Windows: `WindowsPlatform::new` made the Direct3D device, the
DirectWrite text system, OLE and the drag-and-drop helper one after another, and
the adapter probe made a whole Direct3D device only to drop it and make a second
one. Now the probe's device is kept (`directx_devices.rs`), and the device and
the device-independent half of DirectWrite (`DirectWritePrep` in
`direct_write.rs`) are made on two threads while the main thread does OLE, the
drag-and-drop helper, the icon and the Windows version (`platform.rs`). The
platform is ready in about 95 ms instead of 210. The changed lines are marked
`litebrisk:`.

`src/taffy.rs` line 312 spells two literals as `0.0_f32` and `1.0_f32`: as a path
dependency GPUI's warnings show in every build, and the current compiler warns
about the untyped ones.

AltGr on Windows: whether the keyboard layout has AltGr was looked up in a list
of 16 languages, so on Croatian, Ukrainian, Danish, Italian, Swiss and other
layouts AltGr+key arrived as a Ctrl+Alt shortcut instead of typing its
character. `src/platform/windows/keyboard.rs` now asks the layout (does some key
give a character with Ctrl+Alt held?) and keeps the answer per layout, and
`events.rs` uses that. The changed lines are marked `litebrisk:`.

Very long lines: `ShapedLine::placed` in `src/text_system/line.rs` puts a piece of a
line, shaped alone, where it sits in the whole line, so the editor shapes only the
part of a 600 KB line that is in view. Marked `litebrisk:`.

This copy goes once a GPUI release has these fixes.
