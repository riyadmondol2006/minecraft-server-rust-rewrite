# Contributing to mcrs

Thanks for helping. This is the human version of [AGENTS.md](AGENTS.md), which holds the binding rules
for automated coding agents working in this repository. Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
first (crate layout, threading model, stable interfaces) and [docs/STATUS.md](docs/STATUS.md) (what exists,
what is verified, what is missing).

## Ground rules

1. **Vanilla behaviour is the specification.** mcrs reproduces the official 26.3 server, including its
   arithmetic: Java `int` overflow (`wrapping_*`), `long` math, `float` vs `double` (use `f32` where vanilla
   uses `float`), `(int)` casts (truncate toward zero, NaN → 0, saturating), `Math.floorDiv/floorMod`,
   `>>` vs `>>>`, and the `Mth` helpers (lookup-table `sin`/`cos`, `floor`, `lerp`, `clampedMap`…).
   Never "simplify" an expression in a way that changes rounding.
2. **Port behaviour, not text.** Developers can decompile their own server jar into `reference/`
   (`tools/extract-data.sh`). Write idiomatic Rust that reproduces the behaviour; do not paste Java.
   Keep comments short and cite the vanilla class/method (`// vanilla: NoiseChunk.fillSlice`).
3. **No Mojang material in the repository.** `reference/`, `server.jar` and any `*.jar` are gitignored.
   Never commit, attach to issues, or bake into images any Mojang code, assets, data packs or jars.
4. **No fake implementations.** If something is not implemented, return an explicit error or log
   `unimplemented: …`, and record it in `docs/STATUS.md` under your area. Partial is fine; misrepresented is not.
5. **No panics on untrusted input** (network, files, uploads). Bound every allocation that input can drive.
   Never overwrite or regenerate world data that could not be read: fail loudly and keep the original.

## Verifying your work

- Add real tests: unit tests, plus differential tests against the official server or its data wherever
  possible. Tests that need `server.jar`/`reference/` must be `#[ignore = "reason"]` or skip themselves
  with an `eprintln!("skipping: <why>")` (or `skipped: <why>`) message (CI lists those; it never reports them as verified).
- Before opening a pull request, run what CI runs:

  ```sh
  cargo fmt --all --check
  cargo clippy --locked -p <crate> --all-targets -- -D warnings     # for each crate you touched
  cargo test --locked -p <crate>
  (cd web && npm ci && npm run typecheck && npm run build)          # if you touched the panel UI
  cargo deny check                                                  # if you changed dependencies
  ```
- Update `docs/STATUS.md` (your area only): what works, how it was verified, what is missing, known issues.

## Code style and dependencies

- Rust edition 2024, toolchain pinned in `rust-toolchain.toml`; formatting by `rustfmt` with the repo's
  `rustfmt.toml`. Clippy must be clean with `-D warnings`.
- Add dependencies to the crate that needs them, with an explicit version; commit `Cargo.lock`. New
  dependencies must pass `cargo deny check` (licences in `deny.toml`, no unknown registries/git sources).
- Prefer the standard library and the crates already in the workspace.

## Working in a shared checkout (multi-agent workflow)

Several contributors, human or automated, may edit one checkout at the same time:

- Only edit the crates/directories your task assigns to you. If you need a change somewhere else, append a
  request to **Cross-team requests** in `docs/STATUS.md` and work around it meanwhile.
- Do not run `git commit`, `add`, `stash`, `checkout`, `reset` or `clean` in the shared checkout: the
  coordinator commits. `git diff` and `git status` are fine.
- Do not edit the root `Cargo.toml`.
- Use your own cargo target directory and a limited job count so builds do not starve each other:
  `export CARGO_TARGET_DIR=$HOME/.cache/mcrs-target/<area> CARGO_BUILD_JOBS=4`.
- Long-running processes (a Java server, benchmarks): use the ports assigned to your area in
  `docs/ARCHITECTURE.md`, run them under `run/<area>/` (gitignored), and kill them when you are done.

## Pull requests

Describe the vanilla behaviour you matched and how you checked it (which test, which comparison). Keep
changes focused. Security issues: do not open a public issue; contact the maintainers privately.
