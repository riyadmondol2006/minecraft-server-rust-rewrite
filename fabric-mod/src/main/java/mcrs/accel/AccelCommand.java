package mcrs.accel;

import com.mojang.brigadier.CommandDispatcher;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import net.minecraft.commands.CommandSourceStack;
import net.minecraft.commands.Commands;
import net.minecraft.network.chat.Component;

/** {@code /mcrs-accel}: what is accelerated, what fell back and why, and the time saved. */
public final class AccelCommand {
    private AccelCommand() {}

    static void register(CommandDispatcher<CommandSourceStack> dispatcher) {
        dispatcher.register(Commands.literal("mcrs-accel")
                .requires(Commands.hasPermission(Commands.LEVEL_GAMEMASTERS))
                .executes(c -> {
                    for (String line : status()) c.getSource().sendSuccess(() -> Component.literal(line), false);
                    return 1;
                }));
    }

    static List<String> status() {
        List<String> out = new ArrayList<>();
        out.add("mcrs-accel: " + (McrsAccel.globalDisabled != null ? "OFF (" + McrsAccel.globalDisabled + ")"
                : NativeBridge.version() + (McrsAccel.terrainDisabled != null ? "; terrain OFF (" + McrsAccel.terrainDisabled + ")" : "")));
        for (Map.Entry<String, String> e : McrsAccel.levelStatus().entrySet()) {
            boolean shown = false;
            for (TerrainAccelerator a : McrsAccel.accelerators()) {
                if (a.dimension.equals(e.getKey())) {
                    out.addAll(describe(a));
                    shown = true;
                }
            }
            if (!shown) out.add(e.getKey() + ": terrain " + e.getValue());
        }
        out.addAll(mcrs.accel.light.LightAccel.status());
        return out;
    }

    static List<String> describe(TerrainAccelerator a) {
        Stats s = a.stats;
        List<String> out = new ArrayList<>();
        String state = a.active() ? "on" : "OFF (" + a.disabledReason() + ")";
        out.add(String.format(Locale.ROOT, "%s: terrain %s; %d chunks native (%d with structure terrain adaptation; %.2f ms/chunk, native call %.2f ms), %d fell back to vanilla",
                a.dimension, state, s.accelerated.sum(), s.beardified.sum(), s.avgAcceleratedMs(), s.accelerated.sum() == 0 ? Double.NaN : s.nativeNanos.sum() / 1e6 / s.accelerated.sum(),
                s.fallbackTotal()));
        if (s.verified.sum() > 0) {
            out.add(String.format(Locale.ROOT, "  verified against vanilla: %d chunks identical", s.verified.sum()));
        }
        if (s.sampled.sum() >= 4) {
            out.add(String.format(Locale.ROOT, "  same-thread time over %d periodic samples: vanilla %.2f vs native %.2f ms/chunk; estimated thread time saved %.1f s",
                    s.sampled.sum(), s.avgVanillaMs(), s.avgNativeSampleMs(), s.estimatedSavedSeconds()));
        } else if (s.inlineVerified.sum() > 0) {
            out.add(String.format(Locale.ROOT, "  time saved: not enough periodic samples yet (%d; first chunks, cold JIT: vanilla %.2f ms/chunk)",
                    s.sampled.sum(), s.avgColdVanillaMs()));
        }
        if (a.verifyRemaining() == Integer.MAX_VALUE) {
            out.add("  verifying every chunk against vanilla");
        } else if (a.verifyRemaining() > 0) {
            out.add("  verification pending for the next " + a.verifyRemaining() + " chunks");
        }
        for (Map.Entry<String, Long> f : s.fallbacks().entrySet()) {
            out.add("  fallback: " + f.getKey() + " x" + f.getValue());
        }
        return out;
    }
}
