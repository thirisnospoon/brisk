alacritty_terminal 0.26.0
=========================

The terminal emulator library from https://github.com/alacritty/alacritty
(`alacritty_terminal` on crates.io), Apache-2.0, as released, with fixes for
Windows ConPTY. Brisk wires it in through `[patch.crates-io]` in the root `Cargo.toml`.

Every ConPTY session leaked four handles: the child's process and main-thread
handles and our copies of the two pipe ends passed to `CreatePseudoConsole`.
A long session that opens and closes Terminal tabs kept them all. The change:

- `src/tty/windows/conpty.rs`: the pipe ends are passed with `as_raw_handle`
  and close when they drop; the thread handle is closed after `CreateProcessW`.
- `src/tty/windows/child.rs`: `ChildExitWatcher` waits for its callback with
  `UnregisterWaitEx` and closes the process handle when it drops; its test
  hands the watcher a handle it owns.

Also in `conpty.rs`: a failed `CreatePseudoConsole` returns an error instead of
`assert_eq!` (a panic on Brisk's UI thread aborts it), the pseudoconsole is
closed on every early return after it was created (each leaked a conhost.exe),
and a failed resize is logged instead of panicking.

Lines changed are marked `brisk:`. This copy goes once a release has the fix.
