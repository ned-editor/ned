# NOTICE — Platform Support Status

## Unix (Linux, macOS) ✅ — Fully working

Terminal input via the yokio-based input watcher works on all Unix platforms. Raw mode, window resize handling (SIGWINCH), ANSI escape parsing, and key event dispatch all function as expected.

## Android ✅ — Builds, unverified at runtime

`ned` cross-compiles for `aarch64-linux-android` in CI. The yokio-based input watcher is active on Android. Runtime behavior on Android has not been verified yet.

## Windows ✅ — Compiles, runtime input works

`ned` compiles on Windows and the terminal **input watcher works** at runtime.

**How:** yokio v0.1.4 extends its `AsSource` trait to cover file and console handles on Windows (not just sockets). `yokio::watcher()` now works on console handles via a blocking fallback thread that waits with `WaitForSingleObject` and posts the watcher callback back to the event loop via `Handle::post()`. `Watch::cancel()` stops the fallback thread through a new `cancelled: Arc<AtomicBool>` field on `WatchEntry`.

As a result, the `#[cfg(unix)]` gate on the yokio watcher in `crates/ned_tui/src/input/watcher.rs` has been lifted. `InputWatcher` registers input readiness on Windows and keystrokes are delivered at runtime.

| Platform | Socket watcher | File/console watcher |
|----------|---------------|---------------------|
| Windows  | ✅ WSAPoll    | ✅ thread + WaitForSingleObject |

## Summary

| Platform | Compiles | Runtime input | Notes |
|----------|----------|---------------|-------|
| Linux | ✅ | ✅ | Full support |
| macOS | ✅ | ✅ | Full support |
| Android | ✅ | ⚠️ | Builds; runtime unverified |
| Windows | ✅ | ✅ | Watcher enabled via yokio 0.1.4 file-handle support |
