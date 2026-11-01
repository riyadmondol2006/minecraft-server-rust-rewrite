# Agent C differential oracle (dev-only)

Runs the user's official 26.3 server (`reference/server-26.3.jar`, never committed) in-process
and evaluates the same inputs as mcrs, for the `#[ignore]`d differential tests of
`loot`, `recipe` and `command`. Outputs live in `run/gameplay-c/` (gitignored, ~11 MB).
Port: `MCRS_ORACLE_PORT` (default 25840; agent C range 25840–25859). The JVM exits when done.

| Step | Command | Output |
|---|---|---|
| block → loot table ids | `run.sh dump-ids run/gameplay-c/loot_ids.json`, then `gen_loot_ids.py` | `src/loot/block_tables.rs` |
| loot cases | `cargo test -p mc-server --lib loot_write_spec -- --ignored`, then `run.sh loot run/gameplay-c/loot_spec.json run/gameplay-c/loot_expected.json` | `loot_expected.json` |
| crafting cases | `cargo test -p mc-server --lib recipe_write_spec -- --ignored`, then `run.sh craft run/gameplay-c/craft_spec.json run/gameplay-c/craft_expected.json` | `craft_expected.json` |
| command tree | `run.sh tree run/gameplay-c/live_tree.json`, then `python3 -I gen_commands.py run/gameplay-c/live_tree.json src/command/tree_gen.rs` | `src/command/tree_gen.rs` |
| command corpus | `python3 -I gen_command_corpus.py reference/generated/reports/commands.json run/gameplay-c/cmd_lines.json`, then `run.sh commands run/gameplay-c/cmd_lines.json run/gameplay-c/cmd_expected.json` | `cmd_expected.json` |

Run the comparisons with
`cargo test -p mc-server --lib -- --include-ignored --nocapture differential`.

The live dispatcher tree is used instead of `generated/reports/commands.json` because the data
generator writes JSON with sorted keys, while Brigadier tries argument children in registration
order (this decides which error wins). The dump also omits nodes a dedicated server does not
register (`publish`, feature-gated game rules).

`snapshot.sh` is obsolete (it built agent C's modules on top of `HEAD` while the shared checkout
did not compile).
