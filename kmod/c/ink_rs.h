/* SPDX-License-Identifier: GPL-2.0 */
/* The Rust core's C API (kmod/rs/src/lib.rs). Fixed-width types only. */
#ifndef INK_RS_H
#define INK_RS_H

#include <linux/types.h>
#include "ink_abi.h"

struct ink_engine;		/* opaque; ink_rs_engine_size() zeroed bytes */

struct ink_planes {
	u16 *wb;		/* EPDC working buffer (coherent) */
	u16 *wbs;		/* cached copy of wb */
	u8 *tgt;		/* target tone per panel pixel */
	u8 *lvl;		/* ink level when the pixel's push began */
	s8 *dc;			/* net drive per pixel, frames (+ black), paid back at rails */
	const u8 *shadow;	/* app framebuffer, FB_STRIDE x FB_H */
};

u32 ink_rs_abi_version(void);
u32 ink_rs_engine_size(void);
u32 ink_rs_engine_align(void);
int ink_rs_engine_init(struct ink_engine *e, u32 lut_cap, u32 black, u32 white);
int ink_rs_waveform(struct ink_engine *e, u8 *buf, u32 len);
int ink_rs_import(struct ink_engine *e, const struct ink_planes *p, u32 invert, const u16 *stock_wb, u32 gray);
int ink_rs_export(struct ink_engine *e, const struct ink_planes *p, u16 *stock_wb);
int ink_rs_ingest(struct ink_engine *e, const struct ink_planes *p, const struct ink_rect *r, u32 invert);
int ink_rs_tick(struct ink_engine *e, const struct ink_planes *p, u32 done_lo, u32 done_hi, u32 frame, u32 commit);
void ink_rs_set_start_cap(struct ink_engine *e, u32 cap);
int ink_rs_idle(struct ink_engine *e);
int ink_rs_quiescent(struct ink_engine *e);
void ink_rs_stats(struct ink_engine *e, struct ink_engine_stats *out);

#endif
