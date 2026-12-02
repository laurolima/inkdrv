/* SPDX-License-Identifier: GPL-2.0 */
/* Borrowing the EPDC from mxc_epdc_v2_fb (see docs/hw-facts.md). */
#ifndef INK_STOCK_H
#define INK_STOCK_H

#include <linux/io.h>
#include <linux/ktime.h>
#include <linux/types.h>

/* EPDC registers (epdc_v2_regs.h); SET/CLR are the write aliases. */
enum {
	R_CTRL = 0x000, R_WB_ADDR_TCE = 0x010, R_WVADDR = 0x020, R_WB_ADDR = 0x030,
	R_FORMAT = 0x050, R_UPD_ADDR = 0x100, R_UPD_CORD = 0x120, R_UPD_SIZE = 0x140,
	R_UPD_CTRL = 0x160, R_UPD_FIXED = 0x180, R_TEMP = 0x1A0, R_IRQ_MASK1 = 0x3C0,
	R_IRQ_MASK2 = 0x3D0, R_IRQ1 = 0x3E0, R_IRQ2 = 0x3F0, R_IRQ_MASK = 0x400,
	R_IRQ = 0x420, R_STATUS_LUTS = 0x440, R_STATUS_LUTS2 = 0x450, R_STATUS = 0x4A0,
	R_DEBUG = 0x500, R_TCE_VSCAN = 0x2A0,
	SET = 4, CLR = 8,
	IRQ_FRAME_END = 0x80000, IRQ_TCE_UNDERRUN = 0x40000,
	STATUS_WB_BUSY = 0x1,
	UPD_FULL_STOCK = 0x80000001,	/* USE_FIXED | FULL, as stock writes it */
};

struct ink_stock {
	void *fb;			/* struct mxc_epdc_fb_data (opaque) */
	void __iomem *regs;
	int *paused;
	void (*powerup)(void *fb);
	void (*powerdown)(void *fb);
	int (*write_vcom)(u8 steps);
	int (*get_temp)(int line);	/* panel °C via the FP9929 PMIC (I2C); PMIC must be on */
	struct device *dev;
	int irq;
	u16 *wb_virt;			/* the stock working buffer (cached mapping), or NULL */
	u32 wb_phys;
	ktime_t vcom_ready;		/* no LUT may start before: VCOM is on from then */
};

struct ink_saved {
	u32 wvaddr, wb_addr, wb_addr_tce, format, temp, debug, irq_mask, mask1, mask2, vscan;
	unsigned long pixclk;
};

static inline u32 ink_rd(const struct ink_stock *s, u32 off) { return readl(s->regs + off); }
static inline void ink_wr(const struct ink_stock *s, u32 off, u32 v) { writel(v, s->regs + off); }

int ink_stock_find(struct ink_stock *s);
int ink_stock_borrow(struct ink_stock *s, struct ink_saved *sv, u32 wb_phys, u32 wfm_phys);
void ink_stock_return(struct ink_stock *s, const struct ink_saved *sv);
void ink_stock_start(const struct ink_stock *s, u32 lut);
int ink_stock_timing(struct ink_stock *s, unsigned long pixclk, u32 vblank_extra);
u16 *ink_stock_wb(const struct ink_stock *s, const struct ink_saved *sv);
void ink_stock_wb_sync(const struct ink_stock *s);

#endif
