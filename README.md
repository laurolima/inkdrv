# inkdrv

Fast e-ink refresh for the **Kindle Basic 3** (10th generation, firmware 5.16.21) in **KOReader**.

inkdrv is a Linux kernel module, a C shim around a `no_std` Rust core. While pages and menus change, it borrows the Kindle's e-ink controller from Amazon's driver. It drives only the pixels that change, 136 times a second, with per-pixel pushes the controller plays in hardware:
- **8 gray tones** (the default), from a camera-measured model of this panel: smooth text edges and gray images;
- or **black and white**, with blue-noise dithering for grays.

On the device:
- a page change starts on the panel ~30 ms after KOReader asks, ~16 ms of it to take the display over after a pause;
- moving content leaves no trails the camera can see;
- the display, picture included, goes back to the stock driver for its flashing refreshes, after 3 s idle, on sleep and on exit.

Only this device and firmware are supported; the plugin checks first and refuses anything else. Use at your own risk: inkdrv programs the display hardware directly.

## Install

1. Download `inkdrv-<version>.zip` from the [releases](../../releases).
2. Connect the Kindle by USB and unzip the file at the root of the Kindle drive. It adds `koreader/plugins/inkdrv.koplugin`.
3. Eject the Kindle and restart KOReader.
4. Tick **Screen → Fast refresh (inkdrv)**.

It draws in 8 gray tones; untick **Fast refresh: 8 gray tones** for black and white. Details, updating, troubleshooting and uninstalling: [koplugin/INSTALL.md](koplugin/INSTALL.md).

## How it works

- **Borrowing the controller.** The i.MX6SLL EPDC normally belongs to Amazon's `mxc_epdc_v2_fb`. While a client (the plugin) holds `/dev/inkdrv`, inkdrv takes it over at a faster frame rate, with its own waveform. It hands it back after idle, on suspend, on close, and outside the panel temperature window (18–30 °C).
- **A library of pushes.** The waveform holds per-pixel drive sequences: "push toward tone t for n frames". For each changed pixel, the CPU writes one working-buffer entry (row + LUT), and the hardware plays it. Unchanged pixels are never driven, and there's no PXP.
- **Retargeting.** A pixel that changes again mid-push gets its level estimated from the frames already delivered, then exactly the push that takes it to the new target.
- **Hand-off with the stock driver.** At takeover, inkdrv reads the stock working buffer to learn what the panel shows. At hand-back, it writes its own tones into that buffer, so stock partial refreshes continue from the right picture.
- **Charge balance.** Each pixel's net drive is tracked, and paid back with extra frames on its next push to pure black or white.
- **Safety.** Takeover is refused while a stock refresh is running. Large updates are spread over a few frames on a low battery. If the 1 MB buffer can't be allocated, inkdrv drives the stock buffer in place.

## Layout

| Path | What |
|---|---|
| `core/` | `inkcore`, `no_std`: geometry, working-buffer entries, waveform builder, push libraries (black-and-white and 8-gray), LUT ring, engine, ABI |
| `kmod/rs/` | `inkrs`: the C API over `inkcore`, linked into the module as one object |
| `kmod/c/` | Kernel glue: `/dev/inkdrv`, frame thread, borrowing and hand-back, temperature, telemetry |
| `kmod/` | Build scripts, the device kernel config, device symbol CRCs, `check_ko.sh` |
| `sim/` | `inksim`: an EPDC emulator driven by the real engine; invariant tests |
| `tool/` | `inkctl`: static ARM command-line tool (demos, hand-back cycles, benchmarks, counters) |
| `koplugin/` | The KOReader plugin, its build and install scripts |

## Build

You need:
- **Rust** via `rustup`: `rust-toolchain.toml` pins the nightly and the two ARM targets.
- **The kindlehf cross toolchain** from [koxtoolchain](https://github.com/koreader/koxtoolchain).
- **Amazon's kernel source:** `linux-4.1.15` from the Kindle Basic 3 (10th generation) source package for the target firmware, on Amazon's Kindle source code page.
- A Linux host with `make`, `python3` and the usual kernel build tools (`gcc`, `bc`, `flex`, `bison`).

```sh
export KSRC=/path/to/linux-4.1.15
export KBUILD=/path/to/kbuild            # an empty build directory
export KINDLE_TC=/path/to/x-tools/arm-kindlehf-linux-gnueabihf/bin

kmod/prepare_kbuild.sh                   # once: configure KBUILD with the device's config and symbol CRCs
cargo test --release -p inkcore -p inksim
kmod/build.sh                            # -> kmod/inkdrv.ko
./release.sh                             # tests, module, plugin -> dist/inkdrv-<version>.zip
```

- `prepare_kbuild.sh` configures the kernel with the device's own config (`kmod/config-4.1.15-lab126.gz`). It builds `Module.symvers` from the CRCs of the device's modules (`kmod/symvers/device.symvers`), and cross-checks them against the CRCs this tree computes.
- `build.sh` links the Rust core into one object and builds the module, without debug info. `check_ko.sh` then rejects:
  - relocations the 4.1 ARM module loader can't handle;
  - imports without a CRC;
  - VFP/NEON instructions;
  - stack frames over 512 bytes;
  - constructors or TLS;
  - a vermagic or `struct module` size different from the stock kernel's.

For development, `koplugin/build.sh` and `koplugin/install.sh` install the plugin over SSH to KOReader's SSH server (port 2222). The target is `$KINDLE_SSH`, default `root@kindle`. The command-line tool:

```sh
cargo build --release -p inkctl --target armv7-unknown-linux-musleabihf
```

## Module parameters

| Parameter | Default | Meaning |
|---|---|---|
| `drive`, `drive_white` | 28, 24 | Frames of a full push to black and to white |
| `pixclk_hz` | 40000000 | Pixel clock while borrowed: 136 Hz frames (stock: 25 MHz, 85 Hz) |
| `vblank_extra` | 8 | Lines added after each frame, so LUT fetches fit in the blanking |
| `lut_cap` | 40 | Concurrent LUTs |
| `temp_min_c`, `temp_max_c` | 18, 30 | Panel temperature window (writable at runtime) |
| `start_cap` | 0 | Pixel starts per frame, 0 for no cap (the plugin sets it on a low battery) |
| `tick_lead_us` | 1200 | How long before a frame ends the next LUT is prepared |
| `wb_inplace` | 0 | Drive the stock working buffer in place (automatic if the allocation fails) |

Counters are at `/sys/kernel/debug/inkdrv/stats` and in `inkctl stats`.

## inkctl

Run on the Kindle as root, with the module loaded and KOReader closed or paused (its own refreshes disturb the checks):

```sh
inkctl demo [SECONDS]     # bouncing square through the driver, then counters
inkctl cycles N           # N hand-back cycles, checked against the stock driver's buffer
inkctl bench [FLIPS]      # full-screen black/white flips: worst-case timings
inkctl selfbench [N]      # the engine's full-screen CPU costs, without the driver
inkctl stats              # driver counters
```

`INKCTL_GRAY=1` takes the display in 8 gray tones.

## License

GPL-2.0, see [LICENSE](LICENSE).
