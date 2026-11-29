# NOTICE — Platform Support Status

## Unix (Linux, macOS) ✅ — Fully working

Terminal input via the yokio-based input watcher works on all Unix platforms. Raw mode, window resize handling (SIGWINCH), ANSI escape parsing, and key event dispatch all function as expected.

## Android ✅ — Builds, unverified at runtime

`ned` cross-compiles for `aarch64-linux-android` in CI. The yokio-based input watcher is active on Android. Runtime behavior on Android has not been verified yet.

## Windows ⚠️ — Compiles, input watcher disabled

`ned` compiles on Windows, but the terminal **input watcher is disabled** on that platform.

**Reason:** yokio's `AsSource` trait (used by `yokio::watcher(...)`) is implemented only for socket types on Windows, not for file/console handles. Passing a console `File` to `yokio::watcher()` fails with:

```
E0277: the trait bound `&File: AsRawSocket` is not satisfied
E0599: `interest` is a private field, not a method
```

As a result, the yokio watcher setup is gated behind `#[cfg(unix)]` in `crates/ned_tui/src/input/watcher.rs`. On Windows, `InputWatcher` exists but no input readiness watcher is registered, so keystrokes are not delivered at runtime.

**Planned fix:** yokio is my custom-made runtime crate. I will add Windows support for `AsSource` on console/file handles soon, after which the `#[cfg(unix)]` restriction on the watcher can be lifted and Windows terminal input will work.

## Summary

| Platform | Compiles | Runtime input | Notes |
|----------|----------|---------------|-------|
| Linux | ✅ | ✅ | Full support |
| macOS | ✅ | ✅ | Full support |
| Android | ✅ | ⚠️ | Builds; runtime unverified |
| Windows | ✅ | ❌ | Watcher disabled until yokio gains `AsSource` for file handles |
