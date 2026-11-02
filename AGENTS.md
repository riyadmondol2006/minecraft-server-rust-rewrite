# Rules for every coding agent working in this repository

This repo is **mcrs**: a Rust reimplementation of the Minecraft Java Edition **26.3** dedicated
server (protocol 777, world version 5023, data pack 121.0), plus a web dashboard and a
Java-vs-Rust benchmark suite. Read `docs/ARCHITECTURE.md` before writing code.

## Ground truth
- `reference/` (gitignored, never commit or redistribute) holds the user's official jar and data:
  - `reference/src/sources/net/minecraft/...` — decompiled 26.3 server sources (Mojang names,
    the jar is not obfuscated). **This is the spec.** Port behaviour from it faithfully.
  - `reference/generated/reports/` — `blocks.json`, `registries.json`, `packets.json`,
    `commands.json`, `json-rpc-api-schema.json`, `biome_parameters/`.
  - `reference/generated/data/minecraft/` — the vanilla data pack (worldgen JSON, tags, loot...).
  - `reference/server-26.3.jar`, `server.jar` (repo root) — the official server, runnable with
    `java -jar server.jar nogui` (Java 25 at /usr/bin/java) for differential testing.
- Never copy decompiled Java into the repo verbatim as Java; write idiomatic Rust that reproduces
  the behaviour. Keep comments short; cite the vanilla class/method you ported (e.g.
  `// vanilla: NoiseChunk.fillSlice`).

## Correctness rules
- Vanilla behaviour first. Reproduce exact arithmetic: Java `int` overflow (use `wrapping_*`),
  `long` math, `float` vs `double` precision, `(int)` casts (truncate toward zero; NaN→0;
  saturating), `Math.floorDiv/floorMod`, `>>` vs `>>>`, `Mth` helpers (lookup-table `sin`/`cos`,
  `Mth.floor`, `lerp`, `clampedMap`, ...). Never "simplify" an expression in a way that changes
  rounding. Use `f32` where vanilla uses `float`.
- No fake implementations, no placeholder behaviour presented as done. If something is not
  implemented, return an explicit error / log `unimplemented: ...`, and record it in
  `docs/STATUS.md` under your area.
- No panics on untrusted input (network, files). Bound every allocation driven by input.

## Working in a shared checkout
- Several agents edit this checkout at the same time. **Only edit files in the crates/dirs your
  task assigns to you.** If you need a change in someone else's crate, write the request in
  `docs/STATUS.md` under "Cross-team requests" (append only) and work around it meanwhile.
- **Do not run `git commit`, `git add`, `git stash`, `git checkout`, `git reset`, or `git clean`.**
  The coordinator commits. You may run `git diff`/`git status`.
- Do not edit the root `Cargo.toml` (add dependencies to your own crate's `Cargo.toml` with explicit
  versions). Do not delete or rewrite other agents' files.
- Cargo: always `export PATH=$HOME/.cargo/bin:$PATH`, use your own target dir
  `export CARGO_TARGET_DIR=$HOME/.cache/mcrs-target/<your-area>` and
  `export CARGO_BUILD_JOBS=4` (the machine has 16 cores / ~11 GB free RAM shared by several agents).
  Build and test only your crates: `cargo test -p <crate>`. Run `cargo clippy -p <crate>` before
  finishing.
- Long-running processes (Java server, benchmarks): use unique ports from your assigned range,
  run them in a temp directory under `run/<your-area>/` (gitignored), and always kill them before
  you finish.

- Disk space on this machine is limited (~20 GB free, shared by many agents). Keep test worlds
  small, delete large temporary artefacts (worlds, dumps, downloaded jars you no longer need)
  before you finish, and never leave multi-GB outputs in `/tmp`. Reference dumps that your
  committed tests read must stay under `run/<your-area>/` and be documented in your README.
- Keep the shared tree compiling at every step: create a module (even a minimal one) before
  adding call sites that use it, and never leave edits half-done across a long-running step.
  Agents can be interrupted at any moment (e.g. API rate limits); a broken tree blocks everyone.
- Commands must never need a human approval (nobody is watching to approve them; a blocked
  prompt stalls your task for hours). The built-in safety check prompts even in full-access mode
  for risky-looking shell, so always write the safe form:
  - Deleting: only literal paths or guarded variables — `rm -rf -- "${dir:?}/sub"`, never
    `rm -rf $dir/...` with an unquoted or possibly-empty variable, never globs at the start of a path.
  - No `pkill`/`killall` by broad name patterns; kill the exact PIDs you started (save them with
    `$!` or a pidfile).
  - Keep commands short; put long multi-step shell into a script file under `run/<your-area>/`
    and run that file, instead of one huge inline command.
  - No `sudo`, no writes outside the repo, `run/`, `/tmp/<your-area>` and your cargo target dir.

## Definition of done for a task
- Code compiles without warnings in your crates, tests pass, clippy is clean or justified.
- Real tests: unit tests plus, where possible, differential tests against the official server/data.
- Update `docs/STATUS.md` (your section only): what works, what is verified and how, what is
  missing, known issues. Be honest — partial is fine, misrepresented is not.
- Final message: summary of what you built, how you verified it, what remains.
