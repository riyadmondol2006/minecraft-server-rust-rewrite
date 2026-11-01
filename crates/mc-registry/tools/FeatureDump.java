import java.util.*;
import net.minecraft.SharedConstants;
import net.minecraft.core.*;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.resources.Identifier;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.flag.*;

/** Prints `<registry> <id> <flag,flag>` for every built-in registry element that requires a non-vanilla feature. */
public class FeatureDump {
  public static void main(String[] a) {
    SharedConstants.tryDetectVersion();
    Bootstrap.bootStrap();
    FeatureFlagRegistry reg = FeatureFlags.REGISTRY;
    List<String> flags = new ArrayList<>();
    reg.toNames(reg.allFlags()).forEach(i -> flags.add(i.toString()));
    System.out.println("FLAGS " + String.join(",", flags));
    BuiltInRegistries.REGISTRY.listElements().forEach(r -> {
      Registry<?> registry = r.value();
      int total = 0, gated = 0;
      for (Object e : registry) {
        total++;
        if (e instanceof FeatureElement fe) {
          FeatureFlagSet req = fe.requiredFeatures();
          if (!req.isSubsetOf(FeatureFlags.VANILLA_SET)) {
            gated++;
            Identifier id = ((Registry<Object>) registry).getKey(e);
            List<String> names = new ArrayList<>();
            reg.toNames(req).forEach(n -> names.add(n.toString()));
            Collections.sort(names);
            System.out.println("GATED " + registry.key().identifier() + " " + id + " " + String.join(",", names));
          }
        }
      }
      System.out.println("REGISTRY " + registry.key().identifier() + " " + total + " " + gated);
    });
  }
}
