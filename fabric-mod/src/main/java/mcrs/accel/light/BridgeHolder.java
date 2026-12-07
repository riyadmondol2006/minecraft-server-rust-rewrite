package mcrs.accel.light;

/** {@code LevelLightEngine}: the dimension's native bridge (null = vanilla). */
public interface BridgeHolder {
    LightBridge mcrs$bridge();

    void mcrs$setBridge(LightBridge bridge);
}
