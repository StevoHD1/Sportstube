# Notes for Claude

Read `docs/BRIEF.md` (design and decisions), `docs/PHASE1.md` (current
plan) and `docs/architecture.md` (how the code works) before starting
work. SportsTube reuses the design of Sportsball
Jukebox (github.com/StevoHD1/Sportsball-Jukebox); when copying code from
it, say so in the commit message.

## Hard rules

- **Real-time safety.** Nothing reachable from an output thread's render
  path may allocate, free, lock, block, do I/O or log. Frames come from a
  preallocated pool; build objects on the control side and send them in;
  send replaced objects back through a garbage queue. An
  allocation-counting test must cover every command and marker path.
- **Frame accuracy.** Positions are `u64` video frames. Rates are exact
  fractions (59.94 = 60000/1001), never floats. New timeline behaviour
  needs an offline test in `crates/stv-engine/tests/` (the `Harness` in
  `tests/common` drives an engine frame by frame), and new commands or
  marker actions must be exercised in `tests/realtime_safety.rs`.
- **C ABI.** `crates/stv-ffi/include/sportstube.h` is hand-written.
  Update it with every exported-function or struct change; `tests/smoke.c`
  checks it, and `stv_abi_check` guards struct sizes at app launch. Every
  exported function must be panic-safe and null-tolerant, and set
  `stv_last_error_message` on failure.
- **Swift can't be compiled here.** `apple/` only builds on macOS CI. Keep
  Swift conservative (Swift 5 mode, macOS 14.2 APIs) and lint the Rust
  side for macOS with
  `cargo clippy --workspace --all-targets --target aarch64-apple-darwin`.
- **Hardware.** DeckLink output, genlock and SDI can only be tested by a
  person with the hardware. Every such feature adds steps to
  `docs/testing-on-mac.md`.

## Before committing

```sh
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cargo clippy --workspace --all-targets --target aarch64-apple-darwin -- -D warnings
```
