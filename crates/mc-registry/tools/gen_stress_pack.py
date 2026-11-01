#!/usr/bin/env python3
"""Generate a data pack of unusual-but-valid registry entries (explicit defaults, alternate
numeric/color/text forms, optional fields) for differential testing of the network codecs.
usage: gen_stress_pack.py <out-dir>"""
import json, os, sys

out = sys.argv[1]
def w(registry, name, obj):
    path = os.path.join(out, "data", "stress", registry, name + ".json")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        json.dump(obj, f, indent=1)

os.makedirs(out, exist_ok=True)
json.dump({"pack": {"description": "stress", "min_format": [121, 0], "max_format": [121, 0]}},
          open(os.path.join(out, "pack.mcmeta"), "w"))

# ---- text components in every position -------------------------------------------------
texts = {
    "plain": "just text",
    "literal_obj": {"text": "obj"},
    "styled": {"text": "x", "color": "#ABCDEF", "bold": True, "italic": False, "underlined": True,
               "strikethrough": False, "obfuscated": True, "insertion": "ins", "font": "uniform"},
    "named_color": {"text": "x", "color": "gold"},
    "array": ["a", {"text": "b", "color": "red"}, "c"],
    "extra": {"text": "root", "extra": ["x", {"text": "y", "bold": True}]},
    "translate": {"translate": "a.b.c"},
    "translate_with": {"translate": "a.b.c", "with": ["s", 1, 2.5, True, {"text": "comp", "color": "blue"}, {"translate": "n"}],
                        "fallback": "fb"},
    "translate_with_empty": {"translate": "a.b.c", "with": []},
    "keybind": {"keybind": "key.jump"},
    "score": {"score": {"name": "@s", "objective": "o"}},
    "selector": {"selector": "@e[limit=1]", "separator": {"text": ", "}},
    "typed": {"type": "text", "text": "typed"},
    "shadow": {"text": "s", "shadow_color": 4278190335},
    "shadow_list": {"text": "s", "shadow_color": [1.0, 0.5, 0.25, 0.75]},
    "nested_extra": {"text": "", "extra": [{"text": "a", "extra": [{"text": "b"}]}]},
    "unicode": "héllo ☃ \U0001F600",
    "empty": "",
}
for k, t in texts.items():
    w("trim_material", "text_" + k, {"palette_id": "quartz", "description": t})
    w("jukebox_song", "text_" + k, {"sound_event": "minecraft:music_disc.cat", "description": t,
                                     "length_in_seconds": 10, "comparator_output": 3})

# ---- simple registries with defaults/forms --------------------------------------------
w("trim_pattern", "decal_true", {"asset_id": "minecraft:coast", "description": {"translate": "x"}, "decal": True})
w("trim_pattern", "decal_false", {"asset_id": "coast", "description": {"translate": "x"}, "decal": False})
w("trim_pattern", "decal_missing", {"asset_id": "coast", "description": "d"})
w("damage_type", "explicit_defaults", {"message_id": "m", "scaling": "never", "exhaustion": 1, "effects": "hurt", "death_message_type": "default"})
w("damage_type", "nondefault", {"message_id": "m", "scaling": "always", "exhaustion": 0.3, "effects": "freezing", "death_message_type": "fall_variants"})
w("damage_type", "int_exhaustion", {"message_id": "m", "scaling": "when_caused_by_living_non_player", "exhaustion": 3})
w("painting_variant", "no_title", {"width": 2, "height": 3, "asset_id": "back"})
w("painting_variant", "all", {"width": 1, "height": 1, "asset_id": "minecraft:kebab", "title": {"text": "T", "color": "red"}, "author": "A"})
w("banner_pattern", "custom", {"asset_id": "mine:thing", "translation_key": "k"})
w("instrument", "defaults", {"sound_event": "minecraft:item.goat_horn.sound.0", "use_duration": 7, "range": 256, "description": {"translate": "x"}})
w("instrument", "explicit", {"sound_event": {"sound_id": "mine:snd", "range": 12}, "use_duration": 7.5, "range": 2, "durability_damage": 2, "description": "d"})
w("instrument", "inline_no_range", {"sound_event": {"sound_id": "mine:snd"}, "use_duration": 0, "range": 1, "durability_damage": 0, "description": "d"})
w("jukebox_song", "inline_sound", {"sound_event": {"sound_id": "snd", "range": 3.5}, "description": "d", "length_in_seconds": 1.5, "comparator_output": 15})
w("decorated_pot_pattern", "x", {"asset_id": "mine:pot"})
w("world_clock", "x", {})
w("chat_type", "styled", {"chat": {"translation_key": "a", "parameters": ["sender", "target", "content"], "style": {"color": "red", "italic": True}},
                          "narration": {"translation_key": "b", "parameters": []}})
w("chat_type", "style_empty", {"chat": {"translation_key": "a", "parameters": ["content"], "style": {}}, "narration": {"translation_key": "b", "parameters": ["sender"]}})
for reg, base in [("wolf_variant", {"assets": {"wild": "a", "tame": "b", "angry": "c"}, "baby_assets": {"wild": "d", "tame": "e", "angry": "f"}, "spawn_conditions": [{"priority": 0}]})]:
    w(reg, "x", base)
w("wolf_sound_variant", "x", json.load(open(os.path.join(os.path.dirname(sys.argv[0]), "..", "..", "..", "reference", "generated", "data", "minecraft", "wolf_sound_variant", "angry.json"))) if False else {
    "adult_sounds": {k: "minecraft:entity.wolf.ambient" for k in ["ambient_sound", "death_sound", "growl_sound", "hurt_sound", "pant_sound", "whine_sound", "step_sound"]},
    "baby_sounds": {k: {"sound_id": "mine:x", "range": 4} for k in ["ambient_sound", "death_sound", "growl_sound", "hurt_sound", "pant_sound", "whine_sound", "step_sound"]}})
w("pig_variant", "explicit_model", {"asset_id": "p", "baby_asset_id": "pb", "model": "normal", "spawn_conditions": [{"priority": 1, "condition": {"type": "minecraft:biome", "biomes": ["minecraft:plains", "minecraft:desert"]}}]})
w("pig_variant", "cold_model", {"asset_id": "p", "baby_asset_id": "pb", "model": "cold", "spawn_conditions": [{"priority": 1}]})
w("cow_variant", "warm", {"asset_id": "c", "baby_asset_id": "cb", "model": "warm", "spawn_conditions": [{"priority": 2}]})
w("frog_variant", "x", {"asset_id": "f", "spawn_conditions": [{"priority": 0}]})
w("zombie_nautilus_variant", "warm", {"asset_id": "z", "model": "warm", "spawn_conditions": [{"priority": 0}]})
w("cat_variant", "x", {"asset_id": "c", "baby_asset_id": "cb", "spawn_conditions": [{"priority": 0}]})

# ---- dimension types (int provider forms, attribute modifiers) -------------------------
dt = lambda **kw: dict({"has_skylight": True, "has_ceiling": False, "has_ender_dragon_fight": False, "coordinate_scale": 1,
                       "min_y": 0, "height": 256, "logical_height": 256, "infiniburn": "#minecraft:infiniburn_overworld",
                       "ambient_light": 0, "monster_spawn_light_level": 7, "monster_spawn_block_light_limit": 0}, **kw)
w("dimension_type", "minimal", dt())
w("dimension_type", "all_fields", dt(has_fixed_time=True, skybox="end", cardinal_light="nether", default_clock="minecraft:overworld", timelines=["minecraft:day", "minecraft:moon"],
                                      coordinate_scale=8.5, ambient_light=0.1, monster_spawn_light_level={"type": "minecraft:uniform", "min_inclusive": 0, "max_inclusive": 11}))
w("dimension_type", "int_providers", dt(monster_spawn_light_level={"type": "minecraft:constant", "value": 4}))
w("dimension_type", "clamped_provider", dt(monster_spawn_light_level={"type": "minecraft:clamped", "source": {"type": "minecraft:uniform", "min_inclusive": 0, "max_inclusive": 15}, "min_inclusive": 2, "max_inclusive": 9}))
w("dimension_type", "weighted_provider", dt(monster_spawn_light_level={"type": "minecraft:weighted_list", "distribution": [{"data": 1, "weight": 3}, {"data": {"type": "minecraft:biased_to_bottom", "min_inclusive": 1, "max_inclusive": 5}, "weight": 1}]}))
w("dimension_type", "empty_attributes", dt(attributes={}))
w("dimension_type", "only_unsyncable", dt(attributes={"minecraft:gameplay/can_start_raid": False, "minecraft:gameplay/bed_rule": {"can_sleep": "never", "can_set_spawn": "always", "destroy_on_use": True}}))
w("dimension_type", "attrs_mixed", dt(attributes={
    "minecraft:visual/sky_color": "#102030",
    "minecraft:visual/fog_color": 1193046,
    "minecraft:visual/cloud_color": "#80ffffff",
    "minecraft:visual/sunrise_sunset_color": [1.0, 0.5, 0.0, 0.5],
    "minecraft:visual/water_fog_color": [0.25, 0.5, 0.75],
    "minecraft:visual/fog_start_distance": {"modifier": "add", "argument": 4},
    "minecraft:visual/fog_end_distance": {"modifier": "alpha_blend", "argument": {"value": 2, "alpha": 0.5}},
    "minecraft:visual/cloud_height": {"modifier": "alpha_blend", "argument": {"value": 100.5}},
    "minecraft:visual/sun_angle": 45,
    "minecraft:visual/moon_phase": "new_moon",
    "minecraft:visual/ambient_light_color": {"modifier": "blend_to_gray", "argument": {"brightness": 0.5, "factor": 0.25}},
    "minecraft:visual/night_vision_color": {"modifier": "alpha_blend", "argument": "#80010203"},
    "minecraft:visual/default_dripstone_particle": {"type": "minecraft:dripping_dripstone_lava"},
    "minecraft:visual/ambient_particles": {"modifier": "append", "argument": [{"particle": {"type": "minecraft:ash"}, "probability": 0.5}, {"particle": {"type": "minecraft:dust", "color": 16711680, "scale": 2}, "probability": 0.25}]},
    "minecraft:audio/music_volume": {"modifier": "minimum", "argument": 0.5},
    "minecraft:audio/background_music": {"default": {"sound": "minecraft:music.game", "min_delay": 1, "max_delay": 2, "replace_current_music": True}, "underwater": {"sound": {"sound_id": "mine:x", "range": 2}, "min_delay": 3, "max_delay": 4}},
    "minecraft:audio/ambient_sounds": {"loop": "minecraft:ambient.cave", "additions": {"sound": "minecraft:ambient.cave", "tick_chance": 0.5}},
    "minecraft:audio/firefly_bush_sounds": {"modifier": "and", "argument": True},
    "minecraft:gameplay/sky_light_level": {"modifier": "maximum", "argument": 3},
    "minecraft:gameplay/water_evaporates": True,
    "minecraft:gameplay/fast_lava": {"modifier": "xor", "argument": False},
    "minecraft:gameplay/piglins_zombify": False,
    "minecraft:gameplay/creaking_active": True,
}))
# ---- biomes -----------------------------------------------------------------------------
biome = lambda **kw: dict({"has_precipitation": True, "temperature": 0.5, "downfall": 0.25, "effects": {"water_color": 4159204}, "carvers": [], "features": [], "spawners": {}, "spawn_costs": {}}, **kw)
w("worldgen/biome", "minimal", biome())
w("worldgen/biome", "int_numbers", biome(temperature=1, downfall=0))
w("worldgen/biome", "hex_water", biome(effects={"water_color": "#112233"}))
w("worldgen/biome", "all_effects", biome(temperature_modifier="frozen", effects={"water_color": "#112233", "foliage_color": 255, "dry_foliage_color": "#ABCDEF", "grass_color": [0.1, 0.2, 0.3], "grass_color_modifier": "swamp"}))
w("worldgen/biome", "empty_attrs", biome(attributes={}))
w("worldgen/biome", "unsync_attr", biome(attributes={"minecraft:gameplay/can_start_raid": True}))
w("worldgen/biome", "attrs", biome(attributes={"minecraft:visual/sky_color": "#778899", "minecraft:visual/water_fog_end_distance": {"modifier": "multiply", "argument": 0.5},
                                              "minecraft:audio/ambient_sounds": {"mood": {"sound": "minecraft:ambient.cave", "tick_delay": 6000, "block_search_extent": 8, "offset": 2}, "additions": [{"sound": "minecraft:ambient.cave", "tick_chance": 0.1}, {"sound": "minecraft:ambient.basalt_deltas.additions", "tick_chance": 0.2}]}}))
# ---- sulfur cubes, timelines, misc ---------------------------------------------------
w("sulfur_cube_archetype", "full", {"items": ["minecraft:stone", "minecraft:dirt"], "attribute_modifiers": [{"attribute": "minecraft:bounciness", "id": "mine:x", "amount": 0.1, "operation": "add_multiplied_base"}],
                                     "buoyant": False, "explosion": {"power": 0, "causes_fire": True, "fuse": 1},
                                     "contact_damage": {"damage_type": "minecraft:cactus", "amount": 2, "attribute_to_source": False},
                                     "knockback_modifiers": {"horizontal_power": 1, "vertical_power": 0.5},
                                     "sound_settings": {"hit_sound": "minecraft:entity.sulfur_cube.explosive.hit", "push_sound": {"sound_id": "mine:p", "range": 1}, "push_sound_impulse_threshold": 1, "push_sound_cooldown": 2}})
w("sulfur_cube_archetype", "single_item", {"items": "minecraft:stone", "attribute_modifiers": [], "contact_damage": {"damage_type": "minecraft:cactus", "amount": {"type": "minecraft:uniform", "min_inclusive": 1, "max_exclusive": 3}, "attribute_to_source": True},
                                            "knockback_modifiers": {"horizontal_power": 1, "vertical_power": 0.5},
                                            "sound_settings": {"hit_sound": "minecraft:entity.sulfur_cube.explosive.hit", "push_sound": "minecraft:entity.sulfur_cube.explosive.hit", "push_sound_impulse_threshold": 1, "push_sound_cooldown": 2}})
w("timeline", "tracks", {"clock": "minecraft:overworld", "period_ticks": 1000, "time_markers": {"stress:a": 5, "stress:b": {"ticks": 6}, "stress:c": {"ticks": 7, "show_in_commands": True}, "stress:d": {"ticks": 8, "show_in_commands": False}},
                          "tracks": {
                              "minecraft:visual/sky_color": {"keyframes": [{"ticks": 0, "value": "#000000"}, {"ticks": 500, "value": "#ffffff"}], "ease": "in_out_cubic"},
                              "minecraft:visual/fog_start_distance": {"modifier": "alpha_blend", "keyframes": [{"ticks": 0, "value": 0}, {"ticks": 100, "value": {"value": 10, "alpha": 0.5}}], "ease": {"cubic_bezier": [0.1, 0.2, 0.3, 0.4]}},
                              "minecraft:visual/cloud_color": {"modifier": "multiply", "keyframes": [{"ticks": 0, "value": "#ffffffff"}], "ease": "linear"},
                              "minecraft:audio/firefly_bush_sounds": {"modifier": "or", "keyframes": [{"ticks": 1, "value": True}]},
                              "minecraft:gameplay/can_start_raid": {"keyframes": [{"ticks": 1, "value": True}]}}})
w("timeline", "no_period", {"clock": "minecraft:overworld"})
w("timeline", "only_markers", {"clock": "stress:x", "time_markers": {"stress:m": 0}})

# ---- dialogs ----------------------------------------------------------------------------
cb = lambda **kw: dict({"label": {"text": "L"}}, **kw)
w("dialog", "notice_default", {"type": "minecraft:notice", "title": "T"})
w("dialog", "notice_default_explicit", {"type": "minecraft:notice", "title": "T", "action": {"label": {"translate": "gui.ok"}, "width": 150}})
w("dialog", "notice_custom", {"type": "minecraft:notice", "title": {"text": "T", "color": "red"}, "external_title": "E", "can_close_with_escape": False, "pause": False, "after_action": "none",
                             "body": [{"type": "minecraft:plain_message", "contents": "m", "width": 100}, {"type": "minecraft:plain_message", "contents": {"text": "n"}}],
                             "inputs": [{"type": "minecraft:boolean", "key": "k1", "label": "b", "initial": True, "on_true": "yes"},
                                        {"type": "minecraft:text", "key": "k2", "label": "t", "width": 300, "label_visible": False, "initial": "i", "max_length": 10, "multiline": {"max_lines": 3, "height": 40}},
                                        {"type": "minecraft:number_range", "key": "k3", "label": "n", "start": 0, "end": 10, "initial": 5, "step": 1, "label_format": "x.y", "width": 50},
                                        {"type": "minecraft:single_option", "key": "k4", "label": "s", "options": ["a", {"id": "b", "display": "B", "initial": True}], "label_visible": False}],
                             "action": {"label": "A", "tooltip": "tip", "width": 99, "action": {"type": "minecraft:run_command", "command": "say hi"}}})
w("dialog", "body_single", {"type": "minecraft:notice", "title": "T", "body": {"type": "minecraft:plain_message", "contents": "only"}})
w("dialog", "confirm", {"type": "minecraft:confirmation", "title": "T", "yes": cb(action={"type": "minecraft:open_url", "url": "https://example.com"}), "no": cb(width=200)})
w("dialog", "multi", {"type": "minecraft:multi_action", "title": "T", "columns": 3, "actions": [cb(action={"type": "minecraft:change_page", "page": 2}), cb(action={"type": "minecraft:copy_to_clipboard", "value": "v"}),
                                                                                    cb(action={"type": "minecraft:suggest_command", "command": "c"}), cb(action={"type": "minecraft:custom", "id": "mine:x", "payload": {"a": 1, "b": [1, 2.5, "s"]}}),
                                                                                    cb(action={"type": "minecraft:dynamic/run_command", "template": "say $(x)"}), cb(action={"type": "minecraft:dynamic/custom", "id": "mine:y"})],
                                                         "exit_action": cb()})
w("dialog", "multi_cols2", {"type": "minecraft:multi_action", "title": "T", "columns": 2, "actions": [cb()]})
w("dialog", "server_links_custom", {"type": "minecraft:server_links", "title": "T", "columns": 1, "button_width": 99})
w("dialog", "dialog_list_direct", {"type": "minecraft:dialog_list", "title": "T", "dialogs": ["stress:notice_default", "stress:confirm"]})
w("dialog", "dialog_list_single", {"type": "minecraft:dialog_list", "title": "T", "dialogs": "stress:notice_default", "button_width": 150, "columns": 2})
w("dialog", "show_dialog_action", {"type": "minecraft:notice", "title": "T", "action": cb(action={"type": "minecraft:show_dialog", "dialog": "stress:notice_default"})})

# ---- gametest -------------------------------------------------------------------------
w("test_environment", "all", {"type": "minecraft:all_of", "definitions": ["minecraft:default", {"type": "minecraft:weather", "weather": "rain"}, {"type": "minecraft:difficulty", "difficulty": "hard"},
                                                                          {"type": "minecraft:function", "setup": "mine:s"}, {"type": "minecraft:game_rules", "rules": {"minecraft:pvp": False, "minecraft:random_tick_speed": 5}},
                                                                          {"type": "minecraft:clock_time", "clock": "minecraft:overworld", "time": 100},
                                                                          {"type": "minecraft:timeline_attributes", "timelines": ["minecraft:day"]}]})
w("test_instance", "defaults", {"type": "minecraft:block_based", "environment": "minecraft:default", "structure": "mine:s", "max_ticks": 5})
w("test_instance", "all", {"type": "minecraft:function", "function": "mine:f", "environment": "stress:all", "dimension": "minecraft:the_nether", "structure": "mine:s", "max_ticks": 5, "setup_ticks": 2,
                           "required": False, "rotation": "180", "manual_only": True, "max_attempts": 3, "required_successes": 2, "sky_access": True, "padding": 4})

# ---- block state providers / transformers -----------------------------------------------
w("worldgen/block_state_provider", "simple_full", {"type": "minecraft:simple", "state": {"id": "minecraft:oak_log", "properties": {"axis": "x"}}})
w("worldgen/block_state_provider", "simple_default", {"type": "minecraft:simple", "state": "minecraft:stone"})
w("worldgen/block_state_provider", "simple_default_obj", {"type": "minecraft:simple", "state": {"id": "minecraft:oak_log", "properties": {"axis": "y"}}})
w("worldgen/block_state_provider", "bare_state", {"id": "minecraft:oak_log", "properties": {"axis": "z"}})
w("worldgen/block_state_provider", "bare_state_singleton", {"id": "minecraft:stone"})
w("worldgen/block_state_provider", "rotated", {"type": "minecraft:rotated", "state": {"type": "minecraft:simple", "state": "minecraft:stone"}, "direction": "north"})
w("worldgen/block_state_provider", "rotated_nodir", {"type": "minecraft:rotated", "state": {"id": "minecraft:stone"}})
w("worldgen/block_state_provider", "random_block", {"type": "minecraft:random_block", "blocks": "#minecraft:logs"})
w("worldgen/block_state_provider", "noise_threshold", {"type": "minecraft:noise_threshold", "seed": 5, "noise": {"base_octave": -3, "amplitude_modifiers": [1, 0.5], "normalize": "legacy", "octave_count": 2}, "scale": 0.5, "threshold": 0.1,
                                                      "high_chance": 0.3, "default_state": "minecraft:stone", "low_states": ["minecraft:dirt"], "high_states": [{"Name": "x"} if False else "minecraft:grass_block", {"id": "minecraft:oak_stairs", "properties": {"facing": "east"}}]})
w("worldgen/block_state_provider", "dual_noise", {"type": "minecraft:dual_noise", "variety": [1, 4], "slow_noise": {"base_octave": -2, "base_amplitude": 0.5}, "slow_scale": 2, "seed": 1, "noise": {"base_octave": 0, "normalize": False}, "scale": 1, "states": ["minecraft:stone", "minecraft:dirt"]})
w("worldgen/block_state_provider", "dual_noise_obj", {"type": "minecraft:dual_noise", "variety": {"min_inclusive": 2, "max_inclusive": 3}, "slow_noise": {"base_octave": -2}, "slow_scale": 2, "seed": 1, "noise": {"base_octave": 0}, "scale": 1, "states": ["minecraft:stone"]})
w("worldgen/block_state_provider", "rule_based", {"type": "minecraft:rule_based", "fallback": {"type": "minecraft:simple", "state": "minecraft:air"}, "rules": [
    {"if_true": {"type": "minecraft:solid"}, "then": {"id": "minecraft:stone"}},
    {"if_true": {"type": "minecraft:any_of", "predicates": [{"type": "minecraft:true"}, {"type": "minecraft:not", "predicate": {"type": "minecraft:replaceable", "offset": [0, 2, 0]}}]}, "then": {"id": "minecraft:dirt"}},
    {"if_true": {"type": "minecraft:matching_fluids", "fluids": ["minecraft:water", "minecraft:lava"]}, "then": {"type": "minecraft:weighted", "entries": [{"data": "minecraft:stone", "weight": 1}]}},
    {"if_true": {"type": "minecraft:has_sturdy_face", "direction": "up", "offset": [1, -1, 0]}, "then": {"type": "minecraft:randomized_int", "source": {"id": "minecraft:wheat", "properties": {"age": "0"}}, "property": "age", "values": {"type": "minecraft:uniform", "min_inclusive": 0, "max_inclusive": 7}}},
    {"if_true": {"type": "minecraft:matching_biomes", "biomes": "#minecraft:is_ocean"}, "then": {"id": "minecraft:stone"}},
    {"if_true": {"type": "minecraft:would_survive", "state": {"id": "minecraft:oak_sapling", "properties": {"stage": "1"}}}, "then": {"id": "minecraft:stone"}},
    {"if_true": {"type": "minecraft:inside_world_bounds", "offset": [0, 0, 3]}, "then": {"id": "minecraft:stone"}},
    {"if_true": {"type": "minecraft:height_range", "min_inclusive": {"absolute": 5}, "max_inclusive": {"below_top": 3}}, "then": {"id": "minecraft:stone"}},
    {"if_true": {"type": "minecraft:volume_match", "min": [0, 0, 0], "max": [1, 1, 1], "match": {"type": "minecraft:all_of", "predicates": []}}, "then": {"id": "minecraft:stone"}},
    {"if_true": {"type": "minecraft:unobstructed", "offset": [2, 0, 0]}, "then": {"type": "minecraft:copy_properties", "source": {"id": "minecraft:oak_log", "properties": {"axis": "x"}}}},
    {"if_true": {"type": "minecraft:matching_blocks", "blocks": "minecraft:stone", "offset": [0, 1, 0]}, "then": {"id": "minecraft:stone"}},
    {"if_true": {"type": "minecraft:matching_block_tag", "tag": "minecraft:logs"}, "then": {"id": "minecraft:stone"}}]})
w("block_transformer", "all_fields", [{"block_state_provider": {"type": "minecraft:simple", "state": "minecraft:stone"}, "sound": "minecraft:item.axe.strip", "particle": "wax_on", "disallowed_faces": ["up", "north"], "loot": "mine:l",
                                       "drop_strategy": "clicked_face", "update_from_neighbors": False, "transform_type": "copper_chest", "consume_on_use": False, "item_damage_per_use": 3}])
w("block_transformer", "defaults", [{"block_state_provider": {"id": "minecraft:stone"}}, {"block_state_provider": {"id": "minecraft:oak_log", "properties": {"axis": "x"}}, "sound": "minecraft:intentionally_empty", "particle": "none",
                                                                          "disallowed_faces": [], "drop_strategy": "from_middle", "update_from_neighbors": True, "transform_type": "single_block", "consume_on_use": True, "item_damage_per_use": 0}])

# ---- enchantments ---------------------------------------------------------------------
ench = lambda **kw: dict({"description": "e", "supported_items": "#minecraft:enchantable/sharp_weapon", "weight": 5, "max_level": 3, "min_cost": {"base": 1, "per_level_above_first": 2}, "max_cost": {"base": 3, "per_level_above_first": 4}, "anvil_cost": 1, "slots": ["mainhand"]}, **kw)
w("enchantment", "minimal", ench())
w("enchantment", "forms", ench(primary_items=["minecraft:stone", "minecraft:dirt"], exclusive_set=[], slots=["any", "hand", "armor", "body", "saddle"], effects={}))
w("enchantment", "exclusive_single", ench(exclusive_set="minecraft:sharpness", effects={"minecraft:prevent_equipment_drop": {}}))
lbv = [3, {"type": "minecraft:linear", "base": 1, "per_level_above_first": 2}, {"type": "minecraft:levels_squared", "added": 2},
       {"type": "minecraft:clamped", "value": 5, "min": 1, "max": 9}, {"type": "minecraft:fraction", "numerator": 1, "denominator": 3},
       {"type": "minecraft:lookup", "values": [1, 2, 3], "fallback": 0}, {"type": "minecraft:exponent", "base": 2, "power": {"type": "minecraft:linear", "base": 0, "per_level_above_first": 1}}]
w("enchantment", "value_effects", ench(effects={
    "minecraft:damage": [{"effect": {"type": "minecraft:add", "value": v}} for v in lbv] + [{"effect": {"type": "minecraft:multiply", "factor": 2}}, {"effect": {"type": "minecraft:set", "value": 1}},
                                                                                              {"effect": {"type": "minecraft:remove_binomial", "chance": 0.5}}, {"effect": {"type": "minecraft:exponential", "base": 2, "exponent": 3}},
                                                                                              {"effect": {"type": "minecraft:all_of", "effects": [{"type": "minecraft:add", "value": 1}]}}],
    "minecraft:crossbow_charge_time": {"type": "minecraft:add", "value": -0.25},
    "minecraft:trident_spin_attack_strength": {"type": "minecraft:multiply", "factor": 2},
    "minecraft:crossbow_charging_sounds": [{"start": "minecraft:item.crossbow.loading_start", "mid": "minecraft:item.crossbow.loading_middle"}, {}],
    "minecraft:trident_sound": ["minecraft:item.trident.thunder"],
    "minecraft:prevent_armor_change": {},
    "minecraft:damage_immunity": [{"effect": {}}],
    "minecraft:equipment_drops": [{"enchanted": "attacker", "effect": {"type": "minecraft:add", "value": 1}}],
    "minecraft:attributes": [{"id": "mine:a", "attribute": "minecraft:armor", "amount": {"type": "minecraft:linear", "base": 1, "per_level_above_first": 1}, "operation": "add_multiplied_base"}]}))
w("enchantment", "entity_effects", ench(effects={
    "minecraft:post_attack": [{"enchanted": "attacker", "affected": "victim", "requirements": {"type": "minecraft:all_of", "terms": [
        {"type": "minecraft:random_chance", "chance": 0.5}, {"type": "minecraft:weather_check", "raining": True},
        {"type": "minecraft:any_of", "terms": [{"type": "minecraft:weather_check", "thundering": False}]},
        {"type": "minecraft:inverted", "term": {"type": "minecraft:damage_source_properties", "predicate": {"is_direct": False, "tags": [{"id": "#minecraft:is_fire", "expected": True}, {"id": "minecraft:cactus", "expected": False}],
                                                                                                           "direct_entity": {"minecraft:entity_type": "minecraft:zombie"}, "source_entity": {}}}},
        {"type": "minecraft:entity_properties", "entity": "attacker", "predicate": {"minecraft:flags": {"is_on_fire": True, "is_sneaking": False, "is_baby": True}, "minecraft:movement": {"x": {"min": 1}, "y": 2, "speed": {"min": 1, "max": 1}, "fall_distance": {"min": 0.5, "max": 2.5}},
                                                                                     "minecraft:periodic_tick": 20, "minecraft:vehicle": {"minecraft:entity_type": ["minecraft:zombie", "minecraft:skeleton"]}, "minecraft:distance": {"horizontal": {"max": 5}},
                                                                                     "minecraft:location": {"position": {"x": {"min": 0}}, "biomes": "minecraft:plains", "dimension": "minecraft:the_end", "smokey": True, "light": {"light": {"min": 2}}, "fluid": {"fluids": "minecraft:water", "state": {"level": "0"}},
                                                                                                           "block": {"blocks": "#minecraft:logs", "state": {"axis": {"min": "x", "max": "z"}, "waterlogged": "true"}}, "can_see_sky": False},
                                                                                     "minecraft:type_specific/player": {"level": {"min": 5}, "food": {"level": 3, "saturation": {"max": 2.5}}, "gamemode": ["survival", "creative"]}}},
        {"type": "minecraft:random_chance", "chance": {"type": "minecraft:enchantment_level", "amount": {"type": "minecraft:linear", "base": 0.1, "per_level_above_first": 0.1}}},
        {"type": "minecraft:random_chance", "chance": {"type": "minecraft:constant", "value": 0.25}}]},
        "effect": {"type": "minecraft:all_of", "effects": [
            {"type": "minecraft:apply_mob_effect", "to_apply": "minecraft:speed", "min_duration": 1, "max_duration": 2, "min_amplifier": 0, "max_amplifier": 1},
            {"type": "minecraft:damage_entity", "min_damage": 1, "max_damage": 2, "damage_type": "minecraft:cactus"},
            {"type": "minecraft:change_item_damage", "amount": 1}, {"type": "minecraft:ignite", "duration": 3}, {"type": "minecraft:apply_exhaustion", "amount": 0.5},
            {"type": "minecraft:apply_impulse", "direction": [0, 1, 0], "coordinate_scale": [1, 1, 1], "magnitude": 2},
            {"type": "minecraft:play_sound", "sound": "minecraft:entity.arrow.hit", "volume": 1, "pitch": {"type": "minecraft:uniform", "min_inclusive": 0.5, "max_exclusive": 1.5}},
            {"type": "minecraft:play_sound", "sound": ["minecraft:entity.arrow.hit", {"sound_id": "mine:x"}], "volume": {"type": "minecraft:constant", "value": 2}, "pitch": 1},
            {"type": "minecraft:run_function", "function": "mine:f"},
            {"type": "minecraft:summon_entity", "entity": ["minecraft:zombie"], "join_team": True},
            {"type": "minecraft:set_block_properties", "properties": {"lit": "true"}, "offset": [0, 1, 0], "trigger_game_event": "minecraft:block_place"},
            {"type": "minecraft:replace_block", "block_state": {"id": "minecraft:stone"}, "offset": [1, 0, 0], "predicate": {"type": "minecraft:solid"}, "trigger_game_event": "minecraft:block_place"},
            {"type": "minecraft:replace_block", "block_state": {"type": "minecraft:simple", "state": "minecraft:dirt"}},
            {"type": "minecraft:spawn_particles", "particle": {"type": "minecraft:flame"}, "horizontal_position": {"type": "entity_position"}, "vertical_position": {"type": "in_bounding_box", "offset": 0.5, "scale": 2},
             "horizontal_velocity": {"movement_scale": 0.5, "base": {"type": "minecraft:uniform", "min_inclusive": -1, "max_exclusive": 1}}, "vertical_velocity": {}, "speed": 2},
            {"type": "minecraft:explode", "attribute_to_user": True, "damage_type": "minecraft:explosion", "knockback_multiplier": 2, "immune_blocks": "#minecraft:logs", "offset": [0, 1, 0], "radius": 3, "create_fire": True,
             "block_interaction": "tnt", "small_particle": {"type": "minecraft:explosion"}, "large_particle": {"type": "minecraft:explosion_emitter"},
             "block_particles": [{"particle": {"type": "minecraft:smoke"}, "scaling": 2, "speed": 0.5, "weight": 1}], "sound": "minecraft:entity.generic.explode"},
            {"type": "minecraft:explode", "radius": 3, "block_interaction": "none", "small_particle": {"type": "minecraft:explosion"}, "large_particle": {"type": "minecraft:explosion_emitter"}, "sound": "minecraft:entity.generic.explode"}]}}],
    "minecraft:location_changed": [{"requirements": {"type": "minecraft:location_check", "predicate": {"can_see_sky": True}, "offsetX": 1, "offsetY": 2}, "effect": {"type": "minecraft:attribute", "id": "mine:a", "attribute": "minecraft:max_health", "amount": 2, "operation": "add_value"}},
                                    {"effect": {"type": "minecraft:all_of", "effects": [{"type": "minecraft:ignite", "duration": 2}, {"type": "minecraft:replace_disk", "radius": 2, "height": 1, "block_state": {"id": "minecraft:stone"}}]}}],
    "minecraft:ammo_use": [{"effect": {"type": "minecraft:add", "value": 1}, "requirements": {"type": "minecraft:all_of", "terms": [
        {"type": "minecraft:match_tool", "predicate": {"items": ["minecraft:stone"], "count": {"min": 2}}}, {"type": "minecraft:match_tool", "predicate": {}}]}}],
    "minecraft:tick": [{"effect": {"type": "minecraft:ignite", "duration": 1}}],
    "minecraft:hit_block": [{"effect": {"type": "minecraft:ignite", "duration": 1}}]}))

print("stress pack written to", out)
