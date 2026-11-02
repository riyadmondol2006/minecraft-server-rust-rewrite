# Feature audit C — settings, game rules, mcrs.toml, profiles, file manager

_Checkpoint (in progress). Evidence tests: `crates/mc-panel/tests/settings_audit.rs`
(`file_manager_confinement_and_limits` always runs; `settings_official_server` / `settings_mcrs` are
`--ignored` end-to-end tests against the real 26.3 jar and the mcrs binary, ports 25960-25963)._

| Feature | Status | Evidence |
|---|---|---|
| Schema = the 69 keys the real 26.3 server writes | ✅ | unit test `schema_matches_vanilla_generated_file`; also every key found in `DedicatedServerProperties.java` |
| Game rule table = the 59 rules of 26.3 (ids, categories, defaults, ranges) | ✅ | compared field by field with `GameRules.java` and `registries.json` (59/59) |
| File manager confinement (`..`, symlinks, `/abs`, NUL, `\`, link-then-descend) | ✅ | `file_manager_confinement_and_limits` |
| Upload limit (413, partial file removed, no overwrite without flag) | ✅ | same test (panel with `max-upload-mb=1`) |
