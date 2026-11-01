#!/usr/bin/env python3
"""Dev-only (agent C): build a command-line corpus for the parse differential test.

Walks reference/generated/reports/commands.json, emits one valid line per executable path
(arguments filled with samples per parser type) plus mutations: an invalid value for one
argument, truncations, a typo in a literal and trailing garbage. Deterministic (seeded).

  python3 -I gen_command_corpus.py <commands.json> <out.json> [max_lines]
"""
import json
import random
import sys

rng = random.Random(26_3)

VALID = {
    "brigadier:bool": ["true", "false"],
    "brigadier:float": ["1.5", "0", "-2.25"],
    "brigadier:double": ["1.5", "0.0", "-3"],
    "brigadier:long": ["5", "-7"],
    "minecraft:entity": None,  # by properties
    "minecraft:game_profile": ["Steve", "@a", "@s"],
    "minecraft:block_pos": ["~ ~1 ~", "1 64 -3", "^ ^ ^2"],
    "minecraft:vec3": ["0.5 64 0.5", "~ ~ ~", "^1 ^ ^"],
    "minecraft:vec2": ["1 2", "~ ~"],
    "minecraft:column_pos": ["1 2", "~ ~"],
    "minecraft:rotation": ["90 0", "~ ~10"],
    "minecraft:angle": ["90", "~-45"],
    "minecraft:block_state": ["minecraft:oak_stairs[facing=east,half=top]", "stone", "chest{Items:[]}"],
    "minecraft:block_predicate": ["#minecraft:logs", "minecraft:stone", "oak_stairs[facing=north]"],
    "minecraft:item_stack": ["diamond_sword[damage=5]", "minecraft:stone", "apple"],
    "minecraft:item_predicate": ["#minecraft:logs", "*[count=2..]", "stone", "diamond_sword[damage~{durability:{min:1}}]"],
    "minecraft:component": ['"hello"', '{text:"hi",color:"red"}', '["a","b"]'],
    "minecraft:style": ["{bold:true}"],
    "minecraft:message": ["hello world", "hi @a"],
    "minecraft:nbt_compound_tag": ["{a:1b,b:[1,2]}", "{}"],
    "minecraft:nbt_tag": ["[1,2,3]", "5b", '"text"', "{x:1}"],
    "minecraft:nbt_path": ["a.b[0]", "Items[{Slot:0b}].id", "{a:1}"],
    "minecraft:resource_location": ["minecraft:foo", "bar/baz"],
    "minecraft:function": ["#minecraft:tick", "test:fn"],
    "minecraft:dimension": ["minecraft:the_nether", "overworld"],
    "minecraft:resource_key": ["minecraft:story/root", "foo"],
    "minecraft:resource_or_tag_key": ["#minecraft:village", "minecraft:mansion"],
    "minecraft:loot_table": ["minecraft:chests/simple_dungeon", '{pools:[]}'],
    "minecraft:loot_predicate": ['{condition:"minecraft:random_chance",chance:0.5}'],
    "minecraft:loot_modifier": ['{function:"minecraft:set_count",count:2}'],
    "minecraft:objective": ["obj", "kills"],
    "minecraft:objective_criteria": ["dummy", "minecraft.mined:minecraft.stone"],
    "minecraft:score_holder": None,
    "minecraft:team": ["red"],
    "minecraft:operation": ["+=", "><"],
    "minecraft:scoreboard_slot": ["sidebar", "sidebar.team.red"],
    "minecraft:team_color": ["red", "dark_aqua"],
    "minecraft:hex_color": ["FF00AA"],
    "minecraft:time": ["10s", "1d", "20"],
    "minecraft:gamemode": ["creative", "spectator"],
    "minecraft:int_range": ["1..5", "3", "..2"],
    "minecraft:float_range": ["0.5..", "1..2.5"],
    "minecraft:entity_anchor": ["eyes", "feet"],
    "minecraft:swizzle": ["xz", "y"],
    "minecraft:uuid": ["f81d4fae-7dec-11d0-a765-00a0c91e6bf6"],
    "minecraft:heightmap": ["world_surface", "ocean_floor"],
    "minecraft:template_mirror": ["none", "front_back"],
    "minecraft:template_rotation": ["none", "clockwise_90"],
    "minecraft:item_slot": ["container.5", "weapon.mainhand"],
    "minecraft:item_slots": ["hotbar.*", "armor.head"],
    "minecraft:particle": ["minecraft:flame", "dust{color:[1.0,0.0,0.0],scale:1.0}"],
    "minecraft:swing_animation": ["whack"],
    "minecraft:context_int_provider": ["5"],
    "minecraft:context_float_provider": ["1.5"],
}

RESOURCE = {
    "minecraft:attribute": "minecraft:armor",
    "minecraft:damage_type": "minecraft:generic",
    "minecraft:enchantment": "minecraft:sharpness",
    "minecraft:entity_type": "minecraft:pig",
    "minecraft:mob_effect": "minecraft:speed",
    "minecraft:worldgen/biome": "minecraft:plains",
    "minecraft:point_of_interest_type": "minecraft:armorer",
}

INVALID = {
    "brigadier:bool": ["maybe"],
    "brigadier:integer": ["x", "1.5", "99999999999"],
    "brigadier:float": ["abc"],
    "brigadier:double": ["1..2"],
    "brigadier:long": ["1e5"],
    "brigadier:string": ['"unterminated'],
    "minecraft:entity": ["@e[foo=1]", "@q", "@e[type=pig,type=cow]", "@e[limit=0]", "@e[distance=-1]", "@e[tag=a"],
    "minecraft:block_pos": ["1 2", "^ 1 2", "~ ~ x"],
    "minecraft:vec3": ["1", "a b c"],
    "minecraft:block_state": ["stone[foo=bar]", "nosuch_block", "#minecraft:logs", "oak_stairs[facing=up]", "oak_stairs[facing=east"],
    "minecraft:block_predicate": ["#minecraft:nosuchtag", "stone[", "nosuch"],
    "minecraft:item_stack": ["nosuch_item", "stone[nosuch=1]", "stone[damage=1,damage=2]", "stone["],
    "minecraft:item_predicate": ["nosuch", "#minecraft:nosuch", "stone[nosuch]", "stone[damage=]"],
    "minecraft:component": ["{foo:1}", "[]"],
    "minecraft:nbt_compound_tag": ["{a:}", "[1]", "{a:1"],
    "minecraft:nbt_tag": ["{", "[B;1]"],
    "minecraft:nbt_path": ["a..b", "a[", "["],
    "minecraft:resource_location": ["Foo:Bar", "a:b:c"],
    "minecraft:resource": ["minecraft:nosuch"],
    "minecraft:resource_or_tag": ["#minecraft:nosuch", "minecraft:nosuch"],
    "minecraft:loot_table": ["minecraft:nosuch"],
    "minecraft:time": ["5x", "-1"],
    "minecraft:gamemode": ["god", "1"],
    "minecraft:int_range": ["5..1", "..", "a"],
    "minecraft:float_range": ["2..1"],
    "minecraft:entity_anchor": ["head"],
    "minecraft:swizzle": ["xx", "w"],
    "minecraft:uuid": ["not-a-uuid"],
    "minecraft:operation": ["**"],
    "minecraft:scoreboard_slot": ["nowhere"],
    "minecraft:team_color": ["reset", "pink"],
    "minecraft:hex_color": ["GG0000", "FFF"],
    "minecraft:item_slot": ["container.99", "hotbar.*"],
    "minecraft:item_slots": ["nosuch.slot"],
    "minecraft:particle": ["minecraft:nosuch"],
    "minecraft:heightmap": ["sky"],
    "minecraft:objective_criteria": [],
    "minecraft:angle": ["x"],
    "minecraft:rotation": ["1"],
    "minecraft:column_pos": ["1"],
}


def valid(node):
    p = node["parser"]
    props = node.get("properties", {})
    if p == "brigadier:integer":
        lo = props.get("min", 1)
        hi = props.get("max", lo + 10)
        return [str(lo), str(min(hi, lo + 3))]
    if p == "brigadier:string":
        return {"word": ["abc"], "phrase": ['"a b"', "abc"], "greedy": ["hello world"]}[props.get("type", "word")]
    if p == "minecraft:entity":
        single = props.get("amount") == "single"
        players = props.get("type") == "players"
        out = ["@s", "@p"] if single else ["@a", "@p"]
        if not players and not single:
            out.append("@e[type=minecraft:pig,limit=2,sort=nearest]")
        if not players and single:
            out.append("@n[type=!player]")
        return out
    if p == "minecraft:score_holder":
        return ["@s", "*", "#fake"] if props.get("amount") == "multiple" else ["@s", "#fake"]
    if p in ("minecraft:resource", "minecraft:resource_or_tag"):
        reg = props.get("registry")
        out = [RESOURCE.get(reg, "minecraft:plains")]
        if p == "minecraft:resource_or_tag" and reg == "minecraft:worldgen/biome":
            out.append("#minecraft:is_ocean")
        return out
    return VALID.get(p) or ["x"]


def invalid(node):
    p = node["parser"]
    if p == "minecraft:entity" and node.get("properties", {}).get("amount") == "single":
        return INVALID[p] + ["@e", "@a"]
    if p == "minecraft:entity" and node.get("properties", {}).get("type") == "players":
        return INVALID[p] + ["@e[type=pig]"]
    return INVALID.get(p, [])


def paths(root):
    """Executable paths (lists of (name, node)), not following redirects."""
    out = []

    def walk(node, acc, depth):
        if depth > 12 or len(out) > 200000:
            return
        if node.get("executable") and acc:
            out.append(list(acc))
        for name, child in node.get("children", {}).items():
            acc.append((name, child))
            walk(child, acc, depth + 1)
            acc.pop()

    walk(root, [], 0)
    return out


def render(path, pick):
    parts = []
    for name, node in path:
        if node["type"] == "literal":
            parts.append(name)
        else:
            parts.append(pick(node))
    return " ".join(parts)


def main():
    tree = json.load(open(sys.argv[1]))
    limit = int(sys.argv[3]) if len(sys.argv) > 3 else 6000
    lines = []
    seen = set()

    def add(line):
        if line not in seen:
            seen.add(line)
            lines.append(line)

    ps = paths(tree)
    rng.shuffle(ps)
    for path in ps:
        if len(lines) >= limit:
            break
        add(render(path, lambda n: rng.choice(valid(n))))
        args = [i for i, (_, n) in enumerate(path) if n["type"] == "argument" and invalid(n)]
        if args:
            k = rng.choice(args)
            add(render(path, lambda n, k=k, path=path: rng.choice(invalid(n)) if n is path[k][1] else valid(n)[0]))
        full = render(path, lambda n: valid(n)[0])
        if len(full) > 3:
            add(full[: rng.randrange(1, len(full))])
        lits = [i for i, (_, n) in enumerate(path) if n["type"] == "literal"]
        if len(lits) > 1:
            k = rng.choice(lits[1:])
            add(render([(nm + "x" if i == k else nm, n) for i, (nm, n) in enumerate(path)], lambda n: valid(n)[0]))
        add(full + " extra")
    # hand-picked edge cases
    for extra in [
        "", "nosuchcommand", "say", "execute", "execute run", "execute run ", "execute as @e run say hi",
        "execute as @a at @s if entity @e[distance=..5] run say near", "execute if score @s a matches 1..", "time set",
        "give @a diamond 99999", "tp @e[type=pig] ~ ~ ~", "kill @e[type=!player,limit=1,sort=random]",
        "scoreboard players operation @s a %= @s b", "data get storage foo:bar a.b[-1]", "minecraft:say hi",
        "execute store result score @s obj run time query daytime", "summon minecraft:pig ~ ~ ~ {NoAI:1b}",
        "tellraw @a {text:\"hi\",extra:[{selector:\"@s\"}]}", "help gamemode", "gamemode creative @a[gamemode=!creative]",
        "@e", "  say hi", "say  hi", "execute positioned 1 2 3 rotated 90 0 run tp @s ^ ^ ^5",
    ]:
        add(extra)
    json.dump(lines, open(sys.argv[2], "w"), indent=0)
    print(f"{len(lines)} lines from {len(ps)} executable paths")


if __name__ == "__main__":
    main()
