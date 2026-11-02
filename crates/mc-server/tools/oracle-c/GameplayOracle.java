// Dev-only differential oracle for agent C (loot, recipes): runs the user's official 26.3 server
// in-process (like tools/java-extractor/src/Oracle.java), evaluates specs with vanilla code and
// writes JSON results. Never shipped; outputs go to run/gameplay-c/.
//
//   GameplayOracle dump-ids <out.json>
//   GameplayOracle loot <spec.json> <out.json>
//   GameplayOracle craft <spec.json> <out.json>
//   GameplayOracle commands <lines.json> <out.json>   (parse + finishParsing validation as console)
//   GameplayOracle tree <out.json>   (the live dispatcher tree in Brigadier child order)
//   GameplayOracle menus <spec.json> <out.json>   (anvil / enchanting table / grindstone results)
//   GameplayOracle decode-recipes <payload.bin> <out.json>   (decode mcrs's UpdateRecipes, compare)
//   GameplayOracle decode-recipe-book <payload.bin> <out.json>   (decode mcrs's RecipeBookAdd with
//       every recipe display, compare each entry with the server's RecipeManager display by id)
import java.nio.file.*;
import java.util.*;
import java.net.Proxy;
import java.util.concurrent.*;
import com.google.gson.*;
import com.mojang.authlib.GameProfile;
import com.mojang.serialization.*;
import com.mojang.authlib.services.MinecraftServicesDiscoveryService;
import net.minecraft.server.*;
import net.minecraft.server.dedicated.*;
import net.minecraft.server.level.*;
import net.minecraft.server.notifications.NotificationManager;
import net.minecraft.server.packs.repository.*;
import net.minecraft.world.level.storage.*;
import net.minecraft.world.level.storage.loot.*;
import net.minecraft.world.level.storage.loot.parameters.*;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.crafting.*;
import net.minecraft.world.entity.*;
import net.minecraft.world.phys.Vec3;
import net.minecraft.core.registries.*;
import net.minecraft.core.*;
import net.minecraft.resources.*;
import net.minecraft.nbt.*;
import net.minecraft.util.datafix.DataFixers;
import net.minecraft.commands.arguments.blocks.BlockStateParser;
import net.minecraft.server.level.ClientInformation;

public final class GameplayOracle {
  static final Gson GSON = new GsonBuilder().disableHtmlEscaping().create();

  static Object invokeMain(String name, Object... args) {
    try {
      var m = Arrays.stream(Main.class.getDeclaredMethods()).filter(x -> x.getName().equals(name)).findFirst().orElseThrow();
      m.setAccessible(true);
      return m.invoke(null, args);
    } catch (Exception e) { throw new RuntimeException(e); }
  }

  public static void main(String[] args) throws Exception {
    net.minecraft.SharedConstants.tryDetectVersion();
    net.minecraft.server.Bootstrap.bootStrap();
    String cmd = args[0];
    int port = Integer.getInteger("mcrs.oraclePort", 25840);
    var props = new Properties();
    props.setProperty("online-mode", "false");
    props.setProperty("server-port", Integer.toString(port));
    props.setProperty("server-ip", "127.0.0.1");
    props.setProperty("level-seed", "12345");
    props.setProperty("level-type", "minecraft:flat");
    props.setProperty("view-distance", "2");
    props.setProperty("simulation-distance", "2");
    props.setProperty("management-server-enabled", "false");
    props.setProperty("max-tick-time", "-1");
    try (var w = Files.newOutputStream(Path.of("server.properties"))) { props.store(w, "GameplayOracle"); }
    var settings = new DedicatedServerSettings(Path.of("server.properties"));
    var access = LevelStorageSource.createDefault(Path.of(".")).validateAndCreateAccess("world");
    var packs = ServerPacksSource.createPackRepository(access);
    var config = (WorldLoader.InitConfig) invokeMain("loadOrCreateConfig", settings.getProperties(), null, false, packs);
    WorldStem stem = WorldLoader.load(config, ctx -> {
      @SuppressWarnings("unchecked") var r = (WorldLoader.DataLoadOutput<LevelDataAndDimensions.WorldDataAndGenSettings>) invokeMain("createNewWorldData", settings, ctx, ctx.datapackDimensions().lookupOrThrow(Registries.LEVEL_STEM), false, false);
      return r;
    }, WorldStem::new, ForkJoinPool.commonPool(), Runnable::run).get();
    stem.worldDataAndGenSettings().data().overworldData().setInitialized(true);
    var notifications = new NotificationManager();
    var services = Services.create(MinecraftServicesDiscoveryService.create(Proxy.NO_PROXY), Path.of(".").toFile());
    var done = new CompletableFuture<Void>();
    var server = MinecraftServer.spin(thread -> new DedicatedServer(thread, access, packs, stem, Optional.empty(), settings, DataFixers.getDataFixer(), services, null, notifications) {
      @Override protected boolean initServer() throws java.io.IOException {
        notifications.setServer(this);
        try {
          if (!super.initServer()) throw new IllegalStateException("server initialization failed");
          run(this, args);
          done.complete(null);
        } catch (Throwable e) { done.completeExceptionally(e); }
        finally { halt(false); }
        return true;
      }
    });
    try { done.get(30, TimeUnit.MINUTES); } finally { server.halt(true); }
    System.exit(0);
  }

  static void run(MinecraftServer server, String[] args) throws Exception {
    switch (args[0]) {
      case "dump-ids" -> dumpIds(server, Path.of(args[1]));
      case "loot" -> loot(server, Path.of(args[1]), Path.of(args[2]));
      case "craft" -> craft(server, Path.of(args[1]), Path.of(args[2]));
      case "commands" -> commands(server, Path.of(args[1]), Path.of(args[2]));
      case "menus" -> menus(server, Path.of(args[1]), Path.of(args[2]));
      case "decode-recipes" -> decodeRecipes(server, Path.of(args[1]), Path.of(args[2]));
      case "decode-advancements" -> decodeAdvancements(server, Path.of(args[1]), Path.of(args[2]));
      case "decode-recipe-book" -> decodeRecipeBook(server, Path.of(args[1]), Path.of(args[2]));
      case "tree" -> Files.writeString(Path.of(args[1]), GSON.toJson(net.minecraft.commands.synchronization.ArgumentUtils.serializeNodeToJson(server.getCommands().getDispatcher(), server.getCommands().getDispatcher().getRoot())));
      default -> throw new IllegalArgumentException("unknown command " + args[0]);
    }
  }

  static void dumpIds(MinecraftServer server, Path out) throws Exception {
    var root = new JsonObject();
    var blocks = new JsonObject();
    for (var b : BuiltInRegistries.BLOCK) {
      var id = BuiltInRegistries.BLOCK.getKey(b).toString();
      var t = b.getLootTable();
      blocks.add(id, t.isPresent() ? new JsonPrimitive(t.get().identifier().toString()) : JsonNull.INSTANCE);
    }
    var entities = new JsonObject();
    for (var e : BuiltInRegistries.ENTITY_TYPE) {
      var id = BuiltInRegistries.ENTITY_TYPE.getKey(e).toString();
      var t = e.getDefaultLootTable();
      entities.add(id, t.isPresent() ? new JsonPrimitive(t.get().identifier().toString()) : JsonNull.INSTANCE);
    }
    root.add("blocks", blocks);
    root.add("entities", entities);
    Files.writeString(out, GSON.toJson(root));
  }

  static ItemStack item(MinecraftServer server, JsonElement j) {
    if (j == null || j.isJsonNull()) return ItemStack.EMPTY;
    if (j.isJsonObject() && j.getAsJsonObject().has("count") && j.getAsJsonObject().get("count").getAsInt() == 0) return ItemStack.EMPTY;
    var ops = server.registryAccess().createSerializationContext(JsonOps.INSTANCE);
    return ItemStack.CODEC.parse(ops, j).getOrThrow(msg -> new IllegalArgumentException("bad item " + j + ": " + msg));
  }

  static String snbt(MinecraftServer server, ItemStack s) {
    if (s.isEmpty()) return null;
    var ops = server.registryAccess().createSerializationContext(NbtOps.INSTANCE);
    Tag t = ItemStack.CODEC.encodeStart(ops, s).getOrThrow();
    return t.toString();
  }

  static void loot(MinecraftServer server, Path specFile, Path out) throws Exception {
    var spec = JsonParser.parseString(Files.readString(specFile)).getAsJsonArray();
    ServerLevel level = server.overworld();
    var result = new JsonArray();
    var players = new HashMap<String, ServerPlayer>();
    for (var e : spec) {
      var c = e.getAsJsonObject();
      var key = ResourceKey.create(Registries.LOOT_TABLE, Identifier.parse(c.get("table").getAsString()));
      LootTable table = server.reloadableRegistries().getLootTable(key);
      var b = new LootParams.Builder(level);
      String entityNbt = null;
      Vec3 origin = new Vec3(0.5, 100.5, 0.5);
      if (c.has("origin")) { var o = c.getAsJsonArray("origin"); origin = new Vec3(o.get(0).getAsDouble(), o.get(1).getAsDouble(), o.get(2).getAsDouble()); }
      b.withParameter(LootContextParams.ORIGIN, origin);
      if (c.has("tool")) b.withParameter(LootContextParams.TOOL, item(server, c.get("tool")));
      if (c.has("block_state")) {
        BlockState st = BlockStateParser.parseForBlock(level.registryAccess().lookupOrThrow(Registries.BLOCK), c.get("block_state").getAsString(), false).blockState();
        b.withParameter(LootContextParams.BLOCK_STATE, st);
      }
      if (c.has("explosion_radius")) b.withParameter(LootContextParams.EXPLOSION_RADIUS, c.get("explosion_radius").getAsFloat());
      if (c.has("luck")) b.withLuck(c.get("luck").getAsFloat());
      if (c.has("this_entity")) {
        var te = c.getAsJsonObject("this_entity");
        var type = BuiltInRegistries.ENTITY_TYPE.getValue(Identifier.parse(te.get("type").getAsString()));
        Entity ent = type.create(level, EntitySpawnReason.COMMAND);
        if (ent == null) throw new IllegalArgumentException("cannot create " + te);
        if (te.has("nbt")) {
          CompoundTag tag = TagParser.parseCompoundFully(te.get("nbt").getAsString());
          var in = net.minecraft.world.level.storage.TagValueInput.create(net.minecraft.util.ProblemReporter.DISCARDING, level.registryAccess(), tag);
          ent.load(in);
        }
        ent.setPos(origin);
        if (te.has("fire_ticks")) ent.setRemainingFireTicks(te.get("fire_ticks").getAsInt());
        b.withParameter(LootContextParams.THIS_ENTITY, ent);
        var outTag = net.minecraft.world.level.storage.TagValueOutput.createWithContext(net.minecraft.util.ProblemReporter.DISCARDING, level.registryAccess());
        ent.saveWithoutId(outTag);
        entityNbt = outTag.buildResult().toString();
        if (c.has("killer")) {
          var k = c.getAsJsonObject("killer");
          var name = k.has("name") ? k.get("name").getAsString() : "Oracle";
          ServerPlayer p = players.computeIfAbsent(name, n -> new ServerPlayer(server, level, new GameProfile(UUID.nameUUIDFromBytes(n.getBytes()), n), ClientInformation.createDefault()));
          p.setItemSlot(EquipmentSlot.MAINHAND, item(server, k.get("mainhand")));
          var src = level.damageSources().playerAttack(p);
          b.withParameter(LootContextParams.DAMAGE_SOURCE, src);
          b.withParameter(LootContextParams.ATTACKING_ENTITY, p);
          b.withParameter(LootContextParams.DIRECT_ATTACKING_ENTITY, p);
          b.withParameter(LootContextParams.LAST_DAMAGE_PLAYER, p);
        } else {
          b.withParameter(LootContextParams.DAMAGE_SOURCE, level.damageSources().generic());
        }
      }
      if (c.has("damage_source_only")) b.withParameter(LootContextParams.DAMAGE_SOURCE, level.damageSources().generic());
      LootParams params = b.create(table.getParamSet());
      long seed = c.get("seed").getAsLong();
      var row = new JsonArray();
      if (c.has("fill") && c.get("fill").getAsInt() > 0) {
        var container = new net.minecraft.world.SimpleContainer(c.get("fill").getAsInt());
        table.fill(container, params, seed);
        for (int i = 0; i < container.getContainerSize(); i++) {
          var s = snbt(server, container.getItem(i));
          row.add(s == null ? JsonNull.INSTANCE : new JsonPrimitive(s));
        }
      } else {
        for (ItemStack s : table.getRandomItems(params, seed)) {
          var t = snbt(server, s);
          row.add(t == null ? JsonNull.INSTANCE : new JsonPrimitive(t));
        }
      }
      var o = new JsonObject();
      o.add("items", row);
      o.add("entity", entityNbt == null ? JsonNull.INSTANCE : new JsonPrimitive(entityNbt));
      result.add(o);
    }
    Files.writeString(out, GSON.toJson(result));
  }

  static void craft(MinecraftServer server, Path specFile, Path out) throws Exception {
    var spec = JsonParser.parseString(Files.readString(specFile)).getAsJsonArray();
    ServerLevel level = server.overworld();
    var rm = server.getRecipeManager();
    var result = new JsonArray();
    for (var e : spec) {
      var c = e.getAsJsonObject();
      int w = c.get("width").getAsInt(), h = c.get("height").getAsInt();
      var items = new ArrayList<ItemStack>();
      for (var it : c.getAsJsonArray("items")) items.add(item(server, it));
      var input = CraftingInput.of(w, h, items);
      var r = rm.getRecipeFor(RecipeType.CRAFTING, input, level);
      var o = new JsonObject();
      if (r.isPresent()) {
        o.addProperty("recipe", r.get().id().identifier().toString());
        var res = r.get().value().assemble(input);
        var s = snbt(server, res);
        o.add("result", s == null ? JsonNull.INSTANCE : new JsonPrimitive(s));
        var rem = new JsonArray();
        for (ItemStack x : r.get().value().getRemainingItems(input)) { var t = snbt(server, x); rem.add(t == null ? JsonNull.INSTANCE : new JsonPrimitive(t)); }
        o.add("remaining", rem);
      } else {
        o.add("recipe", JsonNull.INSTANCE);
      }
      result.add(o);
    }
    Files.writeString(out, GSON.toJson(result));
  }

  /** A message as {key, args} (translatable) or {text}. */
  static JsonObject message(com.mojang.brigadier.Message m) {
    var o = new JsonObject();
    if (m instanceof net.minecraft.network.chat.Component c && c.getContents() instanceof net.minecraft.network.chat.contents.TranslatableContents tc) {
      o.addProperty("key", tc.getKey());
      var a = new JsonArray();
      for (Object x : tc.getArgs()) a.add(x instanceof net.minecraft.network.chat.Component cc ? cc.getString() : String.valueOf(x));
      o.add("args", a);
    } else {
      o.addProperty("text", m.getString());
    }
    return o;
  }

  /** vanilla Commands.finishParsing outcome for each line, as the console. */
  static void commands(MinecraftServer server, Path specFile, Path out) throws Exception {
    var spec = JsonParser.parseString(Files.readString(specFile)).getAsJsonArray();
    var dispatcher = server.getCommands().getDispatcher();
    var src = server.createCommandSourceStack();
    var result = new JsonArray();
    for (var e : spec) {
      String line = e.getAsString();
      var o = new JsonObject();
      try {
        var pr = dispatcher.parse(line, src);
        net.minecraft.commands.Commands.validateParseResults(pr);
        var chain = com.mojang.brigadier.context.ContextChain.tryFlatten(pr.getContext().build(line));
        if (chain.isEmpty()) throw com.mojang.brigadier.exceptions.CommandSyntaxException.BUILT_IN_EXCEPTIONS.dispatcherUnknownCommand().createWithContext(pr.getReader());
        o.addProperty("ok", true);
      } catch (com.mojang.brigadier.exceptions.CommandSyntaxException ex) {
        o.addProperty("ok", false);
        o.add("message", message(ex.getRawMessage()));
        o.addProperty("cursor", ex.getInput() == null ? -1 : ex.getCursor());
      } catch (Exception ex) {
        o.addProperty("ok", false);
        o.addProperty("exception", ex.toString());
      }
      result.add(o);
    }
    Files.writeString(out, GSON.toJson(result));
  }

  static JsonElement js(String s) { return s == null ? JsonNull.INSTANCE : new JsonPrimitive(s); }

  /** Anvil, enchanting table and grindstone menus driven through their slots like a client. */
  static void menus(MinecraftServer server, Path specFile, Path out) throws Exception {
    var spec = JsonParser.parseString(Files.readString(specFile)).getAsJsonArray();
    ServerLevel level = server.overworld();
    ServerPlayer p = new ServerPlayer(server, level, new GameProfile(UUID.nameUUIDFromBytes("Oracle".getBytes()), "Oracle"), ClientInformation.createDefault());
    var seedField = net.minecraft.world.entity.player.Player.class.getDeclaredField("enchantmentSeed");
    seedField.setAccessible(true);
    var listMethod = net.minecraft.world.inventory.EnchantmentMenu.class.getDeclaredMethod("getEnchantmentList", RegistryAccess.class, ItemStack.class, int.class, int.class);
    listMethod.setAccessible(true);
    BlockPos table = new BlockPos(0, 10, 0);
    var offsets = net.minecraft.world.level.block.EnchantingTableBlock.BOOKSHELF_OFFSETS;
    var result = new JsonArray();
    for (var e : spec) {
      var c = e.getAsJsonObject();
      var o = new JsonObject();
      String kind = c.get("kind").getAsString();
      p.getAbilities().instabuild = c.has("creative") && c.get("creative").getAsBoolean();
      if (kind.equals("anvil")) {
        var m = new net.minecraft.world.inventory.AnvilMenu(0, p.getInventory(), net.minecraft.world.inventory.ContainerLevelAccess.NULL);
        m.getSlot(0).set(item(server, c.get("input")));
        m.getSlot(1).set(item(server, c.get("addition")));
        if (c.has("name") && !c.get("name").isJsonNull()) m.setItemName(c.get("name").getAsString());
        o.addProperty("cost", m.getCost());
        o.add("result", js(snbt(server, m.getSlot(2).getItem())));
      } else if (kind.equals("enchant")) {
        int shelves = c.get("bookcases").getAsInt();
        for (int i = 0; i < offsets.size(); i++) {
          var at = table.offset(offsets.get(i));
          level.setBlock(at, i < shelves ? net.minecraft.world.level.block.Blocks.BOOKSHELF.defaultBlockState() : net.minecraft.world.level.block.Blocks.AIR.defaultBlockState(), 2);
        }
        seedField.setInt(p, c.get("seed").getAsInt());
        var m = new net.minecraft.world.inventory.EnchantmentMenu(0, p.getInventory(), net.minecraft.world.inventory.ContainerLevelAccess.create(level, table));
        ItemStack it = item(server, c.get("item"));
        m.getSlot(0).set(it);
        var costs = new JsonArray(); var clues = new JsonArray(); var lv = new JsonArray(); var lists = new JsonArray();
        for (int i = 0; i < 3; i++) {
          costs.add(m.costs[i]);
          clues.add(m.enchantClue[i] < 0 ? JsonNull.INSTANCE : new JsonPrimitive(level.registryAccess().lookupOrThrow(Registries.ENCHANTMENT).asHolderIdMap().byId(m.enchantClue[i]).unwrapKey().get().identifier().toString()));
          lv.add(m.levelClue[i]);
          var l = new JsonArray();
          if (m.costs[i] > 0) {
            @SuppressWarnings("unchecked") var inst = (List<net.minecraft.world.item.enchantment.EnchantmentInstance>) listMethod.invoke(m, level.registryAccess(), it, i, m.costs[i]);
            for (var x : inst) l.add(x.enchantment().unwrapKey().get().identifier().toString() + "=" + x.level());
          }
          lists.add(l);
        }
        o.add("costs", costs); o.add("clues", clues); o.add("levels", lv); o.add("lists", lists);
      } else if (kind.equals("grindstone")) {
        var m = new net.minecraft.world.inventory.GrindstoneMenu(0, p.getInventory(), net.minecraft.world.inventory.ContainerLevelAccess.NULL);
        m.getSlot(0).set(item(server, c.get("input")));
        m.getSlot(1).set(item(server, c.get("addition")));
        o.add("result", js(snbt(server, m.getSlot(2).getItem())));
      }
      result.add(o);
    }
    Files.writeString(out, GSON.toJson(result));
  }

  /** Decode an mcrs ClientboundUpdateRecipesPacket body with the vanilla codec and compare it
   *  with the server's synchronized property sets and stonecutter list. */
  static void decodeRecipes(MinecraftServer server, Path in, Path out) throws Exception {
    byte[] bytes = Files.readAllBytes(in);
    var buf = new net.minecraft.network.RegistryFriendlyByteBuf(io.netty.buffer.Unpooled.wrappedBuffer(bytes), server.registryAccess());
    var pkt = net.minecraft.network.protocol.game.ClientboundUpdateRecipesPacket.STREAM_CODEC.decode(buf);
    var o = new JsonObject();
    o.addProperty("trailing_bytes", buf.readableBytes());
    var rm = server.getRecipeManager();
    var want = rm.getSynchronizedItemProperties();
    o.addProperty("sets_got", pkt.itemSets().size());
    o.addProperty("sets_want", want.size());
    int setsEqual = 0;
    var setDiffs = new JsonArray();
    for (var e : want.entrySet()) {
      var got = pkt.itemSets().get(e.getKey());
      boolean eq = true;
      for (var it : BuiltInRegistries.ITEM) { var st = new ItemStack(it); if (got == null || got.test(st) != e.getValue().test(st)) { eq = false; break; } }
      if (eq) setsEqual++; else setDiffs.add(e.getKey().identifier().toString());
    }
    o.addProperty("sets_equal", setsEqual);
    o.add("set_diffs", setDiffs);
    var wantSc = rm.getSynchronizedStonecutterRecipes().entries();
    var gotSc = pkt.stonecutterRecipes().entries();
    o.addProperty("stonecutter_got", gotSc.size());
    o.addProperty("stonecutter_want", wantSc.size());
    int scEqual = 0;
    var ctx = net.minecraft.world.item.crafting.display.SlotDisplayContext.fromLevel(server.overworld());
    for (int i = 0; i < Math.min(gotSc.size(), wantSc.size()); i++) {
      var g = gotSc.get(i); var w = wantSc.get(i);
      boolean eq = g.input().items().map(h -> h.value()).toList().equals(w.input().items().map(h -> h.value()).toList());
      var gr = g.recipe().optionDisplay().resolveForFirstStack(ctx);
      var wr = w.recipe().optionDisplay().resolveForFirstStack(ctx);
      eq &= ItemStack.matches(gr, wr);
      if (eq) scEqual++;
    }
    o.addProperty("stonecutter_equal", scEqual);
    Files.writeString(out, GSON.toJson(o));
  }

  /** Items of a resolved slot display, as sorted "item count components" strings (the smithing
   *  trim demo resolves with an identity-hash-seeded random: compared structurally). */
  static List<String> slotItems(net.minecraft.world.item.crafting.display.SlotDisplay d, net.minecraft.util.context.ContextMap ctx) {
    var out = new ArrayList<String>();
    if (d instanceof net.minecraft.world.item.crafting.display.SlotDisplay.SmithingTrimDemoSlotDisplay t) {
      out.add("trim demo base=" + slotItems(t.base(), ctx) + " material=" + slotItems(t.material(), ctx) + " pattern=" + t.pattern().unwrapKey().map(k -> k.identifier().toString()).orElse("direct"));
      return out;
    }
    for (var st : d.resolveForStacks(ctx)) out.add(BuiltInRegistries.ITEM.getKey(st.getItem()) + " " + st.getCount() + " " + st.getComponentsPatch());
    Collections.sort(out);
    return out;
  }

  /** Every slot of a recipe display (type-specific order) resolved to item lists. */
  static List<List<String>> displaySlots(net.minecraft.world.item.crafting.display.RecipeDisplay d, net.minecraft.util.context.ContextMap ctx) {
    var slots = new ArrayList<net.minecraft.world.item.crafting.display.SlotDisplay>();
    if (d instanceof net.minecraft.world.item.crafting.display.ShapedCraftingRecipeDisplay s) { slots.addAll(s.ingredients()); }
    else if (d instanceof net.minecraft.world.item.crafting.display.ShapelessCraftingRecipeDisplay s) { slots.addAll(s.ingredients()); }
    else if (d instanceof net.minecraft.world.item.crafting.display.FurnaceRecipeDisplay s) { slots.add(s.ingredient()); slots.add(s.fuel()); }
    else if (d instanceof net.minecraft.world.item.crafting.display.StonecutterRecipeDisplay s) { slots.add(s.input()); }
    else if (d instanceof net.minecraft.world.item.crafting.display.SmithingRecipeDisplay s) { slots.add(s.template()); slots.add(s.base()); slots.add(s.addition()); }
    slots.add(d.result());
    slots.add(d.craftingStation());
    var out = new ArrayList<List<String>>();
    for (var s : slots) out.add(slotItems(s, ctx));
    return out;
  }

  static String describe(net.minecraft.world.item.crafting.display.RecipeDisplay d) {
    String extra = "";
    if (d instanceof net.minecraft.world.item.crafting.display.ShapedCraftingRecipeDisplay s) extra = s.width() + "x" + s.height();
    if (d instanceof net.minecraft.world.item.crafting.display.FurnaceRecipeDisplay s) extra = s.duration() + "/" + s.experience();
    return d.type().toString() + " " + extra;
  }

  /** Decode an mcrs ClientboundRecipeBookAddPacket body (all displays) and compare every entry
   *  with the server's own display of the same id: recipe display type, group, category,
   *  crafting requirements (items) and every slot resolved to its stacks. */
  static void decodeRecipeBook(MinecraftServer server, Path in, Path out) throws Exception {
    byte[] bytes = Files.readAllBytes(in);
    var buf = new net.minecraft.network.RegistryFriendlyByteBuf(io.netty.buffer.Unpooled.wrappedBuffer(bytes), server.registryAccess());
    var pkt = net.minecraft.network.protocol.game.ClientboundRecipeBookAddPacket.STREAM_CODEC.decode(buf);
    var o = new JsonObject();
    o.addProperty("trailing_bytes", buf.readableBytes());
    var rm = server.getRecipeManager();
    var ctx = net.minecraft.world.item.crafting.display.SlotDisplayContext.fromLevel(server.overworld());
    int equal = 0, count = 0, wantTotal = 0;
    while (rm.getRecipeFromDisplay(new net.minecraft.world.item.crafting.display.RecipeDisplayId(wantTotal)) != null) wantTotal++;
    var diffs = new JsonArray();
    for (var e : pkt.entries()) {
      count++;
      var got = e.contents();
      var want = rm.getRecipeFromDisplay(got.id());
      String why = null;
      if (want == null) why = "no vanilla display " + got.id().index();
      else {
        var w = want.display();
        if (!describe(w.display()).equals(describe(got.display()))) why = "display " + describe(w.display()) + " vs " + describe(got.display());
        else if (!w.group().equals(got.group())) why = "group " + w.group() + " vs " + got.group();
        else if (!w.category().equals(got.category())) why = "category";
        else if (!displaySlots(w.display(), ctx).equals(displaySlots(got.display(), ctx))) why = "slots " + displaySlots(w.display(), ctx) + " vs " + displaySlots(got.display(), ctx);
        else {
          var wr = w.craftingRequirements().map(l -> l.stream().map(i -> i.items().map(h -> BuiltInRegistries.ITEM.getKey(h.value()).toString()).sorted().toList()).toList());
          var gr = got.craftingRequirements().map(l -> l.stream().map(i -> i.items().map(h -> BuiltInRegistries.ITEM.getKey(h.value()).toString()).sorted().toList()).toList());
          if (!wr.equals(gr)) why = "requirements";
        }
        if (why != null) why = want.parent().id().identifier() + ": " + why;
      }
      if (why == null) equal++; else if (diffs.size() < 20) diffs.add(why);
    }
    o.addProperty("entries", count);
    o.addProperty("vanilla_displays", wantTotal);
    o.addProperty("equal", equal);
    o.add("diffs", diffs);
    Files.writeString(out, GSON.toJson(o));
  }

  /** Decode an mcrs ClientboundUpdateAdvancementsPacket body and compare each advancement with
   *  the server's (parent, requirements, display, telemetry) and the visibility of a new player. */
  static void decodeAdvancements(MinecraftServer server, Path in, Path out) throws Exception {
    byte[] bytes = Files.readAllBytes(in);
    var buf = new net.minecraft.network.RegistryFriendlyByteBuf(io.netty.buffer.Unpooled.wrappedBuffer(bytes), server.registryAccess());
    var pkt = net.minecraft.network.protocol.game.ClientboundUpdateAdvancementsPacket.STREAM_CODEC.decode(buf);
    var o = new JsonObject();
    o.addProperty("trailing_bytes", buf.readableBytes());
    var mgr = server.getAdvancements();
    int equal = 0, xEqual = 0, yEqual = 0;
    var diffs = new JsonArray();
    var got = new HashSet<String>();
    for (var pa : pkt.added()) {
      var h = pa.advancement();
      got.add(h.id().toString());
      var want = mgr.get(h.id());
      boolean eq = want != null && want.value().parent().equals(h.value().parent())
        && want.value().requirements().equals(h.value().requirements())
        && want.value().sendsTelemetryEvent() == h.value().sendsTelemetryEvent();
      if (eq && want.value().display().isPresent()) {
        var a = want.value().display().get(); var b = h.value().display().orElse(null);
        eq = b != null && a.title().equals(b.title()) && a.description().equals(b.description())
          && a.icon().item().equals(b.icon().item()) && a.type() == b.type() && a.showToast() == b.showToast()
          && a.hidden() == b.hidden() && a.background().map(x -> x.id()).equals(b.background().map(x -> x.id()));
      }
      if (eq) equal++; else if (diffs.size() < 10) diffs.add(h.id().toString());
      var node = mgr.tree().get(h.id());
      var ref = net.minecraft.network.protocol.game.ClientboundUpdateAdvancementsPacket.PositionedAdvancement.fromNode(node);
      if (ref.x() == pa.x()) xEqual++;
      if (ref.y() == pa.y()) yEqual++;
    }
    // vanilla visibility for a player without progress
    var visible = new HashSet<String>();
    for (var root : mgr.tree().roots()) {
      net.minecraft.server.advancements.AdvancementVisibilityEvaluator.evaluateVisibility(root, n -> false, (n, v) -> { if (v) visible.add(n.holder().id().toString()); });
    }
    o.addProperty("added", pkt.added().size());
    o.addProperty("equal", equal);
    o.add("diffs", diffs);
    o.addProperty("x_equal", xEqual);
    o.addProperty("y_equal", yEqual);
    o.addProperty("vanilla_visible", visible.size());
    o.addProperty("server_total", mgr.getAllAdvancements().size());
    Files.writeString(out, GSON.toJson(o));
  }
}
