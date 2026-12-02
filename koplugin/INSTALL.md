# Fast refresh (inkdrv) for KOReader

Faster e-ink page turns and UI on the **Kindle Basic 3**. A small kernel driver takes over the display for KOReader's non-flashing refreshes. It drives only the pixels that change, 136 times a second, in 8 gray tones or in black and white. Flashing refreshes stay with Amazon's driver at full quality.

## Requirements

- **Kindle Basic 3** (10th generation, 2019), **firmware 5.16.21**. The driver is built for this exact firmware; on anything else the plugin refuses to start and says why.
- A jailbroken Kindle with **KOReader** installed.

## Install

1. Connect the Kindle to a computer by USB.
2. Unzip `inkdrv-<version>.zip` at the root of the Kindle drive. It adds the folder `koreader/plugins/inkdrv.koplugin`.
3. Eject the Kindle and restart KOReader.
4. Open **Screen** in the top menu and tick **Fast refresh (inkdrv)**. The screen flashes once.

It draws in **8 gray tones** by default: smooth text edges and gray images. For black and white with dithered grays (changes settle a little faster), untick **Fast refresh: 8 gray tones**.

Updating works the same way: unzip the new version over the old one, restart KOReader, then untick and re-tick **Fast refresh (inkdrv)** to load the new driver.

## What changes while it's on

- **Faster updates:** page turns, menus and typing start to show within a few milliseconds.
- **UI settings:** the plugin turns off "Flash buttons and menu items" and turns on "Avoid mandatory black flashes in UI" (Screen → E-ink settings). Your own values come back when you untick it.
- **Flashing refreshes** (KOReader's periodic full refresh, for example) still use the stock waveforms.
- **The driver gives the display back** after 3 s without updates, on sleep and when KOReader exits.

## Status and troubleshooting

Long-press **Fast refresh (inkdrv)** in the Screen menu for a status line: version, mode, panel temperature and counters.

| You see | Why |
|---|---|
| "unsupported firmware" or "unsupported device" | This build is only for the Kindle and firmware above. Nothing was changed. |
| Stock refreshes for a minute | The panel is outside 18–30 °C, or the battery is under 10 %. The driver steps aside and tries again later. |
| Big changes appear in a few quick steps | The battery is under 20 %: large updates are spread over a few frames to limit current. |
| "turn off Fast refresh (kdc) first" | The kdcfast plugin is on; use one or the other. |
| Faint leftovers after many fast changes | A full refresh clears them (KOReader's menu → Screen → Refresh, or its periodic full refresh). |

A log is kept in `koreader/plugins/inkdrv.koplugin/inkdrv.log`.

## Uninstall

Untick **Fast refresh (inkdrv)**, then delete `koreader/plugins/inkdrv.koplugin`. The driver stays loaded until the next reboot, idle, and nothing on the Kindle is changed permanently.
