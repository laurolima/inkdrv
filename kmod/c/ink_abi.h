/* SPDX-License-Identifier: GPL-2.0 */
/* /dev/inkdrv interface; mirrors core/src/abi.rs (sizes checked on both sides). */
#ifndef INK_ABI_H
#define INK_ABI_H

#include <linux/ioctl.h>
#include <linux/types.h>

#define INK_PANEL_W 800
#define INK_PANEL_H 600
#define INK_PIXELS (INK_PANEL_W * INK_PANEL_H)
#define INK_FB_STRIDE 608
#define INK_FB_H 800
#define INK_FB_BYTES (INK_FB_STRIDE * INK_FB_H)
#define INK_MAX_RECTS 16
#define INK_FLAG_INVERT 1
#define INK_FLAG_GRAY 2		/* 8 tones (Gray8) instead of black and white */

struct ink_rect { __u32 x, y, w, h; };

struct ink_acquire { __u32 flags, rotate; };

struct ink_submit {
	__u32 n, flags;
	struct ink_rect rects[INK_MAX_RECTS];
};

struct ink_engine_stats {
	__u32 ticks, luts_started, px_started, px_parked;
	__u32 px_retargeted, lut_starve, px_ingested, active_luts;
};

struct ink_stats {
	struct ink_engine_stats engine;
	__u32 frames, missed_frames, underruns, tick_us_max, ingest_us_max, frame_us, acquired;
	__u32 tick_us_sum, ingest_us_sum, ingests;	/* for averages */
	__u32 latency_us_max, latency_us_sum, latencies;	/* submit with changes -> LUT start */
	__s32 temp_c;			/* last panel reading */
	__u32 temp_handbacks;		/* hand-backs because it left the window */
	__u32 export_skips;		/* hand-backs without writing the stock WB */
};

#define INK_IOC_ACQUIRE   _IOW('I', 1, struct ink_acquire)
#define INK_IOC_RELEASE   _IO('I', 2)
#define INK_IOC_SUBMIT    _IOW('I', 3, struct ink_submit)
#define INK_IOC_WAIT_IDLE _IOW('I', 4, __u32)
#define INK_IOC_STATS     _IOR('I', 5, struct ink_stats)

#endif
