# Agent C differential oracle (dev-only)

Runs the user's official 26.3 server (`reference/server-26.3.jar`, never committed) in-process
and evaluates the same inputs as mcrs, for the `#[ignore]`d differential tests of
`loot`, `recipe`, `command` and `menu`, and for the recipe/advancement wire checks. Outputs live in `run/gameplay-c/` (gitignored, ~12 MB).
Port: `MCRS_ORACLE_PORT` (default 25840; agent C range 25840–25859). The JVM exits when done.

| Step | Command | Output |
|---|---|---|
| block → loot table ids | `run.sh dump-ids run/gameplay-c/loot_ids.json`, then `gen_loot_ids.py` | `src/loot/block_tables.rs` |
| loot cases | `cargo test -p mc-server --lib loot_write_spec -- --ignored`, then `run.sh loot run/gameplay-c/loot_spec.json run/gameplay-c/loot_expected.json` | `loot_expected.json` |
| crafting cases | `cargo test -p mc-server --lib recipe_write_spec -- --ignored`, then `run.sh craft run/gameplay-c/craft_spec.json run/gameplay-c/craft_expected.json` | `craft_expected.json` |
| command tree | `run.sh tree run/gameplay-c/live_tree.json`, then `python3 -I gen_commands.py run/gameplay-c/live_tree.json src/command/tree_gen.rs` | `src/command/tree_gen.rs` |
| command corpus | `python3 -I gen_command_corpus.py reference/generated/reports/commands.json run/gameplay-c/cmd_lines.json`, then `run.sh commands run/gameplay-c/cmd_lines.json run/gameplay-c/cmd_expected.json` | `cmd_expected.json` |
| menu cases (anvil, enchanting offers, grindstone) | `cargo test -p mc-server --lib menu_write_spec -- --ignored`, then `run.sh menus run/gameplay-c/menu_spec.json run/gameplay-c/menu_expected.json` | `menu_expected.json` (checked by `menu_differential`) |
| `UpdateRecipes` wire check | `cargo test -p mc-server --lib update_recipes_write_payload -- --ignored`, then `run.sh decode-recipes run/gameplay-c/update_recipes.bin run/gameplay-c/update_recipes_check.json` | JSON report: trailing bytes, property sets and stonecutter entries equal to the server's own |
| `UpdateAdvancements` wire check | `cargo test -p mc-server --lib advancements_write_payload -- --ignored`, then `run.sh decode-advancements run/gameplay-c/advancements.bin run/gameplay-c/advancements_check.json` | JSON report: advancements decoded by the vanilla codec vs `ServerAdvancementManager` (parent, requirements, display, positions), vanilla visibility of a fresh player |

Run the comparisons with
`cargo test -p mc-server --lib -- --include-ignored --nocapture differential`.

The live dispatcher tree is used instead of `generated/reports/commands.json` because the data
generator writes JSON with sorted keys, while Brigadier tries argument children in registration
order (this decides which error wins). The dump also omits nodes a dedicated server does not
register (`publish`, feature-gated game rules).

`snapshot.sh` is obsolete (it built agent C's modules on top of `HEAD` while the shared checkout
did not compile).
