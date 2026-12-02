# inkdrv

Fast e-ink refresh for the **Kindle Basic 3** (10th generation, firmware 5.16.21) in **KOReader**.

inkdrv is a Linux kernel module (a C shim around a `no_std` Rust core) that borrows the Kindle's e-ink controller from Amazon's driver while pages and menus change. It drives only the pixels that change, 136 times a second, with per-pixel pushes the controller plays in hardware:
- **black and white**, with blue-noise dithering;
- or **8 gray tones**, from a camera-measured model of this panel.

Typical results on the device:
- a change starts on the panel ~30 ms after KOReader asks (~16 ms to take the display over after a pause);
- trails at the camera's noise floor;
- the screen handed back to the stock driver, picture included, for its flashing refreshes.

- **Install:** download `inkdrv-<version>.zip` from the releases, unzip it at the Kindle's root, restart KOReader and tick **Screen → Fast refresh (inkdrv)**. Details and troubleshooting: [koplugin/INSTALL.md](koplugin/INSTALL.md).
- **Build:** see "Build" below, and `release.sh`.
- **License:** GPL-2.0 ([LICENSE](LICENSE)).

Only this device and firmware are supported; the plugin checks and refuses anything else. Use at your own risk: it drives the display hardware directly.

The rest of this file is the development record: phases, measurements, procedures.

---

A per-pixel e-ink drive for the Kindle Basic 3. It borrows the i.MX6SLL EPDC from Amazon's `mxc_epdc_v2_fb` while a client holds `/dev/inkdrv`, and hands it back for stock refreshes.

The waveform is a library of drive sequences. The CPU writes each pixel's working-buffer entry (row + LUT) once per change, and the hardware plays it. There's no PXP, and unchanged pixels are never driven.

The plan is in `~/.claude/plans/let-s-plan-a-full-logical-penguin-of-7837f215-fde3-45e5-b406-92ac6ca774fd.md`. Measured hardware facts and the Phase 0 decisions are in `docs/hw-facts.md`.

## Layout

| Path | What |
|---|---|
| `core/` | `inkcore`, `no_std`: geometry, WB entries, waveform builder, sequence libraries, LUT ring, engine, ABI |
| `kmod/rs/` | `inkrs`: the C API over `inkcore`, linked into the module as one object |
| `kmod/c/` | Kernel glue: `/dev/inkdrv`, frame thread, borrow and handback (`ink_stock.c`) |
| `sim/` | `inksim`: EPDC emulator driven by the real engine; invariant tests |
| `tool/` | `inkctl`: static ARM CLI (`demo`, `cycles`, `stats`) |
| `probe/` | Phase 0 hardware probes (`inkprobe.ko`, `session.sh`, `mkwfm.py`) |

## Build (in the `dev` toolbox)

Scripts that reach the Kindle use `KINDLE_SSH` (default `root@kindle`): set it, e.g. `export KINDLE_SSH=root@192.0.2.10`, or define a `kindle` host in `~/.ssh/config`. KOReader's SSH server listens on port 2222.

```sh
export KBUILD=<scratch>/kbuild
export KINDLE_TC=<koxtoolchain kindlehf>/x-tools/arm-kindlehf-linux-gnueabihf/bin
kmod/prepare_kbuild.sh        # once per KBUILD dir: kernel tree + verified Module.symvers
cargo test --release -p inkcore -p inksim
kmod/build.sh                 # -> kmod/inkdrv.ko, gated by kmod/check_ko.sh
cargo build --release -p inkctl --target armv7-unknown-linux-musleabihf
```

`check_ko.sh` rejects:
- relocations the 4.1 ARM loader can't handle;
- imports without a CRC;
- VFP/NEON outside `neon_*` functions;
- stack frames over 512 bytes;
- constructors or TLS;
- a vermagic or `struct module` size that differs from stock.

It also reports software-divide call sites.

## Run (on the Kindle, as root)

```sh
insmod /mnt/us/inkdrv/inkdrv.ko [lut_cap=40] [drive=12] [pixclk_hz=40000000] [vblank_extra=8]
/mnt/us/inkdrv/inkctl demo 10     # bouncing square, then counters
/mnt/us/inkdrv/inkctl cycles 100  # acquire/draw/erase/release, stock GC16 flash every 10
rmmod inkdrv
```

Nothing persists; a reboot restores the stock state. Keep the concurrent LUTs ≤ 47 at the stock blanking: a TCE underrun needs a reboot (docs/hw-facts.md).

## Status

| Phase | Status |
|---|---|
| 0, toolchain and probes | Done |
| 1, borrow skeleton | Done, 2026-11-30 (two items deferred, below) |
| 2, frame rate | Done, 2026-11-30: 136 Hz |
| 3, full bw mode | Done, 2026-12-01: pushes 28/24, trails at the camera floor, 30-min soak, temperature guard |
| 4, KOReader plugin | Done, 2026-12-01: picture hand-back, plugin in daily use, 500 hand-back cycles, 9 suspends |
| 6, speed and robustness | Done, 2026-12-01: takeover 93 → ~16 ms, faster ingest/commit, busy guard, start cap, DC balance, stock-WB-in-place fallback, telemetry |
| 5, 8-tone gray | Done, 2026-12-01: measured model, library (rms 0.21 tones on the panel), Gray8 in the driver (rms 0.26 through it), plugin checkbox |

Phase 1 results on the device:

| Check | Result |
|---|---|
| 1000 acquire/draw/erase/release cycles | 738 s, 100 stock GC16 flashes all fine; 43 376 frames, 0 missed; 29.6 M pixels started, all parked; 0 LUT starvation; 0 underruns |
| Demo (bouncing 120 px square, 30 app frames/s, 10 s) | 85 scans/s back to back, one LUT per frame; tick max 1.9 ms, ingest max 4.4 ms |
| `kill -9` of the client | The driver hands back on fd close; stock refreshes work |
| Suspend while borrowed (`rtcwake -d rtc1 -m mem`, 10 cycles) | The PM notifier hands back before the freeze; resume clean; stock check fine every time |
| Simulator soak | 100 000 random frames: no stale replays, no driving toward the shown tone, WB copy exact, converged |

Deferred:
- A camera comparison after a flash against a stock-only baseline. The stock check covers function, not looks.
- Exporting our tones into the stock WB at handback. Phase 4 needs it for non-flash stock refreshes; today a flash follows.

## Phase 2: frame rate (done, 2026-11-30)

- **Ladders** (camera, `probe/ladder.py`): 85, 97, 113, 136 and 170 Hz all drive cleanly. White → black takes ~75–80 ms at any rate; faster frames give finer steps. Details in `docs/hw-facts.md` and `docs/phase2/`.
- **Chosen: 136 Hz.** `inkdrv` borrows at a 40 MHz pixel clock plus 8 vblank lines: 7 453 µs frames, 134.2 Hz.
- **Soak:** a 760 s demo ran 102 070 frames with 0 underruns, 0 LUT starvation and 9 missed frames (0.009%). All 74.3 M started pixels parked. The clock was back at 25 MHz after handback.

## Phase 3: full bw mode (in progress, 2026-11-30)

**Built:**
- **Blue-noise mask:** 64×64, void-and-cluster (`tool/gen_mask.py` → `core/src/mask.rs`). 0.3% same-colour 2×2 clumps vs 13% for random.
- **Push model:** the 136 Hz ladders as curves, with position/progress tables in 1/16-frame steps. Full pushes are 12 frames to black and 14 to white; rows are "push toward tone t for n frames".
- **Retargeting** (Paperboy-style): a pixel mid-push gets its level estimated from frames delivered, then exactly the push that takes it to the new target. A pixel already at its target rail is never driven.
- **Timing:** ticks run 1.2 ms before the frame end (`tick_lead_us`), so a new LUT starts at the very next boundary.
- **CPU:** the Lab126 `cpufreq_override` hook (also used by touch) holds full CPU speed while content changes, at most once a second.
- **Ingest** in tile-aligned 16×16 blocks, and the uncached WB written in 32-byte row bursts.
- **Stats:** averages and submit→start latency; `inkctl bench` runs full-screen flips.

**Simulator:** 7 tests plus a 20 000-frame soak. Covered: exact landing after a mid-push reversal, retarget-storm convergence, dithering, no stale replays, no push toward the level already shown, and every pixel's ink exactly at target after settling.

**Device:**

| Workload | Result |
|---|---|
| Demo, 10 s | 0 underruns, 0 starvation, 0 missed frames, ~124 k retargets |
| Per tick, demo | 0.25 ms average |
| Ingest, demo | 1.0 ms average |
| Submit → LUT start, demo | 4.4 ms average, under 10 ms max: meets "≤ 1 frame + 3 ms" |
| Full-screen flip, ingest | ~15 ms |
| Full-screen flip, commit | ~24 ms |
| Full-screen flip, settled | 170 ms after submit |

**CPU** (10 s demo, `/proc` jiffies, 2026-12-01):

| Setting | Driver thread | Whole CPU busy, incl. demo | Avg latency |
|---|---|---|---|
| 136 Hz, spinning frame wait | 7.6% | 11% | 3.8 ms |
| 85 Hz, spinning frame wait | 5.6% | 9% | 5.9 ms |
| **136 Hz, sleeping frame wait (now)** | **2.6%** | **6%** | 3.9 ms |

- The frame wait now anchors on the exact period and sleeps until just past the predicted frame end; it spins only at the start of a run.
- When nothing changes, the driver uses no CPU.
- The CPU boost changes clock speed, not CPU time.

**Open:**
- The full-screen ingest budget (≤ 4 ms) isn't met. Planned for Phase 6: NEON block kernels and/or physically contiguous planes (vmalloc's 4 KB pages thrash the TLB on panel-row access), or spreading a huge commit over frames.
- Trails against kdc. inkdrv alone was measured on 2026-12-01 (camera, `inkctl demo 10` on the trail page, KOReader paused):
  - **inkdrv** with the default `drive_white=14`: 2.8% mean |diff| against a GC16 redraw of the same page, 7.1% of pixels off by >5%, none by >10%.
  - The residue is signed dark: on a 9×9 blur, p1 −5.7%, median −2.4%. It sits in diagonal bands along the square's paths, which end about 5% short of GC16 white, under one 16-tone step (6.7%).
  - **Noise floor** (two photos of the same clean page): 1.0% mean, 0.01% of pixels off by >5%, ±1% signed.
  - **`drive_white=15`** (the 4-bit row maximum): 3.2% mean, no better, so the push isn't too short. The likely cause is the panel's black history, which GC16's shaking clears and a single push doesn't.
  - Not yet measured: kdc's bw ball demo by the same method.
- **Calibration round 1 (2026-12-01, new camera setup):**
  - **Camera:** `kindle-cam -z 1.5` (zoom 2.0 is as sharp but leaves no margin, and the crop shifts). Grab with `BK3_ROTATE=null`, because scrcpy now rotates. Register once on a clean page (`ladder.py saveh`, then `BK3_H=…`): blob markers jitter under blur. Noise floor 0.3%, drift 0.05 px. `probe/focus.py` scores sharpness.
  - **Ladders, 136 Hz, two runs each** (`docs/phase3/`, fit by `probe/ladder_fit.py`): the runs agree within 0.02 (black) and 0.007 (white).
    - Black arrives faster early than the Phase 2 tables assumed (53/91 vs 40/66 at 3–4 frames).
    - A full black push reaches ~92% of GC16 black.
    - **A full white push (14 frames) reaches 97.7% of GC16 white**: 98.3% at 15, 100% only from ~17 frames.
  - New `BLACKEN_136`/`WHITEN_136` installed; sim and 20k-frame soak pass.
  - **Trail, two runs before → after:** mean 4.0/2.8% → 3.7/3.8%, signed p1 −5.7% both. Unchanged within run-to-run spread.
  - **The trail is the white rail:** pushes stop ~2.3% short of GC16 white. Closing it needs ≥17-frame white pushes, past the 4-bit push length (15).
  - Device module before this round: `/mnt/us/inkdrv/inkdrv.ko.pre-cal1`.
- **Longer pushes (2026-12-01, the user asked for them "as long as most of the change happens at the start"):**
  - Rows now hold a 5-bit push length (up to 31 frames; `MAX_PUSH`), and curve positions use 1/8-frame steps.
  - The curves have 21 points (ladders to 20 frames) and stay at 255 past them.
  - **Defaults are now 17 frames to black and 24 to white** (were 12/14). A test checks that both pushes cover ≥90% of the change in their first 10 frames.
  - Benchmarks, mean diff of each trail run, with the same camera registration throughout:

    | White push | Trail runs | Pixels off by >5% |
    |---|---|---|
    | 14 | 4.0, 2.8, 3.7, 3.8% | 4–31% |
    | 18 | 3.3, 3.4% | 9% |
    | 20 | 2.2, 2.0, 2.1, 1.4% | ≤0.05% |
    | **24** | **1.0, 2.2, 0.9, 1.4%** | **0–0.02%** |

    Noise floor 0.3–1.0%; lighting drifts about ±1% between photos.
  - **Why more than the ladders' ~18 frames:** the trail is worst in the centres of the square's paths, where pixels got a full black push just before. Their recent charge needs a longer white push than a settled GC16 black does. Pixels at path edges, reversed mid-push, show less.
  - **Costs:** a full black→white change now takes 24 frames (179 ms), with >90% of it in the first 10 (75 ms). A LUT runs 25 frames, so up to ~26 run at once, under the cap of 40. Full-screen "settled" moves from ~170 ms to ~220 ms after submit. 0 underruns and 0 missed frames in all runs.
- **Longer black pushes:** the mirror test is a black page with a white square (`trail.py build OUT black`, `inkctl demo 10 255`).
  - Mean residue per run, white push 24:

    | Black push | Residue | Pixels off by >5% |
    |---|---|---|
    | 17 | 7.1, 5.9% | 85, 72% |
    | 20 | 3.9, 4.5% | 35, 48% |
    | 24 | 2.7, 2.0% | 6, 1.6% |
    | **28** | **1.1, 1.1%** | **0.06%** |
    | 31 | 0.9, 0.8% | 0.03% |

    The noise floor on the black page is 0.9–1.5%.
  - **Defaults now 28 black / 24 white.** With 28 black, the white-page trail is still 1.0–1.6% (not worse).
  - A LUT runs 29 frames, so up to ~30 run at once (cap 40). A full white→black change takes 209 ms, >90% of it in the first 10 frames.
  - **Scripts:**
    - `probe/trail_bench.sh` (`PAGE=white|black`, `BK3_H`, `S`): noise + 2 runs.
    - `probe/trailrun.sh`: the Kindle side, staged at `/var/tmp`. KOReader is paused, with a per-session hold timer.
    - `probe/trail_signed.py`.
    - A stale hold timer once cut into a run; sessions now carry a token.
- **30-minute soak (2026-12-01, 28/24, `inkctl demo 1800`, KOReader paused), passed:**
  - 241 528 frames, 3 missed (0.001%), 0 underruns, 0 LUT starvation.
  - 53 043 LUTs started.
  - 194.7 M pixels started: 150.3 M parked + 44.4 M retargeted, all accounted for.
  - Tick avg 155 µs (max 1.3 ms); ingest avg 0.7 ms; submit→start avg 4.0 ms (max 9.6 ms).
  - Kernel log: nothing but battery reports.
  - Temperatures: SoC 38 → 45 °C while animating, back to 39 °C at the end; battery 28 → 29 °C.
  - **Trail after 30 min of motion: 0.7% mean**, at the noise floor, so no build-up over time.
  - Log: `docs/phase3/soak30-2026-12-01.txt`.
- **Temperature guard (2026-12-01):**
  - The panel temperature comes from the stock driver's `fp9929_get_temperature()`, found through kallsyms. It's the same I²C reading `MXCFB_GET_TEMPERATURE` returns, with the stock −2 °C correction.
  - The reading needs the display power chip on, which it is for the whole borrow.
  - **Acquire** reads it right after borrowing. Outside `temp_min_c..temp_max_c` (module parameters, runtime-writable, default 18..30 °C), it hands back and returns `-ERANGE`.
  - **While borrowed**, the frame thread re-reads every 10 s: after a tick when busy, on a 10 s wake when idle.
  - **Out of range:** no new LUTs start; the EPDC is handed back once the running ones finish; submits return `-ERANGE` until the next acquire.
  - Stats carry `temp_c` and `temp_handbacks` (ABI 2; the `inkctl` and module must match).
  - **Device check** (`probe/tempguard.sh`, panel at 25 °C), all passed:
    1. normal demo;
    2. window moved below the panel: acquire refused, stock fine;
    3. window moved 3 s into a demo: handed back 8 s later, demo ended with ERANGE, stock fine, pixel clock back at 25 MHz;
    4. window restored: normal again.
  - Not done: scaling push lengths with temperature. The stock waveform's DU frame count per band would give the ratio if a wider window is wanted.
  - Device copies: `inkdrv.ko.pre-cal1` (12/14, old curves) and `inkdrv.ko.cal1` (12/14, new curves).

## Procedures

### Rebuild after a reboot of this PC

The scratchpad is cleared on reboot, so first recreate the toolchain and the kernel tree.

1. **Toolchain** (koxtoolchain 2026.08 kindlehf):
   ```sh
   curl -LO https://github.com/koreader/koxtoolchain/releases/download/2026.08/kindlehf.tar.zst
   zstd -dc kindlehf.tar.zst | tar -x    # on the host; the dev toolbox has no zstd
   ```
   `KINDLE_TC` is then `<dir>/x-tools/arm-kindlehf-linux-gnueabihf/bin`.
2. **Kernel tree:** `KBUILD=<dir> KINDLE_TC=… kmod/prepare_kbuild.sh`, in the `dev` toolbox. This verifies the CRCs against `kmod/symvers/device.symvers`.
3. **Build:** `kmod/build.sh` (module), `probe/build.sh` (probe), and `cargo build --release -p inkctl --target armv7-unknown-linux-musleabihf`.
4. **Stage:** `cat FILE | ssh -p 2222 ${KINDLE_SSH:-root@kindle} 'cat > /mnt/us/inkdrv/NAME'`, then compare md5sums.

### Before visible tests on the Kindle

- Ask the user to turn on KOReader's Keep alive. Or run `lipc-set-prop com.lab126.powerd preventScreenSaver 1`, which doesn't survive a reboot.
- Save the page first: `cat /dev/fb0 > /var/tmp/inkfb.raw`.
- Restore it afterwards: `cat /var/tmp/inkfb.raw > /dev/fb0; fbink -q -s -f -W GC16 -w`.
- Stream the kernel log for any run that might lock up: `ssh … 'cat /proc/kmsg' > log &`.

### Trail test (camera)

```sh
S=<scratch dir>; K="ssh -p 2222 ${KINDLE_SSH:-root@kindle}"
python3 -I probe/trail.py build $S/trail.fb
$K 'cat > /var/tmp/trail.fb && cat /var/tmp/trail.fb > /dev/fb0 && /mnt/us/koreader/fbink -q -s -f -W GC16 -w' < $S/trail.fb
$K 'cd /mnt/us/inkdrv && ./inkctl demo 10 > /var/tmp/demo.out'      # don't pipe into head: inkctl aborts on EPIPE
python3 -I ../kdc/cal-bk3/bk3cam.py grab $S/fast.png 6
$K '/mnt/us/koreader/fbink -q -s -f -W GC16 -w'
python3 -I ../kdc/cal-bk3/bk3cam.py grab $S/clean.png 6
python3 -I probe/trail.py read $S/fast.png $S/clean.png $S/diff.png
```

### Other device tests

- `probe/cpu_demo.sh`: CPU share during a 10 s demo. Copy it to `/var/tmp` first.
- `probe/suspend_test.sh` / `suspend_loop.sh`: suspend while borrowed. Wakes by `rtcwake -d rtc1`, because rtc0 can't wake the device.

## Phase 4: KOReader plugin (done, 2026-12-01)

**Picture hand-back (driver, ABI 3):**
- The stock working buffer records what the panel shows: NP = the 4-bit gray of each pixel's last update (0 black, f white), CP = the one before. The stock driver shifts NP into CP at each update; the LUT field keeps its last LUT. Measured with `inkctl stockwb`, which uses `MXCFB_GET_WORK_BUFFER`.
- `ink_stock_find` locates `working_buffer_virt/_phys/_size` in `fb_data` by signature, and each borrow checks it against WB_ADDR. The load message says whether the buffer was found.
- **Acquire imports from it:** cache flush, then each pixel settles at the nearest tone of its NP. Clients no longer need the shadow to match the panel, so KOReader can draw first and refresh after.
- **Every hand-back exports into it:** client release, fd close, PM, reboot, temperature. Each pixel's settled tone goes into NP and CP, LUT and PTS kept, followed by `flush_cache_all` + `outer_flush_range`, as the stock driver does. It's skipped (counted in `export_skips`) if pushes are still in flight or the driver is dead.
- **Device test:** stock GC16 white page; `inkctl draw` black square, release; stock DU over the area with fb0 white. The square was erased: photo 159.5 against 156.9 for the white around it, 35.3 before. Without the hand-back, the stock driver would have seen CP = NP = white and left it.
- Sim: `stock_round_trip_keeps_the_picture`.

**Plugin** (`koplugin/`: `build.sh`, `install.sh`, `inkdrv.koplugin/`):
- `inkfb.lua`:
  - KOReader's `fb.bb.data` points at the mmap'd shadow.
  - partial/ui/fast/a2 → SUBMIT of the physical rect.
  - Acquire is lazy (refuses below 10% battery or outside the temperature window, then 60 s of stock).
  - full/flash* → WAIT_IDLE, RELEASE (hand-back), shadow → fb0, the stock refresh.
  - `refreshWaitForLastImp` → WAIT_IDLE while acquired.
  - Release after 3 s idle, on suspend, on a night-mode change, and at exit.
- `main.lua`: Screen-menu checkbox, the same `flash_ui`/`avoid_flashing_ui` save and restore as kdcfast. Refuses while kdcfast is active.
- `inkdrv.sh setup` insmods `bin/inkdrv.ko` unless inkdrv is loaded; a mismatched loaded module shows as ENOTTY.
- The FFI layer was checked with KOReader's luajit on the device (`ffitest`): open, stats, mmap, acquire, submit, wait, release, hand-back.

**First trial (user, 2026-12-01): old text and thin lines stayed on screen after changes.**
- **Cause:** stock refreshes leave antialiased grays (NP 1..e). The takeover rounded them to black or white, so a light-gray edge under new white content counted as already white and was never driven. The hand-back then exported the rounding, so the stock driver lost the grays too.
- **Fix:** a stock gray parks on a row of its own (`STOCK_ROWS | y4`, never driving) whose tone matches no target. Any new content over it gets a full push. Untouched, it goes back to the stock driver as the same gray.
- Sim test `stock_grays_are_driven_by_any_new_content_and_kept_otherwise`.
- `inkdrv.sh setup` now replaces an unused module of another build (md5 in `/var/tmp/inkdrv.loaded`), so unticking and ticking the box picks up a new build.

**Second trial: still leftovers. The real cause was an 8-row shift since Phase 2.**
- Camera tests with fbink text and stripes:
  - stock-drawn content erased by inkdrv left 8-px slivers at one edge of every shape (fb columns 188–195 etc., moving with the content);
  - inkdrv-drawn content erased by inkdrv was clean.
- Neither longer pushes, an inkdrv LUT in between, a 10 s wait, nor holding the display changed it.
- The push counts were exact (every pixel was asked for), and the stock WB was identical inside and outside the slivers.
- Measured: an inkdrv-drawn block sits **8.0 fb px** from the same block drawn by the stock driver.
- **Cause:** `vblank_extra` added its 8 lines to TCE_VSCAN's **FRAME_BEGIN** (lines before the first data line). The gate scan doesn't wait for them, so data reached the panel 8 gate lines late. Self-drawn and self-erased content shifts the same way, so every earlier test that compared inkdrv with itself (trails, soak) couldn't see it. The Phase 2/3 ladders ran through inkprobe without the VSCAN change, so the calibration is unaffected.
- **Fix:** the lines go into **FRAME_END** (bits 23..16), after the last data line. Same period (7.45 ms).
  - Camera: stock-drawn and inkdrv-drawn block edges identical (76.0/196.5); stock-drawn stripes erase fully.
  - LUT storm (`INKCTL_PERIOD_MS=5 inkctl demo 5`, a LUT about every frame) at caps 12/16/24/40: 0 underruns; at cap 40, 670 LUTs in 701 frames with no waits (~29 concurrent); stock check fine after each. So FRAME_END blank lines give the same LUT-fetch headroom.
- `inkctl` gains `draw`, `show`, `stockwb` and `INKCTL_PERIOD_MS`.

**Exit checks (2026-12-01, `docs/phase4-exit-2026-12-01.txt`):**
- The user's trial after the VSCAN fix: "It's OK".
- **`inkctl cycles 500`** (now hand-back cycles): draw a square and release; the stock WB must read it black; a stock DU over it (fb0 = page) must erase it and read white; a GC16 every 10. Result: 500/500 in 356 s, 0 underruns, 0 export skips, 5 of 15 917 frames missed.
- **`suspend_loop.sh`:** 9 rtcwake suspends during a demo. 9/9 handed back, stock check fine after each, 0 underruns.
- **Camera after both:** stock-drawn and inkdrv-drawn block edges identical; stock-drawn stripes erased by inkdrv to within 4 levels of white.
- Kernel log: no inkdrv errors (Wi-Fi reconnect noise after the suspends only).
- Seen in the cycles stats: tick max 13 ms, ingest max 14 ms, submit→start max 27 ms, while fbink ran every cycle (averages 0.08 / 1.2 / 2.7 ms). Watch this under KOReader; a Phase 6 item if it shows.

## Phase 5: 8-tone gray (done, 2026-12-01)

**Step 1: measure the panel's gray response** (`probe/gray_ladder.py`, `gray_campaign.sh`, `gray_fit.py`; data in `docs/phase5/`).
- **Method.** The probe borrows the EPDC at 40 MHz (7.36 ms frames, stock VSCAN), and the ladder page has 20 patches, each with a black GC16 reference strip and white ground. One run:
  1. stock GC16 reset;
  2. set a start gray: from white, A black frames; or from black (28-frame push), A white frames;
  3. photo;
  4. patch k gets k frames (1..20) toward black or white;
  5. photo.

  Levels are black fractions against each patch's own white surround and black strip. Starts A = 2, 3, 4, 5, 6, 7, 8, 10 from both rails, both directions, plus the two rail ladders: 34 runs, ~10 min.
- **Pass 1:**
  - Starts span 0.10..0.87, ±0.01–0.02 across patches. Rails: white 0.005, inkdrv black 1.01 (GC16 black = 1).
  - **Toward white, level-is-state holds** (a gray follows the rail curve from its level): 0.013–0.028 rms.
  - **Toward black it is slower**, up to 0.10 rms: a resting pixel first loses ~2 frames, like the rail curve's own start (0.01, 0.01, 0.05).
  - **Model: level + restart dead time.** From rest, toward black: 1.75 frames for grays made from white, 1.0 from black; toward white: 0 and 0.5. Residual rms 0.015–0.031, about 1/5 of a tone step (0.14 for 8 tones).
  - History (the same level reached from the opposite rail) moves the landing by 0.02–0.055 toward black and 0.01–0.03 toward white. The dead-time split by origin captures most of it.
- **Pass 2 (repeat):**
  - Read with pass 1's registration. The Kindle hadn't moved, but a charging cable near the bottom-left marker fooled the marker finder; `ladder.py saveh` now refuses markers that don't form the marker rectangle, and the campaign stops then.
  - **Repeatability:** end levels mean |diff| 0.013 (p95 0.040), starts 0.020.
  - The dead-time fit on both passes is identical: toward black 1.75 / 1.0 frames (from white / black), rms 0.027 / 0.031; toward white 0 / 0.5, rms 0.021 / 0.015.
- **Step 1 done.**

**Step 2: the gray library, designed and checked on the panel** (`probe/gray_lib.py design|runs|check|refine`, `gray_validate.sh`; library `docs/phase5/gray-lib.json`).
- **Design:**
  - Tones 0..7 evenly spaced between the measured rails (step 0.144 on the black-fraction scale).
  - A gray is a settled state (tone, approach): the direction of the push that made it, since the restart dead time depends on it. That gives 14 states: the 2 rails + 6 grays × 2.
  - For each state and target: direction and whole frames from the dead-time model; full pushes to the rails (28 / 24).
  - Predicted: rms 0.18, max 0.54 tones over 98 transitions (frame rounding).
- **Validation:** one run per state. The probe makes the start gray with the library's own push from a rail; each target twice at different patches, plus 6 held patches; 196 transitions measured.
  - **Round 0 (model only):** rms 0.29 tones from target, 184/196 within 0.5 tone. The worst was 6w (near-black made from black) pushed further white, −1.2 tones: a gray made by a short push from a rail stays "primed".
  - **One refinement round** (`refine`: misses > 0.4 tone, shifted by miss/slope; the start grays too, without double-correcting their transitions): **rms 0.21 tones, 192/196 within 0.5 tone, max 0.82**. Start grays rms 0.20; drift at rest up to 0.13 tones over a run.
  - **What's left is frame granularity:** mid-curve, one 7.45 ms frame ≈ 0.8 tone. The lightest gray from white falls between 2 frames (−0.37) and 3 (+0.42). Finer steps would need PWM-like patterns (isolated frames move less) or a faster frame rate. Optional; the Phase 5 target is ≤ 0.5 tone rms.

**Step 3: gray mode in the driver and the plugin (2026-12-01).**
- **Core:**
  - `core/src/gray.rs` (Gray8), with tables generated into `gray_data.rs` by `gray_lib.py rust`.
  - Rows are `0x200 | tone<<6 | toward_black<<5 | frames`; frames 0 means settled. A parked row records the state (tone, approach).
  - Settled pixels are planned from the measured table. Retargets and stock grays are planned from the model (rail curves, plus the mean restart dead time from a gray at rest; a rail's curve has its own). Rails get full pushes (capped at 28: the LUT's last frame holds).
  - Ingest: 8 tones with blue-noise dithering between neighbours; values within ~1.6% of a tone map exactly, so KOReader's rounded 8-level grays don't speckle.
  - **The approach survives a hand-back:** a gray approached from black exports CP = NP ^ 1 (the stock driver overwrites CP with NP before using either).
- **Engine:** the `Library` trait now has `shows()` and `plan()` instead of the rail-specific calls; the bw behaviour is unchanged (all bw tests and the soak pass).
- **Sim:** generic `Rig<L>`; the panel is `after(level at LUT start, row, frames)`. 5 gray tests: a tone tour, mid-gray dither, unchanged content drives nothing, a storm with retargets, the stock round trip. The gray bound is 1 tone: the sim's mean-dead-time panel disagrees with the measured table by up to ~0.5 tone and carries misses along chains, so it checks logic, not accuracy.
- **Kernel:** the FFI engine is a pair `{bw, gray}`; the `INK_FLAG_GRAY` (2) acquire flag selects it; one waveform holds both libraries' rows (disjoint). ABI 4; engine 34 KB. Device bw regression: demo and cycles fine.
- **Device check through the driver** (`probe/gray_device.sh`, camera, `docs/phase5/gray-device-1.txt`): 20 patches × 6 steps (t, t+3, t+6, t+1, t+5, t), with a release and re-acquire each step. **All 120: rms 0.26 tones, 109/120 within 0.5 tone. No drift along the chain** (step 5 rms 0.22), so per-pixel level tracking isn't needed. 0 underruns.
- **The user tried gray mode in KOReader: "It looks great."** Phase 5 done.
- **Plugin:** "Fast refresh: 8 gray tones" checkbox (setting `inkdrv_gray`). Toggling releases (the next update acquires in the new mode) and redraws with a stock flash. Needs a KOReader restart to load.

## Phase 6: speed and robustness (done, 2026-12-01; the 24 h soak skipped by the user's choice)

**Telemetry** (`/sys/kernel/debug/inkdrv/stats`; readable while KOReader holds the device): rings of the last acquires (borrow / temp / timing / sync / import), releases, submits (area, changed, ingest) and LUT starts (latency, tick time).
- **The user's reading, gray mode:**
  - takeover 89–99 ms, 82–91 of them in the borrow (two fixed sleeps, rounded up to the 10 ms tick);
  - full-screen page turn 20 ms ingest + 16 ms commit, 36 ms to the first drive;
  - 38/1194 frames missed (long commits).

**Fast takeover:**
- **Cold borrow** (the stock driver powered down, the usual case after an idle release): no sleeps. The stock VCOM hrtimer turns VCOM on 16 ms after powerup, so the first LUT after an acquire waits for `vcom_ready` (17 ms), and the import and ingest usually cover that already.
- **Warm borrow** keeps the 50 ms for the stock interrupt work (VCOM is already on).
- **Temperature:** right after a cold powerup the PMIC answers 0 (−2 °C) for a few ms. The borrow re-reads every 2 ms until it is valid (or VCOM is due).
- Camera: full-strength drawing after a cold takeover (block 45.0 vs stock GC16 46.2, stripe contrast 143.8 vs 145.5).
- **Takeover ~16 ms** (borrow 3.5 + temp 3 + import 8.4), was 93. First update after a pause ~35 ms to the first drive, was ~130.

**Busy guard (after a reboot):**
- A deliberate test, inkctl acquiring while a stock GC16 ran (fbink without -w), **rebooted the Kindle**; that case had never been tested (the plugin waits for the stock marker).
- Now the borrow pauses the stock driver and refuses with `-EBUSY` while its `updates_active` flag is set (cleared only when all its updates are done). The plugin then does that refresh stock, without a cooldown.
- Retest: 5 rounds of "acquire during a running GC16" → refused every time, no crash; the next acquire 3 s later draws normally.
- **Camera registration:** `ladder.homography` rebuilds one corner from the other three when a cable or bezel edge is taken for a marker; `saveh` refuses non-rectangles.

**Phase 6, built and host-tested 2026-12-01 (device checks pending; the Kindle was asleep):**
- **`inkctl selfbench`:** the engine's full-screen ingest/commit/park costs in userspace on the device CPU, without the driver or the display (safe while KOReader holds the device).
- **Park in row bursts** (one 32-byte burst per tile row to the uncached WB, instead of a store per pixel), and **gray quantization from a 256-entry table**.
- **Start cap (inrush):**
  - `Engine::set_start_cap`: at most N pixel starts per LUT, whole tiles; the rest starts on the next frames' LUTs. Sim: a full-screen change becomes exactly 4 LUTs at 120 000.
  - Kernel parameter `start_cap` (0644, applied on the next tick). The plugin writes 120 000 below 20% battery, 0 otherwise.
- **DC balance:**
  - A per-pixel `dc` plane (i8 frames, + black), added at each push start; a retarget takes back the undelivered frames.
  - `Library::balance` lengthens rail pushes in their own direction to pay it back (up to 31 frames); gray targets are untouched. LUTs run 32 frames.
  - Sim: bw toggled 40 times stays within 8 frames (it would be 160); gray tours within 31; random retarget storms within 46 (bw) / 54 (gray).
  - ABI 5 (`ink_planes.dc`).
- **Stock WB in place (fallback):**
  - When the 1 MB contiguous allocation fails at load (or `wb_inplace=1`), the driver maps the stock WB (a `no-map` reserved region; on the Jaeger only 1 MB is reserved, so no spare room) with `ioremap_wc` and drives it directly.
  - At acquire it copies the stock entries into a 960 KB vmalloc scratch and imports from it. At release it exports into the scratch (which keeps the stock LUT/PTS bits) and writes it back, always, even when the export can't run, then flushes the stock's cached alias.
- **Device checks (2026-12-01, evening), all passed:**
  - **selfbench on the device CPU**, per full-screen turn:

    | Mode | Ingest | Commit | Park |
    |---|---|---|---|
    | bw | 14.7 ms | 22.5 ms | 5.0 ms |
    | gray | 16.8 ms | 19.1 ms | 5.5 ms |

    (userspace, cached WB)
  - **This build** (ABI 5: DC payback, start cap, park bursts, quant table): demo 0 missed, 20 hand-back cycles fine.
  - **Camera after 6 black/white toggles** (payback active): black 32.0 vs stock GC16 32.7; erased white 157.6 vs stock 155.7; stripe contrast unchanged.
  - **Gray chain** (`docs/phase5/gray-device-2.txt`): rms 0.31 tones, 100/120 within 0.5 (0.26 in daylight with the old registration). The same per-patch pattern with a +0.1 offset, likely evening light and the new registration; gray pushes are unchanged by this round.
  - **`wb_inplace=1` forced:** demo 0 missed, 20 hand-back cycles fine, stock-drawn stripes erased fully (−2.3), inkdrv black 31.7 vs stock 32.7, the stock check fine, 0 underruns.
- **Camera registration:** `ladder.homography` also predicts two markers from any two good ones (a similarity), with every point checked to be dark with bright screen on all four sides. The rectangle tolerance is 8% (camera keystone).
- Installed in the plugin (build 6f7db8c7); the plugin sets `start_cap` from the battery.

**Last speed round:**
- A tone table per row (commit scans mostly unchanged pixels: one lookup each), and ingest transposes each 16x16 block once (contiguous panel rows).
- Device CPU (selfbench), per full-screen turn:

  | | Ingest | Commit | Park |
  |---|---|---|---|
  | bw | 14.4 → **10.9 ms** | 22.2 → **16.9 ms** | ~5 ms |
  | gray | 16.8 → **15.8 ms** | 19.3 → **18.7 ms** | ~5 ms |

  Gray is dominated by planning the ~100k changed pixels.
- Kernel: full-screen ingest max 10.1 ms. Device: demo 0 missed, 20 cycles fine, camera alignment identical to stock (edges 80.75/201.0), stock-drawn stripes erased fully, gray chain rms 0.32 (same light as the 0.31 run), 0 underruns. Installed in the plugin (build 7fc9942a).
- **Not done:** NEON kernels (the plan's "only where profiles show a need"; the user finds it great as is) and the 24 h soak.
