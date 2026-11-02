# mcrs vs. official Minecraft 26.3 server — benchmark report

> **preliminary — shared, loaded machine**

Run `preliminary-20261102-022940` · started 2026-11-02T02:29:40.969423050+06:00 · finished 2026-11-02T04:32:51.957929641+06:00 · 123 min · commit `ee80a4c3352b335ed51dc3652d25589e62c890e4` (93 uncommitted paths in the shared checkout) · scenario `preliminary`

## How to read this

- Every number below comes from a run recorded under `bench-results/raw/preliminary-20261102-022940/` (console logs, /proc samples, bot reports). Nothing is extrapolated.
- **Improvement**: higher-is-better metrics `(rust − java) / java`; lower-is-better metrics `(java − rust) / java`. Positive = mcrs better, **negative = regression**.
- Cells: **mean** unit ± sample standard deviation [min–max, n = repetitions]. Java and mcrs runs alternate (J,R / R,J …) and never overlap.
- **N/A¹**: that side cannot perform the workload (reason given) or every attempt failed.
- mcrs may not implement the whole game at the measured source (see *mcrs source* below, the Caveats section and docs/STATUS.md for that commit). Only the *stage-equivalent kernel* rows compare identical work (the correctness rows compare against vanilla's full `terrain` status). Server-level generation, tick, memory and network numbers compare a complete vanilla server against a partial one and must not be read as like-for-like speedups.

> ⚠️ **Noisy measurements**: background load above 2.0 busy cores was detected during: run, kernel, lifecycle, join, players, explore, pregen. These numbers are indicative only.

## Conditions

| | |
|---|---|
| CPU | AMD Ryzen 7 5800H with Radeon Graphics (16 logical CPUs, 2 threads/core, max 4465.2612 MHz) |
| RAM | 29.2 GiB |
| OS / kernel | Fedora Linux 45 (Workstation Edition) / Linux 7.2.11-300.fc45.x86_64 #1 SMP PREEMPT_DYNAMIC Thu Oct 15 17:29:26 UTC 2026 x86_64 |
| Disk | Filesystem     Type  Size  Used Avail Use% Mounted on<br>/dev/nvme1n1p4 ext4  731G  675G   23G  97% / |
| Java | openjdk version "25.0.4.1" 2026-08-18 · args `-Xmx4G` |
| Official server | /home/riyadm/Downloads/Minecraft server Rust/server.jar (sha256 d052f14d7a173734fba553711e5b570162e2f2a313267ee31a21b975a679be64) |
| mcrs source | git HEAD ee80a4c3352b335ed51dc3652d25589e62c890e4 (committed tree via git archive; uncommitted work in the shared checkout excluded) |
| mcrs binary | /home/riyadm/.cache/mcrs-target/bench-ws/release/mcrs (release profile, built 2026-11-02T02:13:10.464968605+06:00, sha256 80681991fc0753f69105b540d366042790e4ad24d169c8075e81ced9b0c27c26, --threads default = available CPUs) — built from the shared working tree, which other agents were editing; see hardware.git · rustc 1.99.1 (58cf8f9c3 2026-10-13) |
| mcrs.toml | `[limits] view-distance-cap = 64  [skins] enabled = false ` |
| Bots | offline-mode login, ClientInformation with the workload's view distance, answers keep-alive/ping/teleport, chunk_batch_received with desired_chunks_per_tick = 64; client_tick_end every tick; walking bots start after their initial view arrived and send move_player_pos every move_interval_ticks ticks (default 10 = 2 Hz, 5 blocks per packet = 10 blocks/s) at y = fly_y in creative flight; the walking bots are first teleported (console `tp`) to (0.5, fly_y, 0.5) so both servers see identical paths; the explorer is teleported with console `tp` through waypoints around chunk explore.origin; chunk packets are not decoded beyond their coordinates |
| CPU pinning | servers + generation kernels: `taskset -c 0-7`; bench/bots: 12-15 |
| Memory limit | systemd user scope MemoryMax=6G, MemorySwapMax=0 (both servers); Java heap -Xmx4G |
| World | seed 12345, `minecraft:normal`, fresh world per run unless stated; identical server.properties (see raw) |
| Repetitions | 3 |
| Machine load | host busy cores sampled before each run (3 s, includes other agents): 0.4–13.0; 1-min loadavg 2.7–15.6 on 16 CPUs; noisy (>2 background cores) during: run, kernel, lifecycle, join, players, explore, pregen |

## World generation — stage-equivalent kernel (biomes + noise + surface)

| Metric | Original Java | Rust Rewrite | Improvement |
|---|---|---|---|
| Gen kernel 1000 chunks, 1 thread(s) [n1] ↑ | **87.41** chunks/s ± 14.75 [73.20–102.7, n=3] | **122.9** chunks/s ± 6.621 [117.3–130.2, n=3] | +40.7 % |
| Gen kernel 1000 chunks, 1 thr: process peak RSS ↓ | **631.8** MiB (n=1) | **58.19** MiB (n=1) | +90.8 % |
| mcrs generate() as the server uses it, 1000 chunks, 1 thread(s) [n2] ↑ | N/A¹ (GenBench runs no vanilla carvers in isolation (they need a WorldGenRegion); compare the st…) | **113.2** chunks/s ± 11.53 [102.3–125.3, n=3] | N/A |
| Gen kernel 1000 chunks, 4 thread(s) [n1] ↑ | **304.2** chunks/s ± 46.04 [269.3–356.4, n=3] | **428.5** chunks/s ± 19.97 [408.1–448.0, n=3] | +40.9 % |
| Gen kernel 1000 chunks, 4 thr: process peak RSS ↓ | **785.3** MiB (n=1) | **67.96** MiB (n=1) | +91.3 % |
| mcrs generate() as the server uses it, 1000 chunks, 4 thread(s) [n2] ↑ | N/A¹ (GenBench runs no vanilla carvers in isolation (they need a WorldGenRegion); compare the st…) | **422.2** chunks/s ± 46.44 [376.5–469.3, n=3] | N/A |
| Gen kernel 1000 chunks, 8 thread(s) [n1] ↑ | **285.6** chunks/s ± 39.18 [246.1–324.5, n=3] | **446.0** chunks/s ± 86.15 [371.9–540.5, n=3] | +56.2 % |
| Gen kernel 1000 chunks, 8 thr: process peak RSS ↓ | **950.7** MiB (n=1) | **83.91** MiB (n=1) | +91.2 % |
| mcrs generate() as the server uses it, 1000 chunks, 8 thread(s) [n2] ↑ | N/A¹ (GenBench runs no vanilla carvers in isolation (they need a WorldGenRegion); compare the st…) | **449.7** chunks/s ± 44.08 [409.1–496.6, n=3] | N/A |
| Gen kernel 10000 chunks, 4 thread(s) [n1] ↑ | **235.0** chunks/s ± 26.77 [217.1–265.7, n=3] | **405.6** chunks/s ± 8.020 [398.6–414.3, n=3] | +72.6 % |
| Gen kernel 10000 chunks, 4 thr: process peak RSS ↓ | **1401** MiB (n=1) | **69.41** MiB (n=1) | +95.0 % |
| mcrs generate() as the server uses it, 10000 chunks, 4 thread(s) [n2] ↑ | N/A¹ (GenBench runs no vanilla carvers in isolation (they need a WorldGenRegion); compare the st…) | **336.3** chunks/s ± 20.13 [313.6–351.9, n=3] | N/A |
| Gen kernel 10000 chunks, 8 thread(s) [n1] ↑ | **299.7** chunks/s ± 17.60 [285.1–319.2, n=3] | **432.3** chunks/s ± 6.149 [426.8–438.9, n=3] | +44.2 % |
| Gen kernel 10000 chunks, 8 thr: process peak RSS ↓ | **1399** MiB (n=1) | **87.80** MiB (n=1) | +93.7 % |
| mcrs generate() as the server uses it, 10000 chunks, 8 thread(s) [n2] ↑ | N/A¹ (GenBench runs no vanilla carvers in isolation (they need a WorldGenRegion); compare the st…) | **445.4** chunks/s ± 5.514 [441.0–451.6, n=3] | N/A |

## World generation — through the server (NOT stage-equivalent)

| Metric | Original Java | Rust Rewrite | Improvement |
|---|---|---|---|
| Explore 728 required chunks: chunks/s [n3] ↑ | **40.70** chunks/s ± 4.203 [36.40–44.80, n=3] | **308.0** chunks/s ± 33.46 [269.6–330.9, n=3] | +656.8 % |
| Explore 728 required chunks: wall time ↓ | **18.02** s ± 1.884 [16.25–20.00, n=3] | **2.383** s ± 0.275 [2.200–2.700, n=3] | +86.8 % |
| Explore 728 required chunks: new chunks actually received [n4] ↑ | **728.0** chunks ± 0.000 [728.0–728.0, n=3] | **728.0** chunks ± 0.000 [728.0–728.0, n=3] | 0.0 % |
| Explore ≈1000 chunks: server CPU time ↓ | **49.61** cpu-s ± 5.136 [45.42–55.34, n=3] | **16.06** cpu-s ± 1.028 [15.27–17.22, n=3] | +67.6 % |
| Explore ≈1000 chunks: server peak RSS ↓ | **1421** MiB ± 421.8 [1141–1906, n=3] | **165.5** MiB ± 0.247 [165.3–165.8, n=3] | +88.3 % |
| Explore ≈1000 chunks: bytes written by the server process ↓ | **121.3** MiB ± 2.299 [118.7–122.9, n=3] | **16.39** MiB ± 0.018 [16.37–16.40, n=3] | +86.5 % |
| Explore ≈1000 chunks: world size on disk after save ↓ | **31.62** MiB ± 0.084 [31.52–31.68, n=3] | **5.480** MiB ± 0.000 [5.480–5.480, n=3] | +82.7 % |
| Explore 9712 required chunks: chunks/s [n5] ↑ | **45.06** chunks/s ± 3.235 [42.23–48.58, n=3] | **255.7** chunks/s ± 14.46 [240.1–268.7, n=3] | +467.5 % |
| Explore 9712 required chunks: wall time ↓ | **216.3** s ± 15.22 [199.9–230.0, n=3] | **38.07** s ± 2.188 [36.15–40.45, n=3] | +82.4 % |
| Explore 9712 required chunks: new chunks actually received [n4] ↑ | **9712** chunks ± 0.000 [9712–9712, n=3] | **9712** chunks ± 0.000 [9712–9712, n=3] | 0.0 % |
| Explore ≈10000 chunks: server CPU time ↓ | **510.8** cpu-s ± 33.68 [475.7–542.8, n=3] | **175.7** cpu-s ± 7.259 [170.9–184.1, n=3] | +65.6 % |
| Explore ≈10000 chunks: server peak RSS ↓ | **1982** MiB ± 199.6 [1757–2136, n=3] | **569.9** MiB ± 9.174 [560.7–579.0, n=3] | +71.2 % |
| Explore ≈10000 chunks: bytes written by the server process ↓ | **732.7** MiB ± 4.020 [728.1–735.4, n=3] | **122.4** MiB ± 1.137 [121.7–123.7, n=3] | +83.3 % |
| Explore ≈10000 chunks: world size on disk after save ↓ | **130.9** MiB ± 0.399 [130.5–131.3, n=3] | **40.68** MiB ± 0.000 [40.68–40.68, n=3] | +68.9 % |
| Pregen 1089 chunks, 1 thread(s) [n6] ↑ | N/A¹ (vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage…) | **81.01** chunks/s ± 21.40 [56.30–93.39, n=3] | N/A |
| Pregen 1089 chunks, 1 thr: CPU time ↓ | N/A¹ (vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage…) | **11.37** cpu-s ± 0.722 [10.93–12.20, n=3] | N/A |
| Pregen 1089 chunks, 1 thr: peak RSS ↓ | N/A¹ (vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage…) | **79.88** MiB ± 7.607 [71.10–84.30, n=3] | N/A |
| Pregen 1089 chunks, 1 thr: bytes written ↓ | N/A¹ (vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage…) | **12.91** MiB ± 0.000 [12.91–12.91, n=3] | N/A |
| Pregen 1089 chunks, 1 thr: world size ↓ | N/A¹ (vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage…) | **4.288** MiB ± 0.000 [4.288–4.288, n=3] | N/A |
| Pregen 1089 chunks, 8 thread(s) [n7] ↑ | N/A¹ (vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage…) | **292.0** chunks/s ± 32.47 [260.7–325.6, n=3] | N/A |
| Pregen 1089 chunks, 8 thr: CPU time ↓ | N/A¹ (vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage…) | **17.70** cpu-s ± 0.499 [17.24–18.23, n=3] | N/A |
| Pregen 1089 chunks, 8 thr: peak RSS ↓ | N/A¹ (vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage…) | **102.8** MiB ± 0.524 [102.2–103.2, n=3] | N/A |
| Pregen 1089 chunks, 8 thr: bytes written ↓ | N/A¹ (vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage…) | **12.89** MiB ± 0.046 [12.83–12.91, n=3] | N/A |
| Pregen 1089 chunks, 8 thr: world size ↓ | N/A¹ (vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage…) | **4.288** MiB ± 0.000 [4.288–4.288, n=3] | N/A |
| Pregen 10201 chunks, 1 thread(s) [n8] ↑ | N/A¹ (vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage…) | **58.99** chunks/s ± 19.81 [47.25–81.87, n=3] | N/A |
| Pregen 10201 chunks, 1 thr: CPU time ↓ | N/A¹ (vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage…) | **123.5** cpu-s ± 12.12 [110.7–134.8, n=3] | N/A |
| Pregen 10201 chunks, 1 thr: peak RSS ↓ | N/A¹ (vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage…) | **84.37** MiB ± 0.191 [84.25–84.59, n=3] | N/A |
| Pregen 10201 chunks, 1 thr: bytes written ↓ | N/A¹ (vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage…) | **119.7** MiB ± 0.059 [119.6–119.7, n=3] | N/A |
| Pregen 10201 chunks, 1 thr: world size ↓ | N/A¹ (vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage…) | **39.98** MiB ± 0.000 [39.98–39.98, n=3] | N/A |
| Pregen 10201 chunks, 8 thread(s) [n9] ↑ | N/A¹ (vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage…) | **215.3** chunks/s ± 59.29 [177.4–283.7, n=3] | N/A |
| Pregen 10201 chunks, 8 thr: CPU time ↓ | N/A¹ (vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage…) | **191.2** cpu-s ± 12.03 [177.4–199.6, n=3] | N/A |
| Pregen 10201 chunks, 8 thr: peak RSS ↓ | N/A¹ (vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage…) | **152.4** MiB ± 10.06 [142.5–162.7, n=3] | N/A |
| Pregen 10201 chunks, 8 thr: bytes written ↓ | N/A¹ (vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage…) | **119.4** MiB ± 0.316 [119.0–119.6, n=3] | N/A |
| Pregen 10201 chunks, 8 thr: world size ↓ | N/A¹ (vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage…) | **39.98** MiB ± 0.000 [39.98–39.98, n=3] | N/A |

## World generation correctness

| Metric | Original Java | Rust Rewrite | Improvement |
|---|---|---|---|
| Terrain-status block states identical to vanilla [n10] ↑ | N/A¹ (reference (vanilla pipeline)) | **99.08** % (n=1) | N/A |
| Terrain-status biome cells identical to vanilla [n10] ↑ | N/A¹ (reference (vanilla pipeline)) | **100.0** % (n=1) | N/A |
| Terrain-status heightmap columns identical to vanilla [n10] ↑ | N/A¹ (reference (vanilla pipeline)) | **99.32** % (n=1) | N/A |

## Chunk loading for a joining player

| Metric | Original Java | Rust Rewrite | Improvement |
|---|---|---|---|
| View 8: connect → play Login (cold) [n11] ↓ | **3438** ms ± 199.7 [3211–3587, n=3] | **4.006** ms ± 1.742 [2.971–6.018, n=3] | +99.9 % |
| View 8: connect → first chunk (cold) [n11] ↓ | **3541** ms ± 210.3 [3303–3702, n=3] | **926.2** ms ± 70.03 [861.3–1000, n=3] | +73.8 % |
| View 8: connect → 50 % of tracked view (cold) [n11] ↓ | **9.406** s ± 1.038 [8.418–10.49, n=3] | **1.220** s ± 0.115 [1.108–1.337, n=3] | +87.0 % |
| View 8: connect → inner view (cold) [n12] ↓ | **12.63** s ± 1.544 [11.50–14.39, n=3] | **1.227** s ± 0.110 [1.121–1.340, n=3] | +90.3 % |
| View 8: connect → full view (cold, new world) [n13] ↓ | **14.69** s ± 2.007 [13.31–16.99, n=3] | **1.228** s ± 0.110 [1.123–1.342, n=3] | +91.6 % |
| View 8: connect → full view (warm rejoin) [n11] ↓ | **1.776** s ± 0.808 [0.934–2.546, n=3] | **0.303** s ± 0.011 [0.290–0.312, n=3] | +82.9 % |
| View 8: chunks in the initial tracked view [n14] ↑ | **329.0** chunks ± 0.000 [329.0–329.0, n=3] | **329.0** chunks ± 0.000 [329.0–329.0, n=3] | 0.0 % |
| View 8: effective chunk radius sent [n15] ↑ | **8.000** chunks ± 0.000 [8.000–8.000, n=3] | **8.000** chunks ± 0.000 [8.000–8.000, n=3] | 0.0 % |
| View 8: server CPU time during the cold join ↓ | **73.43** cpu-s ± 6.879 [68.74–81.33, n=3] | **7.203** cpu-s ± 0.081 [7.130–7.290, n=3] | +90.2 % |
| View 16: connect → play Login (cold) [n11] ↓ | **4973** ms ± 1203 [4115–6348, n=3] | **3.076** ms ± 0.518 [2.487–3.459, n=3] | +99.9 % |
| View 16: connect → first chunk (cold) [n11] ↓ | **5129** ms ± 1294 [4205–6607, n=3] | **863.1** ms ± 24.42 [841.9–889.8, n=3] | +83.2 % |
| View 16: connect → 50 % of tracked view (cold) [n11] ↓ | **26.47** s ± 6.501 [21.71–33.88, n=3] | **3.275** s ± 0.131 [3.124–3.360, n=3] | +87.6 % |
| View 16: connect → inner view (cold) [n12] ↓ | **42.90** s ± 7.032 [37.07–50.71, n=3] | **3.309** s ± 0.133 [3.155–3.394, n=3] | +92.3 % |
| View 16: connect → full view (cold, new world) [n13] ↓ | **45.74** s ± 7.051 [39.81–53.53, n=3] | **3.311** s ± 0.133 [3.157–3.396, n=3] | +92.8 % |
| View 16: connect → full view (warm rejoin) [n11] ↓ | **5.038** s ± 1.701 [3.075–6.090, n=3] | **0.876** s ± 0.005 [0.872–0.882, n=3] | +82.6 % |
| View 16: chunks in the initial tracked view [n14] ↑ | **1057** chunks ± 0.000 [1057–1057, n=3] | **1057** chunks ± 0.000 [1057–1057, n=3] | 0.0 % |
| View 16: effective chunk radius sent [n15] ↑ | **16.00** chunks ± 0.000 [16.00–16.00, n=3] | **16.00** chunks ± 0.000 [16.00–16.00, n=3] | 0.0 % |
| View 16: server CPU time during the cold join ↓ | **171.9** cpu-s ± 9.008 [163.6–181.4, n=3] | **22.00** cpu-s ± 0.717 [21.18–22.52, n=3] | +87.2 % |
| View 32: connect → play Login (cold) [n11] ↓ | **3096** ms ± 439.4 [2650–3529, n=3] | **2.332** ms ± 0.253 [2.179–2.625, n=3] | +99.9 % |
| View 32: connect → first chunk (cold) [n11] ↓ | **3178** ms ± 449.3 [2722–3621, n=3] | **728.6** ms ± 49.32 [678.3–776.9, n=3] | +77.1 % |
| View 32: connect → 50 % of tracked view (cold) [n11] ↓ | **41.32** s ± 5.236 [36.69–47.00, n=3] | **10.04** s ± 0.228 [9.855–10.30, n=3] | +75.7 % |
| View 32: connect → inner view (cold) [n12] ↓ | **81.98** s ± 6.834 [77.00–89.77, n=3] | **11.06** s ± 0.079 [10.98–11.12, n=3] | +86.5 % |
| View 32: connect → full view (cold, new world) [n13] ↓ | **85.26** s ± 6.694 [80.29–92.87, n=3] | **11.25** s ± 0.077 [11.16–11.31, n=3] | +86.8 % |
| View 32: connect → full view (warm rejoin) [n11] ↓ | **11.25** s ± 1.623 [9.393–12.40, n=3] | **2.994** s ± 0.003 [2.990–2.996, n=3] | +73.4 % |
| View 32: chunks in the initial tracked view [n14] ↑ | **3725** chunks ± 0.000 [3725–3725, n=3] | **3725** chunks ± 0.000 [3725–3725, n=3] | 0.0 % |
| View 32: effective chunk radius sent [n15] ↑ | **32.00** chunks ± 0.000 [32.00–32.00, n=3] | **32.00** chunks ± 0.000 [32.00–32.00, n=3] | 0.0 % |
| View 32: server CPU time during the cold join ↓ | **325.7** cpu-s ± 22.58 [301.1–345.5, n=3] | **70.14** cpu-s ± 1.427 [68.95–71.72, n=3] | +78.5 % |

## Idle tick performance

| Metric | Original Java | Rust Rewrite | Improvement |
|---|---|---|---|
| Idle TPS (no players) [n16] ↑ | **20.00** ticks/s ± 0.000 [20.00–20.00, n=3] | **20.00** ticks/s ± 0.000 [20.00–20.00, n=3] | 0.0 % |
| Idle MSPT avg [n17] ↓ | **0.147** ms ± 0.025 [0.125–0.175, n=3] | **0.003** ms ± 0.006 [0.000–0.010, n=3] | +97.7 % |
| Idle MSPT p95 [n18] ↓ | **0.194** ms ± 0.067 [0.125–0.258, n=3] | **0.010** ms ± 0.000 [0.010–0.010, n=3] | +94.9 % |
| Idle MSPT p99 [n19] ↓ | **1.592** ms ± 0.325 [1.300–1.942, n=3] | **0.010** ms ± 0.000 [0.010–0.010, n=3] | +99.4 % |
| Idle CPU (avg cores) ↓ | **0.010** cores ± 0.000 [0.010–0.010, n=3] | **0.001** cores ± 0.000 [0.001–0.001, n=3] | +91.3 % |
| Idle RSS (avg) ↓ | **733.0** MiB ± 80.28 [677.5–825.0, n=3] | **61.49** MiB ± 0.271 [61.33–61.81, n=3] | +91.6 % |

## Player scaling (walking bots)

| Metric | Original Java | Rust Rewrite | Improvement |
|---|---|---|---|
| 1 walking players: TPS ↑ | **20.01** ticks/s ± 0.003 [20.00–20.01, n=3] | **20.01** ticks/s ± 0.010 [20.00–20.02, n=3] | 0.0 % |
| 1 walking players: MSPT avg [n20] ↓ | **8.369** ms ± 2.152 [6.058–10.32, n=3] | **0.423** ms ± 0.186 [0.250–0.620, n=3] | +94.9 % |
| 1 walking players: MSPT p95 ↓ | **17.83** ms ± 4.323 [12.98–21.27, n=3] | **1.117** ms ± 0.380 [0.840–1.550, n=3] | +93.7 % |
| 1 walking players: MSPT p99 ↓ | **29.42** ms ± 6.532 [21.88–33.51, n=3] | **9.007** ms ± 4.718 [3.580–12.14, n=3] | +69.4 % |
| 1 walking players: CPU (avg cores) ↓ | **1.267** cores ± 0.139 [1.131–1.409, n=3] | **0.251** cores ± 0.005 [0.246–0.256, n=3] | +80.2 % |
| 1 walking players: RSS avg ↓ | **1106** MiB ± 91.81 [1002–1176, n=3] | **132.0** MiB ± 0.071 [131.9–132.1, n=3] | +88.1 % |
| 1 walking players: bots failed/disconnected ↓ | **0.000** bots ± 0.000 [0.000–0.000, n=3] | **0.000** bots ± 0.000 [0.000–0.000, n=3] | N/A (Java value 0) |
| 10 walking players: TPS [n21] ↑ | **19.91** ticks/s ± 0.153 [19.74–20.01, n=3] | **20.00** ticks/s ± 0.002 [19.99–20.00, n=3] | +0.4 % |
| 10 walking players: MSPT avg [n22] ↓ | **20.04** ms ± 2.040 [17.89–21.95, n=3] | **7.860** ms ± 5.043 [2.040–10.94, n=3] | +60.8 % |
| 10 walking players: MSPT p95 [n21] ↓ | **38.51** ms ± 5.982 [32.43–44.38, n=3] | **43.39** ms ± 36.81 [1.340–69.82, n=3] | **-12.7 %** (regression) |
| 10 walking players: MSPT p99 [n21] ↓ | **108.8** ms ± 32.13 [71.99–131.3, n=3] | **116.2** ms ± 81.42 [22.80–172.2, n=3] | **-6.8 %** (regression) |
| 10 walking players: CPU (avg cores) [n21] ↓ | **3.415** cores ± 0.131 [3.333–3.566, n=3] | **1.525** cores ± 0.978 [0.396–2.090, n=3] | +55.3 % |
| 10 walking players: RSS avg [n21] ↓ | **1528** MiB ± 71.68 [1463–1605, n=3] | **256.1** MiB ± 56.49 [190.9–289.3, n=3] | +83.2 % |
| 10 walking players: bots failed/disconnected [n21] ↓ | **0.000** bots ± 0.000 [0.000–0.000, n=3] | **3.667** bots ± 5.508 [0.000–10.00, n=3] | N/A (Java value 0) |
| 25 walking players: TPS ↑ | **14.98** ticks/s ± 0.297 [14.73–15.31, n=3] | **19.98** ticks/s ± 0.028 [19.95–20.00, n=3] | +33.4 % |
| 25 walking players: MSPT avg [n20] ↓ | **28.92** ms ± 1.583 [27.73–30.72, n=3] | **11.19** ms ± 3.044 [9.190–14.69, n=3] | +61.3 % |
| 25 walking players: MSPT p95 ↓ | **49.13** ms ± 3.740 [46.88–53.45, n=3] | **58.99** ms ± 15.69 [46.90–76.72, n=3] | **-20.1 %** (regression) |
| 25 walking players: MSPT p99 ↓ | **177.8** ms ± 58.70 [135.9–244.9, n=3] | **90.83** ms ± 21.39 [76.56–115.4, n=3] | +48.9 % |
| 25 walking players: CPU (avg cores) ↓ | **4.142** cores ± 0.140 [3.996–4.274, n=3] | **2.488** cores ± 0.251 [2.323–2.777, n=3] | +39.9 % |
| 25 walking players: RSS avg ↓ | **1777** MiB ± 40.22 [1731–1806, n=3] | **334.0** MiB ± 0.990 [332.9–334.9, n=3] | +81.2 % |
| 25 walking players: bots failed/disconnected ↓ | **0.000** bots ± 0.000 [0.000–0.000, n=3] | **0.000** bots ± 0.000 [0.000–0.000, n=3] | N/A (Java value 0) |
| Max sustainable walking players (tested counts) [n23] ↑ | **10.00** players (n=1) | **1.000** players (n=1) | **-90.0 %** (regression) |

## Network

| Metric | Original Java | Rust Rewrite | Improvement |
|---|---|---|---|
| View 8: bytes received for the initial view ↓ | **2.928** MiB ± 0.019 [2.913–2.950, n=3] | **0.570** MiB ± 0.000 [0.570–0.570, n=3] | +80.5 % |
| View 16: bytes received for the initial view ↓ | **9.003** MiB ± 0.072 [8.921–9.059, n=3] | **1.740** MiB ± 0.000 [1.740–1.740, n=3] | +80.7 % |
| View 32: bytes received for the initial view ↓ | **27.52** MiB ± 0.279 [27.27–27.82, n=3] | **5.890** MiB ± 0.000 [5.890–5.890, n=3] | +78.6 % |
| 1 walking players: downstream per player [n24] ↓ | **132.3** KiB/s ± 0.706 [131.6–133.0, n=3] | **23.66** KiB/s ± 0.006 [23.66–23.67, n=3] | +82.1 % |
| 1 walking players: chunks/s per player ↑ | **12.01** chunks/s ± 0.004 [12.01–12.01, n=3] | **12.03** chunks/s ± 0.003 [12.03–12.03, n=3] | +0.2 % |
| 10 walking players: downstream per player [n25] ↓ | **39.39** KiB/s ± 5.015 [33.65–42.94, n=3] | **17.25** KiB/s ± 11.43 [4.052–24.02, n=3] | +56.2 % |
| 10 walking players: chunks/s per player [n21] ↑ | **4.856** chunks/s ± 0.510 [4.277–5.241, n=3] | **10.52** chunks/s ± 6.847 [2.613–14.59, n=3] | +116.6 % |
| 25 walking players: downstream per player [n24] ↓ | **64.93** KiB/s ± 1.502 [63.25–66.15, n=3] | **24.20** KiB/s ± 0.031 [24.16–24.23, n=3] | +62.7 % |
| 25 walking players: chunks/s per player ↑ | **7.377** chunks/s ± 0.161 [7.210–7.531, n=3] | **14.66** chunks/s ± 0.022 [14.64–14.68, n=3] | +98.7 % |

## Startup, save and shutdown

| Metric | Original Java | Rust Rewrite | Improvement |
|---|---|---|---|
| Startup, new world (spawn → management `started`) [n26] ↓ | **12.87** s ± 2.908 [10.39–16.07, n=3] | **0.651** s ± 0.059 [0.616–0.719, n=3] | +94.9 % |
| Startup, existing world ↓ | **8.736** s ± 1.382 [7.675–10.30, n=3] | **0.807** s ± 0.167 [0.617–0.929, n=3] | +90.8 % |
| RSS 5 s after startup (new world) ↓ | **732.2** MiB ± 80.55 [676.2–824.5, n=3] | **61.50** MiB ± 0.247 [61.32–61.79, n=3] | +91.6 % |
| Threads after startup ↓ | **67.67** threads ± 0.577 [67.00–68.00, n=3] | **19.00** threads ± 0.000 [19.00–19.00, n=3] | +71.9 % |
| `save-all flush` after startup + idle ↓ | **0.192** s ± 0.025 [0.164–0.206, n=3] | **0.109** s ± 0.035 [0.088–0.149, n=3] | +43.4 % |
| Stop (console `stop` → process exit) ↓ | **3.340** s ± 0.095 [3.230–3.395, n=3] | **0.331** s ± 0.044 [0.296–0.380, n=3] | +90.1 % |
| Explore ≈1000 chunks: `save-all flush` afterwards ↓ | **1.978** s ± 0.393 [1.578–2.363, n=3] | **5.446** s ± 0.444 [5.109–5.949, n=3] | **-175.3 %** (regression) |
| Explore ≈10000 chunks: `save-all flush` afterwards ↓ | **12.00** s ± 8.119 [2.899–18.50, n=3] | **32.90** s ± 7.712 [26.66–41.52, n=3] | **-174.1 %** (regression) |

### Notes

- **n1**: Stage-equivalent: vanilla 26.3 doCreateBiomes + doFill (noise, aquifers, ore veins) + buildSurface via tools/bench/java/GenBench.java vs the same steps through mc-worldgen's stage API (chunk_biomes, fill_noise, build_surface; `mcrs-bench gen-kernel --stages noise-surface`). No carvers, structures, features, light, scheduler or I/O on either side. Same chunk positions, thread count and CPU set; one warm-up rep per process discarded.
- **n2**: mcrs `ChunkGenerator::generate` as the server calls it: the stage-equivalent steps + conversion to a final chunk (+ carvers only in mc-worldgen builds that have them; the git-HEAD build measured here does not). Rust-only row.
- **n3**: One bot is teleported (console `tp`) through 7 waypoints (square spiral around chunk [500, 500], 8 chunks apart, view 8, y 300) and waits at each until every chunk of its view has arrived; measured from the first view complete to the last. Java runs its full pipeline (structures, carvers, features, light); mcrs terrain only (noise, surface, carvers). Not stage-equivalent.
- **n4**: Should equal the required count; more means the server also sent chunks outside the tracked views
- **n5**: One bot is teleported (console `tp`) through 124 waypoints (square spiral around chunk [500, 500], 8 chunks apart, view 8, y 300) and waits at each until every chunk of its view has arrived; measured from the first view complete to the last. Java runs its full pipeline (structures, carvers, features, light); mcrs terrain only (noise, surface, carvers). Not stage-equivalent.
- **n6**: mcrs `mcrs:pregen/start` radius 16 = 1089 chunks, `--threads 1`; terrain only, saved to disk. Vanilla has no pre-generation command (see explore_* for an end-to-end comparison).
- **n7**: mcrs `mcrs:pregen/start` radius 16 = 1089 chunks, `--threads 8`; terrain only, saved to disk. Vanilla has no pre-generation command (see explore_* for an end-to-end comparison).
- **n8**: mcrs `mcrs:pregen/start` radius 50 = 10201 chunks, `--threads 1`; terrain only, saved to disk. Vanilla has no pre-generation command (see explore_* for an end-to-end comparison).
- **n9**: mcrs `mcrs:pregen/start` radius 50 = 10201 chunks, `--threads 8`; terrain only, saved to disk. Vanilla has no pre-generation command (see explore_* for an end-to-end comparison).
- **n10**: mcrs pregen output read back from its region files (persisted status minecraft:terrain) vs vanilla `terrain` status from the real DedicatedServer chunk pipeline (tools/java-extractor oracle), 289 chunks around (0,0), compared by mc-worldgen-diff. Vanilla terrain = noise + surface + carvers + structure terrain adaptation (beardifier); every block that differs comes from a stage the measured mcrs build does not implement (carvers and beardifier at the measured git HEAD).
- **n11**: All join timings start when the bot opens the TCP connection: vanilla 26.3 already loads spawn chunks during the configuration phase (PrepareSpawnTask), so timing from the play Login packet would hide part of Java's work.
- **n12**: Inner view = vanilla isInViewDistance circle; full view = every chunk the server tracks for the player (ChunkTrackingView.forEach, one ring larger)
- **n13**: Chunks generated on demand. Java: full pipeline (structures, carvers, features, light); mcrs: terrain only. 
- **n14**: Vanilla ChunkTrackingView geometry at the effective radius; the view is complete when all of them arrived
- **n15**: clamp(client view distance, 2, server view distance); Java max 32
- **n16**: Δ`time query gametime` / Δwall time over the window; the two command round-trips limit resolution to roughly ±0.05 TPS
- **n17**: Java: `tick query`; mcrs: `mcrs:metrics`
- **n18**: Java: mean of 100-tick window P95s; mcrs: 1200-tick window
- **n19**: Java: mean of 100-tick window P99s; mcrs: 1200-tick window
- **n20**: Java simulates mobs, block ticks, light etc.; mcrs has no mobs/redstone — not like-for-like
- **n21**: mcrs repetition 3 (raw 036-players-10-rust) lost all 10 bots at t≈28 s ("Invalid move player packet received" after a 950 ms tick, see STATUS cross-team request), so that repetition's tick/CPU/RSS/network values describe a nearly empty server; repetition 1 lost 1 bot. Values are reported unmodified; newer harness versions record such repetitions as failures.
- **n22**: Java simulates mobs, block ticks, light etc.; mcrs has no mobs/redstone — not like-for-like mcrs repetition 3 (raw 036-players-10-rust) lost all 10 bots at t≈28 s ("Invalid move player packet received" after a 950 ms tick, see STATUS cross-team request), so that repetition's tick/CPU/RSS/network values describe a nearly empty server; repetition 1 lost 1 bot. Values are reported unmodified; newer harness versions record such repetitions as failures.
- **n23**: Largest tested count where every repetition kept TPS ≥ 19.5, MSPT p95 ≤ 50 ms and no bot failed. Equal to the largest tested count (25) means the limit was not reached — a lower bound, not a maximum.
- **n24**: Wire bytes (compressed) received by each bot during the window
- **n25**: Wire bytes (compressed) received by each bot during the window mcrs repetition 3 (raw 036-players-10-rust) lost all 10 bots at t≈28 s ("Invalid move player packet received" after a 950 ms tick, see STATUS cross-team request), so that repetition's tick/CPU/RSS/network values describe a nearly empty server; repetition 1 lost 1 bot. Values are reported unmodified; newer harness versions record such repetitions as failures.
- **n26**: Java prepares its spawn area with the full pipeline; mcrs generates terrain only

### ¹ N/A details

- `gen_exact_biomes_pct — Java`: reference (vanilla pipeline)
- `gen_exact_blocks_pct — Java`: reference (vanilla pipeline)
- `gen_exact_heightmaps_pct — Java`: reference (vanilla pipeline)
- `kernel_10000_t4_mcrs_terrain_chunks_per_s — Java`: GenBench runs no vanilla carvers in isolation (they need a WorldGenRegion); compare the stage-equivalent row above
- `kernel_10000_t8_mcrs_terrain_chunks_per_s — Java`: GenBench runs no vanilla carvers in isolation (they need a WorldGenRegion); compare the stage-equivalent row above
- `kernel_1000_t1_mcrs_terrain_chunks_per_s — Java`: GenBench runs no vanilla carvers in isolation (they need a WorldGenRegion); compare the stage-equivalent row above
- `kernel_1000_t4_mcrs_terrain_chunks_per_s — Java`: GenBench runs no vanilla carvers in isolation (they need a WorldGenRegion); compare the stage-equivalent row above
- `kernel_1000_t8_mcrs_terrain_chunks_per_s — Java`: GenBench runs no vanilla carvers in isolation (they need a WorldGenRegion); compare the stage-equivalent row above
- `pregen_10000_t1_chunks_per_s — Java`: vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage-equivalent)
- `pregen_10000_t1_cpu_s — Java`: vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage-equivalent)
- `pregen_10000_t1_disk_write_mb — Java`: vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage-equivalent)
- `pregen_10000_t1_peak_rss_mb — Java`: vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage-equivalent)
- `pregen_10000_t1_world_mb — Java`: vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage-equivalent)
- `pregen_10000_t8_chunks_per_s — Java`: vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage-equivalent)
- `pregen_10000_t8_cpu_s — Java`: vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage-equivalent)
- `pregen_10000_t8_disk_write_mb — Java`: vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage-equivalent)
- `pregen_10000_t8_peak_rss_mb — Java`: vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage-equivalent)
- `pregen_10000_t8_world_mb — Java`: vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage-equivalent)
- `pregen_1000_t1_chunks_per_s — Java`: vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage-equivalent)
- `pregen_1000_t1_cpu_s — Java`: vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage-equivalent)
- `pregen_1000_t1_disk_write_mb — Java`: vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage-equivalent)
- `pregen_1000_t1_peak_rss_mb — Java`: vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage-equivalent)
- `pregen_1000_t1_world_mb — Java`: vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage-equivalent)
- `pregen_1000_t8_chunks_per_s — Java`: vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage-equivalent)
- `pregen_1000_t8_cpu_s — Java`: vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage-equivalent)
- `pregen_1000_t8_disk_write_mb — Java`: vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage-equivalent)
- `pregen_1000_t8_peak_rss_mb — Java`: vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage-equivalent)
- `pregen_1000_t8_world_mb — Java`: vanilla 26.3 has no pre-generation command; see explore_* (end-to-end) and kernel_* (stage-equivalent)

## Charts

### Generation kernel throughput (stage-equivalent)

![Generation kernel throughput (stage-equivalent)](charts/preliminary-generation-kernel.svg)

### Generation through the server (not stage-equivalent)

![Generation through the server (not stage-equivalent)](charts/preliminary-generation-server.svg)

### Server CPU usage

![Server CPU usage](charts/preliminary-cpu.svg)

### Server memory (RSS)

![Server memory (RSS)](charts/preliminary-ram.svg)

### Ticks per second

![Ticks per second](charts/preliminary-tps.svg)

### Milliseconds per tick (average)

![Milliseconds per tick (average)](charts/preliminary-mspt.svg)

### Player scaling

![Player scaling](charts/preliminary-players-scaling.svg)

### View-distance scaling

![View-distance scaling](charts/preliminary-view-distance.svg)

### Network bandwidth per player

![Network bandwidth per player](charts/preliminary-network.svg)

## Repeatability

Coefficient of variation (stddev / mean) per side; > 10 % is flagged ⚠️.

| Metric | Java samples | Java CV | mcrs samples | mcrs CV |
|---|---|---|---|---|
| `gen_exact_blocks_pct` | – | – | 99.08 | – |
| `gen_exact_biomes_pct` | – | – | 100.0 | – |
| `gen_exact_heightmaps_pct` | – | – | 99.32 | – |
| `kernel_1000_t1_chunks_per_s` | 73.20, 86.36, 102.7 | 16.9 % ⚠️ | 117.3, 121.3, 130.2 | 5.4 % |
| `kernel_1000_t1_peak_rss_mb` | 631.8 | – | 58.19 | – |
| `kernel_1000_t1_mcrs_terrain_chunks_per_s` | – | – | 102.3, 112.0, 125.3 | 10.2 % ⚠️ |
| `kernel_1000_t4_chunks_per_s` | 269.3, 286.8, 356.4 | 15.1 % ⚠️ | 408.1, 448.0, 429.5 | 4.7 % |
| `kernel_1000_t4_peak_rss_mb` | 785.3 | – | 67.96 | – |
| `kernel_1000_t4_mcrs_terrain_chunks_per_s` | – | – | 376.5, 420.8, 469.3 | 11.0 % ⚠️ |
| `kernel_1000_t8_chunks_per_s` | 246.1, 286.2, 324.5 | 13.7 % ⚠️ | 371.9, 425.7, 540.5 | 19.3 % ⚠️ |
| `kernel_1000_t8_peak_rss_mb` | 950.7 | – | 83.91 | – |
| `kernel_1000_t8_mcrs_terrain_chunks_per_s` | – | – | 409.1, 443.4, 496.6 | 9.8 % |
| `kernel_10000_t4_chunks_per_s` | 217.1, 222.0, 265.7 | 11.4 % ⚠️ | 414.3, 403.9, 398.6 | 2.0 % |
| `kernel_10000_t4_peak_rss_mb` | 1401 | – | 69.41 | – |
| `kernel_10000_t4_mcrs_terrain_chunks_per_s` | – | – | 313.6, 351.9, 343.4 | 6.0 % |
| `kernel_10000_t8_chunks_per_s` | 319.2, 294.7, 285.1 | 5.9 % | 426.8, 431.1, 438.9 | 1.4 % |
| `kernel_10000_t8_peak_rss_mb` | 1399 | – | 87.80 | – |
| `kernel_10000_t8_mcrs_terrain_chunks_per_s` | – | – | 441.0, 443.7, 451.6 | 1.2 % |
| `explore_1000_chunks_per_s` | 44.80, 40.90, 36.40 | 10.3 % ⚠️ | 323.5, 330.9, 269.6 | 10.9 % ⚠️ |
| `explore_1000_seconds` | 16.25, 17.80, 20.00 | 10.5 % ⚠️ | 2.250, 2.200, 2.700 | 11.6 % ⚠️ |
| `explore_1000_chunks` | 728.0, 728.0, 728.0 | 0.0 % | 728.0, 728.0, 728.0 | 0.0 % |
| `explore_1000_cpu_s` | 45.42, 48.07, 55.34 | 10.4 % ⚠️ | 15.68, 15.27, 17.22 | 6.4 % |
| `explore_1000_peak_rss_mb` | 1906, 1215, 1141 | 29.7 % ⚠️ | 165.5, 165.3, 165.8 | 0.1 % |
| `explore_1000_disk_write_mb` | 122.9, 118.7, 122.5 | 1.9 % | 16.40, 16.40, 16.37 | 0.1 % |
| `explore_1000_world_mb` | 31.65, 31.52, 31.68 | 0.3 % | 5.480, 5.480, 5.480 | 0.0 % |
| `explore_10000_chunks_per_s` | 44.37, 48.58, 42.23 | 7.2 % | 240.1, 258.3, 268.7 | 5.7 % |
| `explore_10000_seconds` | 218.9, 199.9, 230.0 | 7.0 % | 40.45, 37.60, 36.15 | 5.7 % |
| `explore_10000_chunks` | 9712, 9712, 9712 | 0.0 % | 9712, 9712, 9712 | 0.0 % |
| `explore_10000_cpu_s` | 514.0, 475.7, 542.8 | 6.6 % | 170.9, 184.1, 172.2 | 4.1 % |
| `explore_10000_peak_rss_mb` | 2054, 1757, 2136 | 10.1 % ⚠️ | 560.7, 570.0, 579.0 | 1.6 % |
| `explore_10000_disk_write_mb` | 735.4, 734.7, 728.1 | 0.5 % | 123.7, 121.7, 121.7 | 0.9 % |
| `explore_10000_world_mb` | 131.0, 131.3, 130.5 | 0.3 % | 40.68, 40.68, 40.68 | 0.0 % |
| `pregen_1000_t1_chunks_per_s` | – | – | 56.30, 93.39, 93.35 | 26.4 % ⚠️ |
| `pregen_1000_t1_cpu_s` | – | – | 12.20, 10.93, 10.97 | 6.4 % |
| `pregen_1000_t1_peak_rss_mb` | – | – | 71.10, 84.30, 84.24 | 9.5 % |
| `pregen_1000_t1_disk_write_mb` | – | – | 12.91, 12.91, 12.91 | 0.0 % |
| `pregen_1000_t1_world_mb` | – | – | 4.288, 4.288, 4.288 | 0.0 % |
| `pregen_1000_t8_chunks_per_s` | – | – | 260.7, 289.7, 325.6 | 11.1 % ⚠️ |
| `pregen_1000_t8_cpu_s` | – | – | 18.23, 17.63, 17.24 | 2.8 % |
| `pregen_1000_t8_peak_rss_mb` | – | – | 102.2, 103.0, 103.2 | 0.5 % |
| `pregen_1000_t8_disk_write_mb` | – | – | 12.91, 12.91, 12.83 | 0.4 % |
| `pregen_1000_t8_world_mb` | – | – | 4.288, 4.288, 4.288 | 0.0 % |
| `pregen_10000_t1_chunks_per_s` | – | – | 81.87, 47.84, 47.25 | 33.6 % ⚠️ |
| `pregen_10000_t1_cpu_s` | – | – | 110.7, 125.0, 134.8 | 9.8 % |
| `pregen_10000_t1_peak_rss_mb` | – | – | 84.27, 84.59, 84.25 | 0.2 % |
| `pregen_10000_t1_disk_write_mb` | – | – | 119.7, 119.7, 119.6 | 0.0 % |
| `pregen_10000_t1_world_mb` | – | – | 39.98, 39.98, 39.98 | 0.0 % |
| `pregen_10000_t8_chunks_per_s` | – | – | 177.4, 185.0, 283.7 | 27.5 % ⚠️ |
| `pregen_10000_t8_cpu_s` | – | – | 196.6, 199.6, 177.4 | 6.3 % |
| `pregen_10000_t8_peak_rss_mb` | – | – | 152.0, 142.5, 162.7 | 6.6 % |
| `pregen_10000_t8_disk_write_mb` | – | – | 119.6, 119.6, 119.0 | 0.3 % |
| `pregen_10000_t8_world_mb` | – | – | 39.98, 39.98, 39.98 | 0.0 % |
| `join_v8_login_ms` | 3211, 3587, 3516 | 5.8 % | 2.971, 3.030, 6.018 | 43.5 % ⚠️ |
| `join_v8_first_chunk_ms` | 3303, 3702, 3617 | 5.9 % | 916.9, 861.3, 1000 | 7.6 % |
| `join_v8_half_view_s` | 8.418, 9.311, 10.49 | 11.0 % ⚠️ | 1.216, 1.108, 1.337 | 9.4 % |
| `join_v8_inner_view_s` | 11.50, 12.02, 14.39 | 12.2 % ⚠️ | 1.219, 1.121, 1.340 | 9.0 % |
| `join_v8_full_view_s` | 13.76, 13.31, 16.99 | 13.7 % ⚠️ | 1.221, 1.123, 1.342 | 8.9 % |
| `join_v8_full_view_warm_s` | 1.847, 0.934, 2.546 | 45.5 % ⚠️ | 0.312, 0.290, 0.308 | 3.8 % |
| `join_v8_chunks` | 329.0, 329.0, 329.0 | 0.0 % | 329.0, 329.0, 329.0 | 0.0 % |
| `join_v8_effective_radius` | 8.000, 8.000, 8.000 | 0.0 % | 8.000, 8.000, 8.000 | 0.0 % |
| `join_v8_cold_cpu_s` | 70.23, 68.74, 81.33 | 9.4 % | 7.290, 7.130, 7.190 | 1.1 % |
| `join_v16_login_ms` | 6348, 4115, 4455 | 24.2 % ⚠️ | 3.459, 2.487, 3.283 | 16.8 % ⚠️ |
| `join_v16_first_chunk_ms` | 6607, 4205, 4574 | 25.2 % ⚠️ | 857.7, 841.9, 889.8 | 2.8 % |
| `join_v16_half_view_s` | 33.88, 21.71, 23.84 | 24.6 % ⚠️ | 3.360, 3.124, 3.342 | 4.0 % |
| `join_v16_inner_view_s` | 50.71, 40.92, 37.07 | 16.4 % ⚠️ | 3.394, 3.155, 3.378 | 4.0 % |
| `join_v16_full_view_s` | 53.53, 43.87, 39.81 | 15.4 % ⚠️ | 3.396, 3.157, 3.380 | 4.0 % |
| `join_v16_full_view_warm_s` | 6.090, 5.948, 3.075 | 33.8 % ⚠️ | 0.872, 0.882, 0.874 | 0.6 % |
| `join_v16_chunks` | 1057, 1057, 1057 | 0.0 % | 1057, 1057, 1057 | 0.0 % |
| `join_v16_effective_radius` | 16.00, 16.00, 16.00 | 0.0 % | 16.00, 16.00, 16.00 | 0.0 % |
| `join_v16_cold_cpu_s` | 181.4, 163.6, 170.6 | 5.2 % | 22.52, 21.18, 22.29 | 3.3 % |
| `join_v32_login_ms` | 3529, 3109, 2650 | 14.2 % ⚠️ | 2.179, 2.193, 2.625 | 10.9 % ⚠️ |
| `join_v32_first_chunk_ms` | 3621, 3191, 2722 | 14.1 % ⚠️ | 678.3, 730.6, 776.9 | 6.8 % |
| `join_v32_half_view_s` | 47.00, 40.25, 36.69 | 12.7 % ⚠️ | 9.855, 9.977, 10.30 | 2.3 % |
| `join_v32_inner_view_s` | 89.77, 79.18, 77.00 | 8.3 % | 10.98, 11.09, 11.12 | 0.7 % |
| `join_v32_full_view_s` | 92.87, 82.61, 80.29 | 7.9 % | 11.16, 11.28, 11.31 | 0.7 % |
| `join_v32_full_view_warm_s` | 12.40, 11.95, 9.393 | 14.4 % ⚠️ | 2.995, 2.990, 2.996 | 0.1 % |
| `join_v32_chunks` | 3725, 3725, 3725 | 0.0 % | 3725, 3725, 3725 | 0.0 % |
| `join_v32_effective_radius` | 32.00, 32.00, 32.00 | 0.0 % | 32.00, 32.00, 32.00 | 0.0 % |
| `join_v32_cold_cpu_s` | 345.5, 330.4, 301.1 | 6.9 % | 68.95, 69.74, 71.72 | 2.0 % |
| `startup_fresh_s` | 16.07, 12.16, 10.39 | 22.6 % ⚠️ | 0.719, 0.617, 0.616 | 9.1 % |
| `startup_existing_s` | 10.30, 8.234, 7.675 | 15.8 % ⚠️ | 0.617, 0.875, 0.929 | 20.7 % ⚠️ |
| `startup_rss_mb` | 824.5, 695.8, 676.2 | 11.0 % ⚠️ | 61.32, 61.79, 61.40 | 0.4 % |
| `startup_threads` | 68.00, 68.00, 67.00 | 0.9 % | 19.00, 19.00, 19.00 | 0.0 % |
| `save_flush_fresh_s` | 0.164, 0.206, 0.206 | 12.8 % ⚠️ | 0.149, 0.088, 0.090 | 32.2 % ⚠️ |
| `stop_s` | 3.230, 3.394, 3.395 | 2.9 % | 0.296, 0.380, 0.316 | 13.2 % ⚠️ |
| `explore_1000_save_s` | 1.992, 2.363, 1.578 | 19.9 % ⚠️ | 5.109, 5.278, 5.949 | 8.2 % |
| `explore_10000_save_s` | 18.50, 2.899, 14.61 | 67.7 % ⚠️ | 41.52, 30.50, 26.66 | 23.4 % ⚠️ |
| `join_v8_cold_mib` | 2.913, 2.950, 2.921 | 0.7 % | 0.570, 0.570, 0.570 | 0.0 % |
| `join_v16_cold_mib` | 9.059, 9.028, 8.921 | 0.8 % | 1.740, 1.740, 1.740 | 0.0 % |
| `join_v32_cold_mib` | 27.82, 27.27, 27.46 | 1.0 % | 5.890, 5.890, 5.890 | 0.0 % |
| `players_1_kib_s_per_player` | 132.5, 131.6, 133.0 | 0.5 % | 23.66, 23.67, 23.67 | 0.0 % |
| `players_1_chunks_s_per_player` | 12.01, 12.01, 12.01 | 0.0 % | 12.03, 12.03, 12.03 | 0.0 % |
| `players_10_kib_s_per_player` | 33.65, 41.58, 42.94 | 12.7 % ⚠️ | 23.67, 24.02, 4.052 | 66.3 % ⚠️ |
| `players_10_chunks_s_per_player` | 4.277, 5.049, 5.241 | 10.5 % ⚠️ | 14.35, 14.59, 2.613 | 65.1 % ⚠️ |
| `players_25_kib_s_per_player` | 65.39, 66.15, 63.25 | 2.3 % | 24.16, 24.21, 24.23 | 0.1 % |
| `players_25_chunks_s_per_player` | 7.390, 7.531, 7.210 | 2.2 % | 14.64, 14.67, 14.68 | 0.2 % |
| `idle_tps` | 20.00, 20.00, 20.00 | 0.0 % | 20.00, 20.00, 20.00 | 0.0 % |
| `idle_mspt_avg` | 0.175, 0.142, 0.125 | 17.3 % ⚠️ | 0.000, 0.000, 0.010 | 173.2 % ⚠️ |
| `idle_mspt_p95` | 0.258, 0.200, 0.125 | 34.4 % ⚠️ | 0.010, 0.010, 0.010 | 0.0 % |
| `idle_mspt_p99` | 1.942, 1.533, 1.300 | 20.4 % ⚠️ | 0.010, 0.010, 0.010 | 0.0 % |
| `idle_cpu_cores` | 0.010, 0.010, 0.010 | 4.2 % | 0.001, 0.001, 0.001 | 28.6 % ⚠️ |
| `idle_rss_mb` | 825.0, 696.4, 677.5 | 11.0 % ⚠️ | 61.35, 61.81, 61.33 | 0.4 % |
| `players_1_tps` | 20.01, 20.00, 20.01 | 0.0 % | 20.02, 20.02, 20.00 | 0.0 % |
| `players_1_mspt_avg` | 10.32, 8.733, 6.058 | 25.7 % ⚠️ | 0.250, 0.400, 0.620 | 44.0 % ⚠️ |
| `players_1_mspt_p95` | 21.27, 19.24, 12.98 | 24.2 % ⚠️ | 0.840, 0.960, 1.550 | 34.0 % ⚠️ |
| `players_1_mspt_p99` | 33.51, 32.86, 21.88 | 22.2 % ⚠️ | 3.580, 12.14, 11.30 | 52.4 % ⚠️ |
| `players_1_cpu_cores` | 1.409, 1.261, 1.131 | 11.0 % ⚠️ | 0.246, 0.256, 0.251 | 2.2 % |
| `players_1_rss_mb` | 1176, 1139, 1002 | 8.3 % | 132.1, 132.0, 131.9 | 0.1 % |
| `players_1_failures` | 0.000, 0.000, 0.000 | – | 0.000, 0.000, 0.000 | – |
| `players_10_tps` | 19.74, 20.01, 19.99 | 0.8 % | 19.99, 20.00, 20.00 | 0.0 % |
| `players_10_mspt_avg` | 21.95, 20.29, 17.89 | 10.2 % ⚠️ | 10.60, 10.94, 2.040 | 64.2 % ⚠️ |
| `players_10_mspt_p95` | 44.38, 38.71, 32.43 | 15.5 % ⚠️ | 59.00, 69.82, 1.340 | 84.8 % ⚠️ |
| `players_10_mspt_p99` | 131.3, 123.1, 71.99 | 29.5 % ⚠️ | 153.6, 172.2, 22.80 | 70.1 % ⚠️ |
| `players_10_cpu_cores` | 3.566, 3.346, 3.333 | 3.8 % | 2.090, 2.090, 0.396 | 64.1 % ⚠️ |
| `players_10_rss_mb` | 1605, 1463, 1515 | 4.7 % | 289.3, 288.1, 190.9 | 22.1 % ⚠️ |
| `players_10_failures` | 0.000, 0.000, 0.000 | – | 1.000, 0.000, 10.00 | 150.2 % ⚠️ |
| `players_25_tps` | 14.73, 15.31, 14.91 | 2.0 % | 19.95, 20.00, 20.00 | 0.1 % |
| `players_25_mspt_avg` | 28.32, 30.72, 27.73 | 5.5 % | 14.69, 9.680, 9.190 | 27.2 % ⚠️ |
| `players_25_mspt_p95` | 47.08, 53.45, 46.88 | 7.6 % | 76.72, 46.90, 53.35 | 26.6 % ⚠️ |
| `players_25_mspt_p99` | 135.9, 244.9, 152.5 | 33.0 % ⚠️ | 115.4, 76.56, 80.51 | 23.5 % ⚠️ |
| `players_25_cpu_cores` | 3.996, 4.274, 4.157 | 3.4 % | 2.777, 2.323, 2.364 | 10.1 % ⚠️ |
| `players_25_rss_mb` | 1731, 1806, 1792 | 2.3 % | 332.9, 334.1, 334.9 | 0.3 % |
| `players_25_failures` | 0.000, 0.000, 0.000 | – | 0.000, 0.000, 0.000 | – |
| `players_max_sustainable` | 10.00 | – | 1.000 | – |

## Exact command lines (first of each kind; all in raw/commands.txt)

```
[kernel-1000-t1-java-noise-surface] cwd=/home/riyadm/Downloads/Minecraft server Rust/run/bench/genbench/work :: taskset -c 0-7 /usr/bin/java -Xmx4G -cp '<genbench classpath>' GenBench bench minecraft:overworld 12345 1 1000 3 1
[kernel-10000-t4-java-noise-surface] cwd=/home/riyadm/Downloads/Minecraft server Rust/run/bench/genbench/work :: taskset -c 0-7 /usr/bin/java -Xmx4G -cp '<genbench classpath>' GenBench bench minecraft:overworld 12345 4 10000 3 1
[001-lifecycle-java] cwd=/home/riyadm/Downloads/Minecraft server Rust/run/bench/servers/001-lifecycle-java :: systemd-run --user --scope -q --collect --unit=mcrs-bench-930245-0 -p MemoryMax=6G -p MemorySwapMax=0 -- taskset -c 0-7 /usr/bin/java -Xmx4G -jar '/home/riyadm/Downloads/Minecraft server Rust/server.jar' nogui
[007-join-v8-java] cwd=/home/riyadm/Downloads/Minecraft server Rust/run/bench/servers/007-join-v8-java :: systemd-run --user --scope -q --collect --unit=mcrs-bench-930245-12 -p MemoryMax=6G -p MemorySwapMax=0 -- taskset -c 0-7 /usr/bin/java -Xmx4G -jar '/home/riyadm/Downloads/Minecraft server Rust/server.jar' nogui
[025-players-1-java] cwd=/home/riyadm/Downloads/Minecraft server Rust/run/bench/servers/025-players-1-java :: systemd-run --user --scope -q --collect --unit=mcrs-bench-930245-30 -p MemoryMax=6G -p MemorySwapMax=0 -- taskset -c 0-7 /usr/bin/java -Xmx4G -jar '/home/riyadm/Downloads/Minecraft server Rust/server.jar' nogui
[043-explore-1000-java] cwd=/home/riyadm/Downloads/Minecraft server Rust/run/bench/servers/043-explore-1000-java :: systemd-run --user --scope -q --collect --unit=mcrs-bench-930245-48 -p MemoryMax=6G -p MemorySwapMax=0 -- taskset -c 0-7 /usr/bin/java -Xmx4G -jar '/home/riyadm/Downloads/Minecraft server Rust/server.jar' nogui
[055-pregen-1000-t1-rust] cwd=/home/riyadm/Downloads/Minecraft server Rust/run/bench/servers/055-pregen-1000-t1-rust :: systemd-run --user --scope -q --collect --unit=mcrs-bench-930245-60 -p MemoryMax=6G -p MemorySwapMax=0 -- taskset -c 0-7 /home/riyadm/.cache/mcrs-target/bench-ws/release/mcrs --nogui --universe '/home/riyadm/Downloads/Minecraft server Rust/run/bench/servers/055-pregen-1000-t1-rust' --vanilla '/home/riyadm/Downloads/Minecraft server Rust/server.jar' --threads 1
[067-correctness-rust] cwd=/home/riyadm/Downloads/Minecraft server Rust/run/bench/servers/067-correctness-rust :: systemd-run --user --scope -q --collect --unit=mcrs-bench-930245-72 -p MemoryMax=6G -p MemorySwapMax=0 -- taskset -c 0-7 /home/riyadm/.cache/mcrs-target/bench-ws/release/mcrs --nogui --universe '/home/riyadm/Downloads/Minecraft server Rust/run/bench/servers/067-correctness-rust' --vanilla '/home/riyadm/Downloads/Minecraft server Rust/server.jar'
```

## Caveats

mcrs implements only part of the game: no carvers, features, structures, mobs/entities, redstone, fluids ticking or full lighting (sky light is vertical-only). The official server does all of that work in the same runs. Rows marked as stage-equivalent (generation kernel, correctness) compare identical work; every other row compares a complete server against a partial one. MSPT percentiles are computed differently per side (Java `tick query` 100-tick windows vs mcrs:metrics 1200-tick window). The machine was shared with other agents' builds and tests while measuring.

