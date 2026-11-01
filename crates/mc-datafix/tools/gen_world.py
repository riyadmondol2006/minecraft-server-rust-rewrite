# Generate a small test world with an official (older) server: fixed seed, forceloaded chunks,
# containers with items, signs, entities, block entities, POI, a real player with inventory,
# scoreboard/bossbar/storage/world border. Development tool for mc-datafix verification.
#   python3 -I gen_world.py <version> <jar> <java> <port> <workdir>
import os, re, subprocess, sys, threading, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import mcbot

VERSION, JAR, JAVA, PORT, WORK = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4]), sys.argv[5]
PROTO = {'1.18.2': 758, '1.19.4': 762, '1.20.1': 763, '1.20.6': 766, '1.21.1': 767, '1.21.4': 769,
         '1.21.11': 774, '26.2': 776}[VERSION]
V = tuple(int(x) for x in VERSION.split('.'))
if V[0] == 1:
    V = V[1:]  # (18,2), (21,11)...
else:
    V = (100 + V[0] - 26 + 0, V[1] if len(V) > 1 else 0)  # 26.x sorts after 1.21.x
def ge(*v):
    return V >= v
OLD = not ge(20, 5)        # item stacks with "tag"
NEWTEXT = ge(21, 5)        # SNBT text components, equipment field
BOT = 'DatafixBot'

def jtext(s):              # text component literal in SNBT, version dependent
    if NEWTEXT:
        return s           # caller passes SNBT text (e.g. '"Bob"' or '{text:"x"}')
    return "'" + s.replace("'", "\\'") + "'"

def name(plain, color=None):
    if NEWTEXT:
        return '{text:"%s"%s}' % (plain, (',color:"%s"' % color) if color else '')
    j = '{"text":"%s"%s}' % (plain, (',"color":"%s"' % color) if color else '')
    return "'" + j + "'"

# ------------------------------------------------------------------ items (item arguments)
def items():
    """(item argument, count) pairs, rendered for this version."""
    out = []
    def add(old, comp, new=None, count=1, need=(0,)):
        if not ge(*need):
            return
        if OLD:
            s = old
        elif NEWTEXT and new is not None:
            s = new
        else:
            s = comp
        if s:
            out.append((s, count))
    ench_old = '{Damage:10,RepairCost:3,Unbreakable:1b,HideFlags:3,Enchantments:[{id:"minecraft:sharpness",lvl:5s},{id:"minecraft:sweeping",lvl:2s}],display:{Name:\'{"text":"Blade","color":"red","italic":false}\',Lore:[\'{"text":"line one"}\',\'"plain lore"\']}}'
    add('minecraft:diamond_sword' + ench_old,
        'minecraft:diamond_sword[damage=10,repair_cost=3,unbreakable={show_in_tooltip:false},enchantments={levels:{"minecraft:sharpness":5,"minecraft:sweeping_edge":2},show_in_tooltip:false},custom_name=\'{"text":"Blade","color":"red","italic":false}\',lore=[\'{"text":"line one"}\',\'"plain lore"\']]',
        'minecraft:diamond_sword[damage=10,repair_cost=3,unbreakable={},enchantments={"minecraft:sharpness":5,"minecraft:sweeping_edge":2},tooltip_display={hidden_components:["minecraft:enchantments","minecraft:unbreakable"]},custom_name={text:"Blade",color:"red",italic:false},lore=[{text:"line one"},"plain lore"]]')
    add('minecraft:written_book{title:"T",author:"A",generation:1,resolved:1b,pages:[\'{"text":"Page one","bold":true}\',\'"page two"\'],filtered_pages:{"1":\'"filtered"\'}}',
        'minecraft:written_book[written_book_content={title:{raw:"T"},author:"A",generation:1,resolved:1b,pages:[{raw:\'{"text":"Page one","bold":true}\'},{raw:\'"page two"\',filtered:\'"filtered"\'}]}]',
        'minecraft:written_book[written_book_content={title:{raw:"T"},author:"A",generation:1,resolved:1b,pages:[{raw:{text:"Page one",bold:true}},{raw:"page two",filtered:"filtered"}]}]')
    add('minecraft:writable_book{pages:["draft 1","draft 2"]}',
        'minecraft:writable_book[writable_book_content={pages:[{raw:"draft 1"},{raw:"draft 2"}]}]')
    add('minecraft:potion{Potion:"minecraft:strong_healing"}', 'minecraft:potion[potion_contents={potion:"minecraft:strong_healing"}]')
    add('minecraft:splash_potion{CustomPotionEffects:[{Id:1b,Amplifier:1b,Duration:200}],CustomPotionColor:65280}',
        'minecraft:splash_potion[potion_contents={custom_color:65280,custom_effects:[{id:"minecraft:speed",amplifier:1b,duration:200}]}]')
    add('minecraft:tipped_arrow{Potion:"minecraft:poison",CustomPotionColor:255}',
        'minecraft:tipped_arrow[potion_contents={potion:"minecraft:poison",custom_color:255}]', count=16)
    add('minecraft:enchanted_book{StoredEnchantments:[{id:"minecraft:mending",lvl:1s}]}',
        'minecraft:enchanted_book[stored_enchantments={levels:{"minecraft:mending":1}}]',
        'minecraft:enchanted_book[stored_enchantments={"minecraft:mending":1}]')
    add('minecraft:red_shulker_box{BlockEntityTag:{Items:[{Slot:0b,id:"minecraft:diamond",Count:5b},{Slot:1b,id:"minecraft:golden_apple",Count:2b,tag:{display:{Name:\'"Gapple"\'}}}]}}',
        'minecraft:red_shulker_box[container=[{slot:0,item:{id:"minecraft:diamond",count:5}},{slot:1,item:{id:"minecraft:golden_apple",count:2,components:{"minecraft:custom_name":\'"Gapple"\'}}}]]',
        'minecraft:red_shulker_box[container=[{slot:0,item:{id:"minecraft:diamond",count:5}},{slot:1,item:{id:"minecraft:golden_apple",count:2,components:{"minecraft:custom_name":"Gapple"}}}]]')
    add('minecraft:white_banner{BlockEntityTag:{Patterns:[{Pattern:"bs",Color:1},{Pattern:"cre",Color:15}]}}',
        'minecraft:white_banner[banner_patterns=[{pattern:"minecraft:stripe_bottom",color:"orange"},{pattern:"minecraft:creeper",color:"black"}]]')
    add('minecraft:player_head{SkullOwner:{Name:"Notch",Id:[I;1,2,3,4],Properties:{textures:[{Value:"e30="}]}}}',
        'minecraft:player_head[profile={name:"Notch",id:[I;1,2,3,4],properties:[{name:"textures",value:"e30="}]}]')
    add('minecraft:firework_rocket{Fireworks:{Flight:2b,Explosions:[{Type:1b,Colors:[I;16711680],FadeColors:[I;255],Trail:1b}]}}',
        'minecraft:firework_rocket[fireworks={flight_duration:2b,explosions:[{shape:"large_ball",colors:[I;16711680],fade_colors:[I;255],has_trail:1b}]}]', count=3)
    add('minecraft:leather_chestplate{display:{color:16711680}%s}' % (',Trim:{material:"minecraft:gold",pattern:"minecraft:coast"}' if ge(20) else ''),
        'minecraft:leather_chestplate[dyed_color={rgb:16711680},trim={material:"minecraft:gold",pattern:"minecraft:coast"}]',
        'minecraft:leather_chestplate[dyed_color=16711680,trim={material:"minecraft:gold",pattern:"minecraft:coast"}]')
    add('minecraft:suspicious_stew{Effects:[{EffectId:8,EffectDuration:100}]}',
        'minecraft:suspicious_stew[suspicious_stew_effects=[{id:"minecraft:jump_boost",duration:100}]]')
    add('minecraft:crossbow{Charged:1b,ChargedProjectiles:[{id:"minecraft:arrow",Count:1b}]}',
        'minecraft:crossbow[charged_projectiles=[{id:"minecraft:arrow",count:1}]]')
    add('minecraft:compass{LodestoneTracked:0b,LodestoneDimension:"minecraft:overworld",LodestonePos:{X:1,Y:64,Z:2}}',
        'minecraft:compass[lodestone_tracker={target:{dimension:"minecraft:overworld",pos:[I;1,64,2]},tracked:0b}]')
    add('minecraft:zombie_spawn_egg{EntityTag:{id:"minecraft:zombie",CustomName:\'"Zed"\'}}',
        'minecraft:zombie_spawn_egg[entity_data={id:"minecraft:zombie",CustomName:\'"Zed"\'}]',
        'minecraft:zombie_spawn_egg[entity_data={id:"minecraft:zombie",CustomName:"Zed"}]')
    add('minecraft:goat_horn{instrument:"minecraft:ponder_goat_horn"}', 'minecraft:goat_horn[instrument="minecraft:ponder_goat_horn"]', need=(19,))
    add('minecraft:axolotl_bucket{Variant:2,Age:0,Health:14f}', 'minecraft:axolotl_bucket[bucket_entity_data={Variant:2,Age:0,Health:14f}]',
        'minecraft:axolotl_bucket[bucket_entity_data={Age:0,Health:14f},axolotl/variant="gold"]')
    add('minecraft:tropical_fish_bucket{BucketVariantTag:65536}', 'minecraft:tropical_fish_bucket[bucket_entity_data={BucketVariantTag:65536}]',
        'minecraft:tropical_fish_bucket[tropical_fish/pattern="flopper"]')
    add('minecraft:armor_stand{EntityTag:{ShowArms:1b,Small:1b}}', 'minecraft:armor_stand[entity_data={id:"minecraft:armor_stand",ShowArms:1b,Small:1b}]')
    add('minecraft:iron_sword{CustomModelData:7,AttributeModifiers:[{AttributeName:"generic.attack_damage",Name:"boost",Amount:5.0d,Operation:0,UUID:[I;1,2,3,4],Slot:"mainhand"}]}',
        ('minecraft:iron_sword[custom_model_data=7,attribute_modifiers={modifiers:[{type:"minecraft:generic.attack_damage",uuid:[I;1,2,3,4],name:"boost",amount:5.0d,operation:"add_value",slot:"mainhand"}]}]' if not ge(21)
         else 'minecraft:iron_sword[custom_model_data=7,attribute_modifiers={modifiers:[{type:"minecraft:generic.attack_damage",id:"minecraft:boost",amount:5.0d,operation:"add_value",slot:"mainhand"}]}]' if not ge(21, 2)
         else 'minecraft:iron_sword[custom_model_data=7,attribute_modifiers={modifiers:[{type:"minecraft:attack_damage",id:"minecraft:boost",amount:5.0d,operation:"add_value",slot:"mainhand"}]}]' if not ge(21, 4)
         else 'minecraft:iron_sword[custom_model_data={floats:[7f]},attribute_modifiers={modifiers:[{type:"minecraft:attack_damage",id:"minecraft:boost",amount:5.0d,operation:"add_value",slot:"mainhand"}]}]'),
        'minecraft:iron_sword[custom_model_data={floats:[7f]},attribute_modifiers=[{type:"minecraft:attack_damage",id:"minecraft:boost",amount:5.0d,operation:"add_value",slot:"mainhand"}]]')
    add('minecraft:shield{BlockEntityTag:{Base:4,Patterns:[{Pattern:"mr",Color:3}]}}',
        'minecraft:shield[base_color="yellow",banner_patterns=[{pattern:"minecraft:rhombus",color:"light_blue"}]]')
    add('minecraft:name_tag{display:{Name:\'{"text":"Tagged"}\'}}', 'minecraft:name_tag[custom_name=\'{"text":"Tagged"}\']', 'minecraft:name_tag[custom_name={text:"Tagged"}]')
    add('minecraft:bee_nest{BlockEntityTag:{Bees:[{MinOccupationTicks:600,TicksInHive:0,EntityData:{id:"minecraft:bee"}}]},BlockStateTag:{honey_level:"3"}}',
        'minecraft:bee_nest[bees=[{min_ticks_in_hive:600,ticks_in_hive:0,entity_data:{id:"minecraft:bee"}}],block_state={honey_level:"3"}]')
    add('minecraft:cobblestone', 'minecraft:cobblestone', count=64)
    add('minecraft:filled_map{map:0,display:{MapColor:255}}', 'minecraft:filled_map[map_id=0,map_color=255]', '')
    add('minecraft:knowledge_book{Recipes:["minecraft:stone_bricks"]}', 'minecraft:knowledge_book[recipes=["minecraft:stone_bricks"]]')
    add('minecraft:elytra{Damage:100}', 'minecraft:elytra[damage=100]')
    add('minecraft:trident{Enchantments:[{id:"minecraft:loyalty",lvl:3s}]}', 'minecraft:trident[enchantments={levels:{"minecraft:loyalty":3}}]', 'minecraft:trident[enchantments={"minecraft:loyalty":3}]')
    add('minecraft:stone{CanPlaceOn:["minecraft:dirt"],CanDestroy:["minecraft:glass"],display:{Name:\'"Adventure"\'}}',
        'minecraft:stone[can_place_on={blocks:"minecraft:dirt"},can_break={blocks:"minecraft:glass"},custom_name=\'"Adventure"\']',
        'minecraft:stone[can_place_on={blocks:"minecraft:dirt"},can_break={blocks:"minecraft:glass"},custom_name="Adventure"]')
    add('minecraft:decorated_pot{BlockEntityTag:{sherds:["minecraft:angler_pottery_sherd","minecraft:brick","minecraft:brick","minecraft:brick"]}}',
        'minecraft:decorated_pot[pot_decorations=["minecraft:angler_pottery_sherd","minecraft:brick","minecraft:brick","minecraft:brick"]]', need=(20,))
    add('minecraft:chest{BlockEntityTag:{LootTable:"minecraft:chests/simple_dungeon",LootTableSeed:42L}}',
        'minecraft:chest[container_loot={loot_table:"minecraft:chests/simple_dungeon",seed:42L}]')
    add('minecraft:spawner{BlockEntityTag:{SpawnData:{entity:{id:"minecraft:spider"}}}}',
        'minecraft:spawner[block_entity_data={id:"minecraft:mob_spawner",SpawnData:{entity:{id:"minecraft:spider"}}}]')
    add('minecraft:music_disc_cat', 'minecraft:music_disc_cat')
    add('minecraft:tnt{BlockStateTag:{unstable:"true"}}', 'minecraft:tnt[block_state={unstable:"true"}]')
    add('minecraft:bundle{Items:[{id:"minecraft:apple",Count:3b}]}', 'minecraft:bundle[bundle_contents=[{id:"minecraft:apple",count:3}]]', need=(21, 2))
    add('', 'minecraft:mace[enchantments={levels:{"minecraft:density":2}}]', 'minecraft:mace[enchantments={"minecraft:density":2}]', need=(21,))
    add('', 'minecraft:ominous_bottle[ominous_bottle_amplifier=2]', need=(20, 5))
    add('minecraft:chain', 'minecraft:chain', need=(0,)) if not ge(21, 9) else None
    add('minecraft:grass', '', need=(0,)) if not ge(20, 3) else None
    add('minecraft:scute', '', need=(0,)) if not ge(20, 5) else None
    return out

ITEMS = items()

# ------------------------------------------------------------------ helpers
def it(id_, count=1, tag_old=None):
    """Item stack SNBT for use inside entity/block-entity NBT."""
    if OLD:
        return '{id:"%s",Count:%db%s}' % (id_, count, (',tag:' + tag_old) if tag_old else '')
    return '{id:"%s",count:%d}' % (id_, count)

def cmds_world():
    c = []
    c.append('gamerule doDaylightCycle false')
    c.append('gamerule doWeatherCycle false')
    c.append('gamerule keepInventory true')
    c.append('gamerule randomTickSpeed 0')
    c.append('gamerule doMobSpawning false')
    c.append('time set 6000')
    c.append('weather rain 999999')
    c.append('difficulty easy')
    c.append('worldborder center 5 7')
    c.append('worldborder set 30000 0' if ge(20) else 'worldborder set 30000')
    c.append('scoreboard objectives add kills dummy ' + ('{text:"Kills",color:"red"}' if NEWTEXT else '{"text":"Kills","color":"red"}'))
    c.append('scoreboard objectives add deaths deathCount')
    c.append('scoreboard players set Alice kills 5')
    c.append('scoreboard players set %s kills 3' % BOT)
    c.append('scoreboard objectives setdisplay sidebar kills')
    c.append('team add red ' + ('"Red Team"' if NEWTEXT else '{"text":"Red Team"}'))
    c.append('team modify red prefix ' + ('"[R] "' if NEWTEXT else '{"text":"[R] "}'))
    c.append('team modify red color red')
    c.append('team join red Alice')
    c.append('scoreboard objectives setdisplay sidebar.team.red deaths')
    c.append('bossbar add datafix:bar ' + ('{text:"Bar"}' if NEWTEXT else '{"text":"Bar"}'))
    c.append('bossbar set datafix:bar value 40')
    c.append('data merge storage datafix:store {a:1,b:"text",c:[1,2,3]}')
    c.append('forceload add -128 -128 127 127')
    c.append('execute in minecraft:the_nether run forceload add -32 -32 31 31')
    c.append('execute in minecraft:the_end run forceload add -32 -32 31 31')
    return c

def cmds_build():
    c = []
    c.append('fill -6 99 -6 30 99 30 minecraft:stone')
    c.append('fill -6 100 -6 30 110 30 minecraft:air')
    # chests filled through /item (each item its own command)
    for ci in range((len(ITEMS) + 26) // 27):
        x = ci * 2
        c.append('setblock %d 100 0 minecraft:chest' % x)
        for slot, (arg, n) in enumerate(ITEMS[ci * 27:(ci + 1) * 27]):
            c.append('item replace block %d 100 0 container.%d with %s %d' % (x, slot, arg, n))
    c.append('setblock 0 100 4 minecraft:barrel')
    c.append('item replace block 0 100 4 container.0 with minecraft:emerald 12')
    c.append('setblock 2 100 4 minecraft:red_shulker_box')
    c.append('item replace block 2 100 4 container.3 with %s 1' % ITEMS[0][0])
    c.append('setblock 4 100 4 minecraft:hopper')
    c.append('item replace block 4 100 4 container.1 with minecraft:iron_ingot 3')
    c.append('setblock 6 100 4 minecraft:dispenser')
    c.append('item replace block 6 100 4 container.4 with minecraft:arrow 20')
    c.append('setblock 8 100 4 minecraft:brewing_stand')
    c.append('item replace block 8 100 4 container.3 with minecraft:nether_wart 2')
    c.append('item replace block 8 100 4 container.0 with %s 1' % next(a for a, _ in ITEMS if 'strong_healing' in a))
    furnace_nbt = '{BurnTime:100s,CookTime:50s,CookTimeTotal:200s,RecipesUsed:{"minecraft:iron_ingot":2}}' if not ge(21, 4) else '{lit_time_remaining:100s,cooking_time_spent:50s,cooking_total_time:200s,lit_total_time:300s,RecipesUsed:{"minecraft:iron_ingot":2}}'
    c.append('setblock 10 100 4 minecraft:furnace[lit=true]' + furnace_nbt)
    c.append('item replace block 10 100 4 container.0 with minecraft:raw_iron 5')
    c.append('item replace block 10 100 4 container.1 with minecraft:coal 3')
    c.append('setblock 12 100 4 minecraft:blast_furnace')
    c.append('item replace block 12 100 4 container.2 with minecraft:iron_ingot 2')
    c.append('setblock 14 100 4 minecraft:smoker')
    camp = '{Items:[%s],CookingTimes:[I;10,0,0,0],CookingTotalTimes:[I;600,0,0,0]}' % (it('minecraft:beef').replace('{', '{Slot:0b,', 1))
    c.append('setblock 16 100 4 minecraft:campfire[lit=true]' + camp)
    if OLD:
        c.append('setblock 18 100 4 minecraft:jukebox[has_record=true]{RecordItem:%s}' % it('minecraft:music_disc_cat'))
    elif not ge(21):
        c.append('setblock 18 100 4 minecraft:jukebox[has_record=true]{RecordItem:%s}' % it('minecraft:music_disc_cat'))
    else:
        c.append('setblock 18 100 4 minecraft:jukebox[has_record=true]{RecordItem:%s,ticks_since_song_started:10L}' % it('minecraft:music_disc_cat'))
    book_old = '{title:"Lect",author:"A",pages:[\'{"text":"lectern page"}\']}'
    if OLD:
        c.append('setblock 20 100 4 minecraft:lectern[has_book=true]{Book:%s,Page:0}' % it('minecraft:written_book', 1, book_old))
    else:
        page = '{raw:{text:"lectern page"}}' if NEWTEXT else '{raw:\'{"text":"lectern page"}\'}'
        c.append('setblock 20 100 4 minecraft:lectern[has_book=true]{Book:{id:"minecraft:written_book",count:1,components:{"minecraft:written_book_content":{title:{raw:"Lect"},author:"A",pages:[%s]}}},Page:0}' % page)
    # signs
    if not ge(20):
        c.append('setblock 0 100 8 minecraft:oak_sign{Text1:\'{"text":"Hello","bold":true}\',Text2:\'"World"\',Text3:\'""\',Text4:\'{"translate":"block.minecraft.stone"}\',Color:"red",GlowingText:1b}')
        c.append('setblock 2 100 8 minecraft:birch_sign{Text1:\'"plain"\'}')
    elif not NEWTEXT:
        c.append('setblock 0 100 8 minecraft:oak_sign{is_waxed:1b,front_text:{messages:[\'{"text":"Hello","bold":true}\',\'"World"\',\'""\',\'{"translate":"block.minecraft.stone"}\'],color:"red",has_glowing_text:1b},back_text:{messages:[\'"Back"\',\'""\',\'""\',\'""\']}}')
        c.append('setblock 2 100 8 minecraft:oak_hanging_sign{front_text:{messages:[\'"Hanging"\',\'""\',\'""\',\'""\']}}')
        c.append('setblock 2 101 8 minecraft:oak_planks')
    else:
        c.append('setblock 0 100 8 minecraft:oak_sign{is_waxed:1b,front_text:{messages:[{text:"Hello",bold:true},"World","",{translate:"block.minecraft.stone"}],color:"red",has_glowing_text:1b},back_text:{messages:["Back","","",""]}}')
        c.append('setblock 2 101 8 minecraft:oak_planks')
        c.append('setblock 2 100 8 minecraft:oak_hanging_sign{front_text:{messages:["Hanging","","",""]}}')
    # banners, skulls
    if OLD:
        c.append('setblock 4 100 8 minecraft:white_banner{Patterns:[{Pattern:"bs",Color:1},{Pattern:"flo",Color:14}],CustomName:\'"My Banner"\'}')
        c.append('setblock 6 100 8 minecraft:player_head{SkullOwner:{Name:"Notch",Id:[I;1,2,3,4],Properties:{textures:[{Value:"e30="}]}}}')
    else:
        c.append('setblock 4 100 8 minecraft:white_banner{patterns:[{pattern:"minecraft:stripe_bottom",color:"orange"},{pattern:"minecraft:flower",color:"red"}],CustomName:%s}' % ('"My Banner"' if NEWTEXT else '\'"My Banner"\''))
        c.append('setblock 6 100 8 minecraft:player_head{profile:{name:"Notch",id:[I;1,2,3,4],properties:[{name:"textures",value:"e30="}]}}')
    # spawner, beehive, command block, beacon, misc
    sp_inner = '{id:"minecraft:skeleton",%s}' % ('HandItems:[%s,{}]' % it('minecraft:bow') if not NEWTEXT else 'equipment:{mainhand:%s}' % it('minecraft:bow'))
    c.append('setblock 8 100 8 minecraft:spawner{SpawnData:{entity:%s},SpawnPotentials:[{weight:1,data:{entity:{id:"minecraft:zombie"}}}],Delay:20s}' % sp_inner)
    if OLD:
        c.append('setblock 10 100 8 minecraft:beehive{Bees:[{EntityData:{id:"minecraft:bee",CustomName:\'"Buzz"\'},MinOccupationTicks:600,TicksInHive:0}],FlowerPos:{X:1,Y:2,Z:3}}')
    else:
        c.append('setblock 10 100 8 minecraft:beehive{bees:[{entity_data:{id:"minecraft:bee",CustomName:%s},min_ticks_in_hive:600,ticks_in_hive:0}],flower_pos:[I;1,2,3]}' % ('"Buzz"' if NEWTEXT else '\'"Buzz"\''))
    c.append('setblock 12 100 8 minecraft:command_block{Command:"say hi",CustomName:%s,LastOutput:%s,TrackOutput:1b}' % (name('CB'), name('out')))
    if not ge(20, 2):
        c.append('setblock 14 100 8 minecraft:beacon{Primary:1,Secondary:10,Levels:0,CustomName:%s}' % name('Beacon'))
    else:
        c.append('setblock 14 100 8 minecraft:beacon{primary_effect:"minecraft:speed",secondary_effect:"minecraft:regeneration",Levels:0}')
    c.append('setblock 16 100 8 minecraft:enchanting_table{CustomName:%s}' % name('Ench'))
    c.append('setblock 18 100 8 minecraft:conduit')
    c.append('setblock 20 100 8 minecraft:bell')
    c.append('setblock 22 100 8 minecraft:lodestone')
    c.append('setblock 24 100 8 minecraft:end_gateway' + ('{Age:10L,ExitPortal:{X:10,Y:70,Z:10},ExactTeleport:1b}' if OLD else '{Age:10L,exit_portal:[I;10,70,10],ExactTeleport:1b}'))
    c.append('setblock 26 100 8 minecraft:structure_block{name:"datafix:s",mode:"SAVE",sizeX:2,sizeY:2,sizeZ:2}')
    c.append('setblock 0 100 12 minecraft:trapped_chest')
    c.append('item replace block 0 100 12 container.0 with minecraft:redstone 9')
    c.append('setblock 2 100 12 minecraft:ender_chest')
    c.append('setblock 4 100 12 minecraft:dropper')
    c.append('setblock 6 100 12 minecraft:daylight_detector')
    c.append('setblock 8 100 12 minecraft:comparator')
    c.append('setblock 10 100 12 minecraft:red_bed[part=foot,facing=south]')
    c.append('setblock 10 100 13 minecraft:red_bed[part=head,facing=south]')
    c.append('setblock 12 100 12 minecraft:cartography_table')
    c.append('setblock 14 100 12 minecraft:composter[level=3]')
    c.append('setblock 16 100 12 minecraft:lightning_rod')
    c.append('setblock 18 100 12 minecraft:sculk_sensor' if ge(19) else 'setblock 18 100 12 minecraft:sculk_sensor')
    c.append('setblock 20 100 12 minecraft:%s' % ('chain' if not ge(21, 9) else 'iron_chain'))
    c.append('setblock 22 100 12 minecraft:%s' % ('grass' if not ge(20, 3) else 'short_grass'))
    c.append('setblock 22 99 12 minecraft:grass_block')
    c.append('setblock 24 100 12 minecraft:oak_stairs[facing=east,half=top]')
    c.append('setblock 26 100 12 minecraft:water')
    if ge(19):
        c.append('setblock 0 100 16 minecraft:sculk_shrieker[can_summon=true]')
        c.append('setblock 2 100 16 minecraft:sculk_catalyst')
    if ge(20):
        c.append('setblock 4 100 16 minecraft:decorated_pot{sherds:["minecraft:angler_pottery_sherd","minecraft:brick","minecraft:arms_up_pottery_sherd","minecraft:brick"]%s}' % ('' if OLD else ',item:{id:"minecraft:diamond",count:2}'))
        c.append('setblock 6 100 16 minecraft:chiseled_bookshelf[slot_0_occupied=true]')
        c.append('item replace block 6 100 16 container.0 with minecraft:book 1')
        c.append('setblock 8 99 16 minecraft:suspicious_sand{item:%s}' % it('minecraft:emerald'))
        c.append('setblock 10 100 16 minecraft:calibrated_sculk_sensor')
    if ge(21):
        c.append('setblock 12 100 16 minecraft:crafter')
        c.append('item replace block 12 100 16 container.0 with minecraft:oak_planks 4')
        c.append('setblock 14 100 16 minecraft:trial_spawner')
        c.append('setblock 16 100 16 minecraft:vault')
    if ge(21, 4):
        c.append('setblock 18 100 16 minecraft:creaking_heart[%s]' % ('active=true' if not ge(21, 5) else 'creaking_heart_state=awake'))
        c.append('setblock 18 101 16 minecraft:pale_oak_log')
        c.append('setblock 18 99 16 minecraft:pale_oak_log')
    if ge(21, 9):
        c.append('setblock 20 100 16 minecraft:oak_shelf')
        c.append('item replace block 20 100 16 container.0 with minecraft:apple 2')
        c.append('setblock 22 100 16 minecraft:copper_golem_statue')
    return c

def cmds_entities():
    c = []
    s = lambda e, x, z, nbt: c.append('summon minecraft:%s %d 101 %d %s' % (e, x, z, nbt))
    base = 'NoAI:1b,PersistenceRequired:1b,Silent:1b'
    if OLD:
        offer_sell = it('minecraft:enchanted_book', 1, '{StoredEnchantments:[{id:"minecraft:mending",lvl:1s}]}')
    elif NEWTEXT:
        offer_sell = '{id:"minecraft:enchanted_book",count:1,components:{"minecraft:stored_enchantments":{"minecraft:mending":1}}}'
    else:
        offer_sell = '{id:"minecraft:enchanted_book",count:1,components:{"minecraft:stored_enchantments":{levels:{"minecraft:mending":1}}}}'
    s('villager', 2, 20, '{%s,CustomName:%s,VillagerData:{profession:"minecraft:librarian",level:2,type:"minecraft:plains"},Xp:10,Offers:{Recipes:[{buy:%s,buyB:%s,sell:%s,maxUses:12,uses:1,xp:5,priceMultiplier:0.2f,specialPrice:0,demand:0,rewardExp:1b}]},Inventory:[%s]}'
      % (base, name('Bob'), it('minecraft:emerald', 5), it('minecraft:book'), offer_sell, it('minecraft:wheat', 3)))
    s('zombie_villager', 4, 20, '{%s,VillagerData:{profession:"minecraft:farmer",level:1,type:"minecraft:desert"}}' % base)
    if not NEWTEXT:
        stand = '{ShowArms:1b,ArmorItems:[%s,{},{},%s],HandItems:[%s,{}],Pose:{Head:[10f,0f,0f]},CustomName:%s,CustomNameVisible:1b}' % (
            it('minecraft:diamond_boots'), it('minecraft:carved_pumpkin'),
            it('minecraft:iron_sword', 1, '{Enchantments:[{id:"minecraft:sharpness",lvl:1s}]}') if OLD else '{id:"minecraft:iron_sword",count:1,components:{"minecraft:enchantments":{levels:{"minecraft:sharpness":1}}}}',
            name('Stand'))
        zomb = '{%s,HandItems:[%s,{}],ArmorItems:[{},{},{},%s],HandDropChances:[0.5f,0.085f],ArmorDropChances:[0.085f,0.085f,0.085f,1f]}' % (base, it('minecraft:iron_shovel'), it('minecraft:leather_helmet'))
    else:
        stand = '{ShowArms:1b,equipment:{feet:%s,head:%s,mainhand:{id:"minecraft:iron_sword",count:1,components:{"minecraft:enchantments":{"minecraft:sharpness":1}}}},Pose:{Head:[10f,0f,0f]},CustomName:%s,CustomNameVisible:1b}' % (
            it('minecraft:diamond_boots'), it('minecraft:carved_pumpkin'), name('Stand'))
        zomb = '{%s,equipment:{mainhand:%s,head:%s},drop_chances:{mainhand:0.5f,head:1f}}' % (base, it('minecraft:iron_shovel'), it('minecraft:leather_helmet'))
    s('armor_stand', 6, 20, stand)
    s('zombie', 8, 20, zomb)
    s('item_frame', 10, 20, '{Facing:1b,Item:%s,ItemRotation:2b}' % it('minecraft:compass'))
    s('glow_item_frame', 12, 20, '{Facing:1b,Item:%s}' % it('minecraft:filled_map'))
    c.append('setblock 14 101 18 minecraft:stone')
    c.append('summon minecraft:painting 14 101 19 {facing:0b,%s}' % ('Motive:"minecraft:kebab",Facing:0b' if not ge(19) else 'variant:"minecraft:kebab",facing:0b'))
    if OLD:
        s('horse', 16, 20, '{%s,Tame:1b,Variant:513,SaddleItem:%s,ArmorItem:%s}' % (base, it('minecraft:saddle'), it('minecraft:iron_horse_armor')))
        s('llama', 18, 20, '{%s,Tame:1b,ChestedHorse:1b,Strength:3,DecorItem:%s,Items:[{Slot:2b,id:"minecraft:apple",Count:5b}]}' % (base, it('minecraft:red_carpet')))
    elif not NEWTEXT:
        s('horse', 16, 20, '{%s,Tame:1b,Variant:513,SaddleItem:%s,body_armor_item:%s}' % (base, it('minecraft:saddle'), it('minecraft:iron_horse_armor')))
        s('llama', 18, 20, '{%s,Tame:1b,ChestedHorse:1b,Strength:3,body_armor_item:%s,Items:[{Slot:%db,id:"minecraft:apple",count:5}]}' % (base, it('minecraft:red_carpet'), 0 if ge(20, 5) else 2))
    else:
        s('horse', 16, 20, '{%s,Tame:1b,Variant:513,equipment:{saddle:%s,body:%s}}' % (base, it('minecraft:saddle'), it('minecraft:iron_horse_armor')))
        s('llama', 18, 20, '{%s,Tame:1b,ChestedHorse:1b,Strength:3,equipment:{body:%s},Items:[{Slot:0b,id:"minecraft:apple",count:5}]}' % (base, it('minecraft:red_carpet')))
    s('cat', 20, 20, '{%s,%s}' % (base, 'CatType:3' if not ge(19) else 'variant:"minecraft:siamese"'))
    s('wolf', 22, 20, '{%s,CollarColor:4b,Health:8f}' % base)
    s('axolotl', 24, 20, '{%s,Variant:1}' % base)
    s('chest_minecart', 0, 24, '{Items:[%s]}' % it('minecraft:gold_ingot', 7).replace('{', '{Slot:0b,', 1))
    s('item', 2, 24, '{Item:%s,PickupDelay:32767s,Age:-32768s}' % it('minecraft:diamond', 3))
    if not ge(21, 2):
        s('boat', 4, 24, '{Type:"spruce"}')
        if ge(19):
            s('chest_boat', 6, 24, '{Type:"birch",Items:[%s]}' % it('minecraft:stick', 2).replace('{', '{Slot:0b,', 1))
    else:
        s('spruce_boat', 4, 24, '{}')
        s('birch_chest_boat', 6, 24, '{Items:[%s]}' % it('minecraft:stick', 2).replace('{', '{Slot:0b,', 1))
    if OLD:
        s('area_effect_cloud', 8, 24, '{Potion:"minecraft:regeneration",Duration:2000000,Radius:2f,Particle:"entity_effect"}')
    else:
        s('area_effect_cloud', 8, 24, '{potion_contents:{potion:"minecraft:regeneration"},Duration:2000000,Radius:2f}')
    s('shulker', 10, 24, '{%s,Color:5b}' % base)
    attrs_old = 'Attributes:[{Name:"generic.max_health",Base:30d,Modifiers:[{Name:"m",Amount:2d,Operation:0,UUID:[I;5,6,7,8]}]}]'
    if not ge(20, 2):
        s('skeleton', 12, 24, '{%s,%s,ActiveEffects:[{Id:1b,Amplifier:1b,Duration:999999,ShowParticles:0b}]}' % (base, attrs_old))
    elif OLD:
        s('skeleton', 12, 24, '{%s,%s,active_effects:[{id:"minecraft:speed",amplifier:1b,duration:999999,show_particles:0b}]}' % (base, attrs_old))
    elif not ge(21):
        s('skeleton', 12, 24, '{%s,attributes:[{id:"minecraft:generic.max_health",base:30d,modifiers:[{uuid:[I;5,6,7,8],name:"m",amount:2d,operation:"add_value"}]}],active_effects:[{id:"minecraft:speed",amplifier:1b,duration:999999,show_particles:0b}]}' % base)
    else:
        attr = 'minecraft:generic.max_health' if not ge(21, 2) else 'minecraft:max_health'
        s('skeleton', 12, 24, '{%s,attributes:[{id:"%s",base:30d,modifiers:[{id:"minecraft:m",amount:2d,operation:"add_value"}]}],active_effects:[{id:"minecraft:speed",amplifier:1b,duration:999999,show_particles:0b}]}' % (base, attr))
    s('falling_block', 14, 24, '{%s:{Name:"minecraft:sand"},NoGravity:1b,Time:-2147483648}' % 'BlockState')
    s('bee', 16, 24, '{%s}' % base)
    s('fox', 18, 24, '{%s,Type:"snow"}' % base)
    s('piglin', 20, 24, '{%s,Inventory:[%s]}' % (base, it('minecraft:gold_ingot', 2)))
    s('tropical_fish', 22, 24, '{%s,Variant:65536}' % base)
    s('salmon', 24, 24, '{%s}' % base)
    s('tnt_minecart', 26, 24, '{TNTFuse:-1}' if not ge(21, 4) else '{fuse:-1}')
    s('command_block_minecart', 0, 28, '{Command:"say mc",LastOutput:%s}' % name('o'))
    s('spawner_minecart', 2, 28, '{SpawnData:{entity:{id:"minecraft:pig"}}}')
    s('end_crystal', 4, 28, '{ShowBottom:0b}')
    s('experience_orb', 6, 28, '{Value:10s,Age:-30000s}')
    s('goat', 8, 28, '{%s,IsScreamingGoat:1b}' % base)
    s('parrot', 10, 28, '{%s,Variant:2}' % base)
    s('panda', 12, 28, '{%s,MainGene:"lazy",HiddenGene:"worried"}' % base)
    s('rabbit', 14, 28, '{%s,RabbitType:3}' % base)
    s('sheep', 16, 28, '{%s,Color:3b,Sheared:1b}' % base)
    s('mooshroom', 18, 28, '{%s,Type:"brown"}' % base)
    s('snow_golem', 20, 28, '{%s,Pumpkin:0b}' % base)
    s('iron_golem', 22, 28, '{%s,PlayerCreated:1b}' % base)
    s('spectral_arrow', 24, 28, '{NoGravity:1b,life:-32768s,pickup:1b}')
    s('arrow', 26, 28, '{NoGravity:1b,life:-32768s,pickup:1b%s}' % ('' if OLD else ',item:{id:"minecraft:tipped_arrow",count:1}'))
    if ge(19):
        s('frog', 0, 32, '{%s,variant:"minecraft:warm"}' % base)
        s('allay', 2, 32, '{%s}' % base)
        s('warden', 4, 32, '{%s}' % base)
    if ge(19, 4):
        txt = '{text:"Hello display"}' if NEWTEXT else '\'{"text":"Hello display"}\''
        s('text_display', 6, 32, '{text:%s}' % txt)
        s('item_display', 8, 32, '{item:%s}' % it('minecraft:diamond'))
        s('block_display', 10, 32, '{block_state:{Name:"minecraft:oak_stairs",Properties:{facing:"east"}}}')
        s('interaction', 12, 32, '{width:2f,height:1f}')
    if ge(20):
        s('camel', 14, 32, '{%s}' % base)
        s('sniffer', 16, 32, '{%s}' % base)
    if ge(20, 5):
        s('armadillo', 18, 32, '{%s}' % base)
        s('bogged', 20, 32, '{%s}' % base)
        s('breeze', 22, 32, '{%s}' % base)
        s('ominous_item_spawner', 24, 32, '{item:%s,spawn_item_after_ticks:2000000L}' % it('minecraft:diamond'))
    if ge(21, 4):
        s('creaking', 26, 32, '{%s}' % base)
    if ge(21, 6):
        s('happy_ghast', 0, 36, '{%s}' % base)
    if ge(21, 9):
        s('copper_golem', 2, 36, '{%s}' % base)
        s('mannequin', 4, 36, '{}')
    if ge(21, 11):
        s('nautilus', 6, 36, '{%s}' % base)
    c.append('summon minecraft:zombie 8 101 36 {%s,Passengers:[{id:"minecraft:chicken",NoAI:1b}]}' % base)
    return c

def cmds_player():
    p = BOT
    c = ['gamemode creative ' + p, 'tp %s 3 101 3' % p, 'spawnpoint %s 3 101 3' % p,
         'xp add %s 30 levels' % p, 'effect give %s minecraft:night_vision 999999 0 true' % p,
         'recipe give %s *' % p, 'advancement grant %s only minecraft:story/root' % p,
         'advancement grant %s only minecraft:adventure/adventuring_time minecraft:plains' % p]
    for i, (arg, n) in enumerate(ITEMS[:27]):
        c.append('item replace entity %s container.%d with %s %d' % (p, i + 9, arg, n))
    c.append('item replace entity %s hotbar.0 with %s 1' % (p, ITEMS[0][0]))
    c.append('item replace entity %s armor.head with minecraft:diamond_helmet 1' % p)
    c.append('item replace entity %s weapon.offhand with minecraft:shield 1' % p)
    c.append('item replace entity %s enderchest.0 with %s 1' % (p, ITEMS[1][0]))
    c.append('item replace entity %s enderchest.5 with minecraft:ender_pearl 16' % p)
    c.append('team join red ' + p)
    c.append('scoreboard players set %s deaths 2' % p)
    return c

# ------------------------------------------------------------------ server driver
class Server:
    def __init__(self):
        self.lines = []
        self.cv = threading.Condition()
        self.p = subprocess.Popen([JAVA, '-Xmx1500M', '-XX:ActiveProcessorCount=4', '-jar', JAR, 'nogui'],
                                  cwd=WORK, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                  text=True, bufsize=1)
        self.log = open(os.path.join(WORK, 'gen.log'), 'w')
        threading.Thread(target=self.reader, daemon=True).start()

    def reader(self):
        for line in self.p.stdout:
            self.log.write(line); self.log.flush()
            with self.cv:
                self.lines.append(line)
                self.cv.notify_all()

    def wait_for(self, pattern, start=0, timeout=600):
        rx = re.compile(pattern)
        end = time.time() + timeout
        with self.cv:
            while True:
                for i in range(start, len(self.lines)):
                    if rx.search(self.lines[i]):
                        return i
                if time.time() > end or self.p.poll() is not None:
                    raise RuntimeError('timeout waiting for %r' % pattern)
                self.cv.wait(1)

    def cmd(self, s):
        self.p.stdin.write(s + '\n'); self.p.stdin.flush()

    def mark(self):
        with self.cv:
            return len(self.lines)

def main():
    os.makedirs(WORK, exist_ok=True)
    open(os.path.join(WORK, 'eula.txt'), 'w').write('eula=true\n')
    open(os.path.join(WORK, 'server.properties'), 'w').write('\n'.join([
        'server-port=%d' % PORT, 'online-mode=false', 'level-seed=8675309', 'level-name=world',
        'spawn-protection=0', 'view-distance=4', 'simulation-distance=4', 'enable-command-block=true',
        'max-tick-time=-1', 'gamemode=creative', 'spawn-monsters=true', 'motd=datafix', 'sync-chunk-writes=true',
        'enable-rcon=false', 'enable-query=false', 'management-server-enabled=false']) + '\n')
    srv = Server()
    try:
        srv.wait_for(r'Done \(')
        for cset in (cmds_world(), cmds_build(), cmds_entities()):
            for cmd in cset:
                srv.cmd(cmd)
            time.sleep(1)
        m = srv.mark()
        srv.cmd('save-all flush')
        srv.wait_for(r'Saved the game', m, 900)
        bot = mcbot.Bot('127.0.0.1', PORT, PROTO, BOT)
        bot.connect()
        srv.wait_for(BOT + r' joined the game')
        time.sleep(2)
        for cmd in cmds_player():
            srv.cmd(cmd)
        time.sleep(3)
        m = srv.mark()
        srv.cmd('save-all flush')
        srv.wait_for(r'Saved the game', m, 600)
        bot.close()
        srv.wait_for(BOT + r' (left the game|lost connection)', m, 60)
        time.sleep(1)
        m = srv.mark()
        srv.cmd('stop')
        srv.p.wait(timeout=300)
    finally:
        if srv.p.poll() is None:
            srv.p.kill()
            srv.p.wait()
    errors = [l for l in srv.lines if re.search(r'Unknown|Incorrect|Expected|Invalid|Failed|ERROR|error', l)]
    print('%s: %d log lines, %d error-like lines' % (VERSION, len(srv.lines), len(errors)))
    for e in errors[:80]:
        print('  ' + e.rstrip())

main()
