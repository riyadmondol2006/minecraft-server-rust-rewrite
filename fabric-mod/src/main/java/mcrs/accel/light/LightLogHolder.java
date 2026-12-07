package mcrs.accel.light;

import it.unimi.dsi.fastutil.longs.LongArrayList;

/** {@code LayerLightSectionStorage}: columns whose {@code columnsWithSources} flag was set since the last sync. */
public interface LightLogHolder {
    void mcrs$setLightLog(LongArrayList log);
}
