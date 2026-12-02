# EPDC hardware facts (Kindle Basic 3, i.MX6SLL, FW 5.16.21)

These are measured with `probe/inkprobe.ko` through `probe/session.sh`, and they're the contract the engine and the simulator rely on. Each entry gives its probe number from the plan, the date, and the evidence.

## Register state at borrow (stock driver idle, 2026-11-30)

| Register | Value | Meaning |
|---|---|---|
| FORMAT | 0x00002000 | Not 0x2400 as derived from source; the P4N bit is clear |
| WB_FIELD0 | 0x8aa5 | usage 4 (LUT), from bit 10, length code 5 (6 bits) |
| WB_FIELD1 | 0xa003 | usage 5 (CP), bit 0, 4 bits |
| WB_FIELD2 | 0xc443 | usage 6 (NP), bit 4, 4 bits |
| WB_FIELD3 | 0xe881 | usage 7 (PTS), bit 8, 2 bits |
| TEMP | 8 | 24–27 °C band |
| DEBUG | 0x000f7f70 | |
| VERSION | 0x03000000 | |
| NEXTLUT (idle) | 0x13f | |

- The length codes are "bits − 1".
- WVADDR is 0x96400000; the stock WB is at 0x9B000000.

## Answers

- **P6, WB layout.** The layout is set by WB_FIELD0–3, and stock sets it to:
  - CP (old) in bits [3:0], NP (new) in [7:4], PTS in [9:8], LUT in [15:10];
  - waveform index = `(PTS << 8) | (NP << 4) | CP`, so all 1024 rows are addressable.
  - The fields are programmable, so a different layout is possible if ever needed.
- **P1, no copy pass.** With WB_ADDR ≠ WB_ADDR_TCE and FORMAT NO_COPY clear, a LUT start over a 100×100 region:
  - left both buffers unchanged (checksums);
  - cleared WB busy within 1 µs;
  - and the LUT still ran its full frame count.
  - So the EPDC doesn't process or copy the WB at update start in this configuration. A CPU write stays put.
- **P8, no write-back.** The WB is unchanged after a full-screen LUT completes.
- **Frame clock:**
  - FRAME_END (0x80000) shows in raw IRQ status while masked, and clears with IRQ_CLEAR.
  - The period is 11 770 µs (min 11 769, max 11 771) at the stock pixel clock.
  - **The TCE is idle (no frame ends) when no LUT is active.**
- **LUT completion:**
  - A started LUT runs `nframes(mode, TEMP)` frames even if no WB pixel references it. DU at TEMP 8 is 22 frames, 258.8 ms.
  - Completion sets the LUT's bit in IRQ1 (LUT 0–31) or IRQ2 (32–63) while masked.
  - Bit 21 of IRQ (0x200000) is TCE_IDLE (regs.h), not UPD_DONE; it was already set at start.
  - STATUS bit 3 (0x8) is UPD_VOID. It was set throughout, yet void updates still ran their frames.
- **Inert rows:**
  - In stock DU (mode 1), 904 rows never drive at any temperature, including 0x000 and 0x0FF. DU4 (mode 7) has 784.
  - GC16 (mode 2) has only 4: 0x100, 0x1FF, 0x200, 0x2FF.
  - The stock waveform is "advanced" (adv=3); its file is 2 323 160 bytes, with 8 modes and 14 temperature bands.

- **P4, start alignment.**
  - A LUT started 500 µs into a frame runs its frames from the *next* frame boundary: 22 DU frames finished at the 23rd frame end, 270.2 ms after the start.
  - So start latency is under one frame, and a LUT's current frame = frame ends since its start − 1.
  - Confirmed at three phases: starts 500, 6000 and 11000 µs after a frame end all finished at the 23rd frame end. Start-to-done was 270 229 / 264 729 / 259 729 µs, i.e. always 23 × 11 770.8 µs after that frame end.
- **P12, 62 concurrent LUTs.**
  - LUTs 1–62 started back to back over the full screen: each WB busy ≤ 1 µs, STATUS_LUTS/LUTS2 = fffffffe/7fffffff, and all 62 completions flagged in IRQ1/IRQ2.
- **P11, DEBUG_LUT.**
  - So far it shows no frame counter: `sel@24` reads 0x018a0000 (LUTADDR 0x18a, frame 0); `sel@20` reads 0.
  - A software frame count (P4) is exact, so the engine doesn't need it.

## Incident, 2026-11-30 ~20:04: stock update wedged after probe sessions

**Timeline:**
1. Sessions 1–2 released cleanly; session 2 ended with 62 LUTs run back to back.
2. About 10 s later, powerd's idle timer moved the device to the screensaver. KOReader had been SIGSTOPped during the sessions, and Keep alive was off.
3. KOReader's screensaver GC16 then started on LUTs 31 and 30 (UPD_CTRL 0x801f0201), and never completed: "Timed out waiting for update completion" twice.

**State afterwards:**
- STATUS_LUTS = 0xc0000000, IRQ = 0: no frame end, not TCE idle, no underrun.
- The TCE timing registers equal stock init (TCE_CTRL 0x40002, SDCFG 0x314320, GDCFG 0x10, HSCAN1 0xc000c, HSCAN2 0x340014, VSCAN 0x30401). CTRL is 0x40 (not clock-gated). IRQ_MASK is 0x40000.

**Reproduced after the reboot (2026-11-30):** each session below borrowed, handed back, then ran the stock check (a DU refresh of a 64×64 corner, with wait).

| Session | Content | Stock check |
|---|---|---|
| A | Borrow and release only | OK |
| B | One inert full-screen DU LUT | OK |
| C | `many 1 62 1`: 62 LUTs started back to back, all completed and IRQs cleared | **Wedged**: stock DU partial on LUT 35, STATUS_LUTS2 = 0x8, no frame ends |

So the 62-LUT run causes it. The borrow/release path is fine.

**Wedged state:**
- A forced borrow plus a fresh LUT 10 shows the LUT marked active and no frame ends: the whole TCE is stopped.
- After a soft reset (SFTRST plus restoring every config register, as `epdc_init_settings` does), frame ends return at 11 770 µs. But no LUT ever completes, and STATUS_LUTS doesn't clear through its CLEAR alias.
- The waveform in memory is intact (`/proc/eink/waveform/data` checksum unchanged).
- Only a reboot recovers it.

**Cause found: TCE underrun from too many concurrent LUTs.** All runs were inert, with no pixel on any started LUT, a kernel-log stream to the host, and a stock check afterwards.

| Run | LUTs, back to back | Result |
|---|---|---|
| 1 | 1–31 | OK |
| 2 | 32–62 | OK |
| 3 | 1–47 | OK; IRQ 0x00280000 afterwards |
| 4 | 1–62 | IRQ 0x002c0000 (**TCE_UNDERRUN**); the next LUT never completes; the stock update times out |

- The test LUTs had no pixels assigned, so the limit is per active LUT, not per pixel.
- Likely mechanism, not yet confirmed: each active LUT's waveform frame (512 B) is fetched in vertical blanking, which is only about 7 lines (~140 µs). 47 LUTs (24 KB) fit; 62 (31 KB) don't.
- The blanking comes from TCE_VSCAN = 0x00030401: FRAME_END 3 lines, FRAME_BEGIN 4, FRAME_SYNC 1.

**Recovery after an underrun:**
- DEBUG's UNDERRUN_RECOVER (bit 1) is off in stock (DEBUG 0x000f7f70). Setting it alone doesn't restart the TCE.
- A soft reset (SFTRST + config restore) restarts frames, and *new* LUT numbers complete again (LUT 9: IRQ1 0x200 after 25 frames).
- But LUT numbers that were active at the underrun stay flagged in STATUS_LUTS forever. Neither their CLEAR alias nor restarting them clears them; restarting them raises BUS_ERROR (IRQ 0x100000).
- After handback, stock logged "TCE underrun! Will continue to update panel" and its update timed out.
- **So an underrun needs a reboot, and the engine must never cause one.**

**Engine rules:**
1. Cap concurrent LUTs at a measured limit with margin, re-measured for each frame timing.
2. Count raw TCE_UNDERRUN on every tick; on the first one, stop starting LUTs, hand back and report.
3. **Confirmed (2026-11-30):** with TCE_VSCAN FRAME_BEGIN = 20 lines (0x00031401), 62 LUTs ran with no underrun; the next LUT and the stock check were fine.
   - The period becomes 12 079 µs (624 lines × 19.36 µs).
   - So the concurrent-LUT limit is set by vertical blanking. Each extra line costs 0.16% of the frame rate.
   - With faster pixel clocks (Phase 2), add blank lines to keep the limit.

The run 1 lockup before this (a watchdog reboot, which never reproduced with the log stream on) is unexplained. Keep the kernel-log stream on for every probe run.

**Before more probing:**
- Keep alive on.
- After every release, run a stock update and check that it completes before calling the borrow good.

- **P2, drive scope is the LUT id, not the region (camera, 2026-11-30).**
  - Every WB pixel was tagged LUT 5, row 0x00F (DU: black for 21 frames), and LUT 5 was started with UPD_CORD/SIZE covering panel x 0–399 only.
  - **The whole panel went black.** The TCE drives every pixel whose LUT field names an active LUT; the update region doesn't limit it.
- **P3, stale ids replay (follows from P2).** A pixel still tagged with LUT n is driven whenever n is active again. So completed LUT numbers must be parked (WB entry LUT → 63) before reuse.
- **P5, mid-frame writes (by construction).**
  - Each WB entry is one 16-bit store, so a pixel sees either the old or the new entry for a frame, never a mix.
  - The worst case is one frame of skew. The engine writes entries right after FRAME_END and starts the LUT that same tick (P4: it runs from the next boundary).
- **P16, our own waveform runs (camera, 2026-11-30).**
  - The file comes from `probe/mkwfm.py`: header with trc = 14 (15 temperature entries, all pointing at one phase block), mode_table[1], phase block of 6 frames. Data starts at +64 in a coherent buffer, so WVADDR = 0x85b80040.
  - Run with EPDC_TEMP = 0 and mode 0. The LUT completed in 70.5 ms (6 frames, as predicted).
  - On camera: row 0x00F (`bbbbb0`) turned the top half dark gray; row 0x0F0 (`wwwww0`) turned the bottom half white.
  - The stock "advanced" tables (voltage control, algorithm data) aren't needed by the hardware.

## Phase 0 decision record (2026-11-30)

| Topic | Decision | From |
|---|---|---|
| Drive path | Hardware-played per-pixel sequences: our own waveform, one LUT per frame, the WB entry written once per change | P1, P8, P16 |
| Region | Irrelevant to drive; start each LUT with a full-screen region | P2 |
| WB setup | Our buffer for both WB_ADDR and WB_ADDR_TCE; no NO_COPY needed | P1 |
| Commit timing | Write entries after FRAME_END, then start the next LUT the same tick; it runs from the next boundary | P4, P5 |
| Safe rows | All 1024 (CP [3:0], NP [7:4], PTS [9:8]); row 0 = hold in every frame | P6 |
| Parking | Required before a LUT number is reused | P2, P3 |
| Concurrency | ≤ 47 LUTs at stock blanking; set by FRAME_BEGIN lines (62 fine at 20 lines). Tune per frame rate; any TCE_UNDERRUN → stop and hand back | Underrun runs |
| Frame counting | Software, from FRAME_END (exact); DEBUG_LUT not needed | P4, P11 |
| TEMP | Our blob carries its own bands; write EPDC_TEMP only at idle | P9 (pending) |
| WB flip | Not used; only for a later precise mode | P10 (pending) |
| Zero tail | The validator enforces an all-hold last frame | P13 (pending) |

## Phase 2: frame rate (2026-11-30, camera)

**Method:** `probe/ladder.py` with `probe/ladder_run.sh`.
- The stock driver draws 24 px corner markers and a 36 px reference strip (target tone) beside each patch.
- Our waveform gives patch k exactly k frames toward black, from white.
- Each patch is read as (S − P) / (S − R): S is the white strip just above it, R its own reference strip, in the same photo. This cancels the room's uneven light and glare; ±0.05 is the noise floor (readings of the "before" photo).
- Raw readings: `docs/phase2/` (the camera photos are not published).

**Changing the pixel clock:**
- epdc_pix and epdc_podf are CLK_SET_RATE_GATE, so the rate changes only while unprepared: disable, `clk_set_rate`, enable.
- EPDC_AXI shares the gate bit, so no register access in between; the TCE must be idle.
- The source (pll5_video_div, 200 MHz) never changes.
- The period follows exactly: 11 770 µs × 25 MHz / f.

| Pixel clock | Frame | Rate | Level after frames 1–4 | Saturated after | Time | Artifacts |
|---|---|---|---|---|---|---|
| 25 MHz (stock) | 11 770 µs | 85 Hz | 0.03, 0.19, 0.37, 0.56 | ~7 frames | ~82 ms | none |
| 28.6 MHz | 10 300 µs | 97 Hz | 0.02, 0.14, 0.31, 0.47 | ~7 | ~72 ms | none |
| 33.3 MHz | 8 828 µs | 113 Hz | 0.02, 0.11, 0.23, 0.37 | ~9 | ~79 ms | none |
| 40 MHz | 7 356 µs | 136 Hz | 0.01, 0.07, 0.16, 0.26 | ~10 | ~74 ms | none |
| 50 MHz | 5 885 µs | 170 Hz | 0.00, 0.04, 0.09, 0.15 | ~13 | ~76 ms | none |

- The time to reach black from white is ~75–80 ms at every rate: the ink sets the total, and the frame rate sets the step size.
- At 170 Hz the first frame barely moves (0.004): the response has an onset delay.
- Every handback restored 25 MHz, and the stock check passed every time.
- **Black → white at 136 Hz** (`docs/phase2/ladder-b2w-136.txt`): 0.02, 0.10, 0.26, 0.43, …, 0.81 at 8 frames, ~1.0 from ~12 frames. A little slower than white → black. Noisier (±0.1–0.25), because glare weighs more against a black start.
- **Decision (user, 2026-11-30): 136 Hz.**
  - `inkdrv` sets 40 MHz when it borrows and adds 8 FRAME_BEGIN lines (`pixclk_hz`, `vblank_extra`), for a 7 453 µs period (134.2 Hz).
  - Blanking is 15 lines × 12.1 µs = 182 µs, vs 135 µs at stock, so the concurrent-LUT budget is above stock's 47.
  - bw push: 12 frames (`drive`).
  - Handback restores 25 MHz and the stock VSCAN (checked in clk_summary).
  - Frames are counted from elapsed time against that exact period.
- **Not measured yet:**
  - the underrun limit at the faster rates (vblank shrinks with the line time; extra FRAME_BEGIN lines restore it, see above);
  - long runs at the chosen rate.

## Open

- P7: UPD_CTRL bits.
- P9: TEMP latch.
- P10: WB_ADDR_TCE latch.
- P11: DEBUG_LUT.
- P13–P17.

## Panel temperature (2026-12-01)

- The stock driver reads it with `fp9929_get_temperature(line)`, a non-static function in `mxc_epdc_v2_fb.ko`, found via kallsyms.
  - It's an I²C read of register 0 of the FP9929 display PMIC, as int8, minus 2 °C (Lab126 offset).
  - On I²C failure it returns the last good value; the first default is `DEFAULT_TEMP`.
  - The PMIC must be powered: the stock ioctl raises the HV GPIO first when the EPDC is off.
- `MXCFB_GET_TEMPERATURE` returns the same value. `is_SW_mitigation_needed()` uses the battery temperature (bd71827) instead.
- Sysfs: `thermal_zone0` is the battery (bd71827, 0.01 °C units); `thermal_zone1` is the SoC (m°C).
- Readings on 2026-12-01: panel 25 °C, battery 28–29 °C, SoC 38 °C idle and 45 °C during a 30-minute demo.

## TCE_VSCAN blank lines: FRAME_END, not FRAME_BEGIN (2026-12-01)

- Stock VSCAN is 0x00030401: FRAME_END 3 lines [23:16], FRAME_BEGIN 4 [15:8], FRAME_SYNC 1 [7:0].
- **Lines added to FRAME_BEGIN shift the image:** the data reaches the panel that many gate lines late. Measured with the camera: +8 lines put inkdrv's drawing exactly 8 fb px (8 panel rows) off the stock driver's.
- **Lines added to FRAME_END don't shift**, and give the same LUT-fetch headroom: ~29 concurrent LUTs at 40 MHz with +8 END lines, 0 underruns.
- The Phase 0 finding (62 LUTs fine at FRAME_BEGIN = 20) was about underruns only; nothing there checked placement.
