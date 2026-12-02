// SPDX-License-Identifier: GPL-2.0
/*
 * Borrowing the EPDC from the stock driver (mxc_epdc_v2_fb) and handing it
 * back. Proven by probe/inkprobe.c; facts in docs/hw-facts.md.
 */
#include <linux/clk.h>
#include <linux/delay.h>
#include <linux/device.h>
#include <linux/interrupt.h>
#include <linux/kallsyms.h>
#include <asm/cacheflush.h>
#include <asm/outercache.h>
#include <linux/ktime.h>

#include "ink_stock.h"

/* struct mxc_epdc_fb_data offsets, read from the stock module's code. */
enum {
	FB_EPDC_IRQ = 0x3d0, FB_DEV = 0x3d4, FB_POWER_STATE = 0x3d8,
	FB_POWERING_DOWN = 0x63c, FB_UPDATES_ACTIVE = 0x63d, FB_VCOM_STEPS = 0xc1c,
	FB_CLK_PIX = 0x3f4,
	FB_SCAN_END = 0xc20,		/* past the last field used (FB_VCOM_STEPS) */
};

#define INK_WB_BYTES (800 * 600 * 2)

#define FB_FIELD(s, type, off) (*(type *)((u8 *)(s)->fb + (off)))

static void *sym(const char *name)
{
	char full[96];

	snprintf(full, sizeof(full), "mxc_epdc_v2_fb:%s", name);
	return (void *)kallsyms_lookup_name(full);
}

/*
 * The stock working buffer: fb_data keeps working_buffer_virt, _phys and _size
 * side by side (Amazon's struct). Found by that signature, a kernel pointer,
 * a DRAM address and the WB size, and checked against WB_ADDR at each borrow.
 */
static void find_stock_wb(struct ink_stock *s)
{
	const u32 *f = s->fb;
	int i;

	for (i = 2; i < FB_SCAN_END / 4; i++) {
		if (f[i] == INK_WB_BYTES && f[i - 1] >= 0x80000000u && f[i - 1] < 0xA0000000u &&
		    f[i - 2] >= PAGE_OFFSET) {
			s->wb_virt = (u16 *)f[i - 2];
			s->wb_phys = f[i - 1];
			return;
		}
	}
}

/* The stock WB if it is the one the EPDC used before this borrow, else NULL. */
u16 *ink_stock_wb(const struct ink_stock *s, const struct ink_saved *sv)
{
	return s->wb_virt && sv->wb_addr == s->wb_phys ? s->wb_virt : NULL;
}

/* Clean and invalidate the caches over the stock WB, as the stock driver does
 * around MXCFB_GET_WORK_BUFFER: before reading what the PXP wrote, and after
 * our writes so the PXP reads them. Its mapping may be ioremap_cache. */
void ink_stock_wb_sync(const struct ink_stock *s)
{
	flush_cache_all();
	outer_flush_range(s->wb_phys, s->wb_phys + INK_WB_BYTES);
}

/* Resolves the stock driver and checks the fb_data offsets against live state. */
int ink_stock_find(struct ink_stock *s)
{
	void **g_fb = sym("g_fb_data");
	void __iomem **base = sym("epdc_v2_base");

	s->paused = sym("mxc_epdc_paused");
	s->powerup = sym("epdc_powerup");
	s->powerdown = sym("epdc_powerdown");
	s->write_vcom = sym("fp9929_write_vcom");
	s->get_temp = sym("fp9929_get_temperature");
	if (!g_fb || !base || !s->paused || !s->powerup || !s->powerdown || !s->write_vcom || !s->get_temp)
		return -ENOENT;
	s->fb = *g_fb;
	s->regs = *base;
	if (!s->fb || !s->regs)
		return -ENODEV;
	s->dev = FB_FIELD(s, struct device *, FB_DEV);
	s->irq = FB_FIELD(s, int, FB_EPDC_IRQ);
	if (!s->dev || strcmp(dev_name(s->dev), "20f4000.epdc") || s->irq <= 0 ||
	    FB_FIELD(s, int, FB_POWER_STATE) > 1)
		return -EINVAL;
	find_stock_wb(s);
	return 0;
}

static int wait_luts_idle(const struct ink_stock *s, unsigned int ms)
{
	ktime_t t0 = ktime_get();

	while ((ink_rd(s, R_STATUS_LUTS) & ~1u) || ink_rd(s, R_STATUS_LUTS2)) {
		if (ktime_ms_delta(ktime_get(), t0) > ms)
			return -EBUSY;
		usleep_range(100, 200);
	}
	return 0;
}

/*
 * Pauses the stock driver, powers the panel through it, waits for its
 * updates to finish, takes the interrupt, and points the EPDC at our
 * working buffer and waveform.
 */
int ink_stock_borrow(struct ink_stock *s, struct ink_saved *sv, u32 wb_phys, u32 wfm_phys)
{
	bool cold = FB_FIELD(s, int, FB_POWER_STATE) == 0;	/* POWER_STATE_OFF */

	*s->paused = 1;			/* new stock updates are refused from here */
	smp_mb();
	/*
	 * Never borrow under a stock update in flight (queued, in the PxP, or on
	 * the panel): its interrupt work would race our registers. Borrowing
	 * during a running GC16 rebooted the device (2026-12-01). The stock
	 * driver clears updates_active only when all its updates are done.
	 */
	if (FB_FIELD(s, bool, FB_UPDATES_ACTIVE)) {
		*s->paused = 0;
		return -EBUSY;
	}
	s->powerup(s->fb);
	s->write_vcom(FB_FIELD(s, u8, FB_VCOM_STEPS));
	/*
	 * Cold (the stock driver powered down after its last update, the usual
	 * case after our own idle release): nothing of its is pending, and its
	 * VCOM hrtimer switches VCOM on 16 ms after powerup; the first LUT waits
	 * for that (vcom_ready), not the borrow. Warm (it was just active): VCOM
	 * is on, but let its interrupt work finish.
	 */
	s->vcom_ready = ktime_add_ms(ktime_get(), cold ? 17 : 0);
	if (wait_luts_idle(s, 2000)) {
		*s->paused = 0;
		return -EBUSY;
	}
	if (!cold)
		msleep(50);
	disable_irq(s->irq);
	*sv = (struct ink_saved){
		ink_rd(s, R_WVADDR), ink_rd(s, R_WB_ADDR), ink_rd(s, R_WB_ADDR_TCE),
		ink_rd(s, R_FORMAT), ink_rd(s, R_TEMP), ink_rd(s, R_DEBUG),
		ink_rd(s, R_IRQ_MASK), ink_rd(s, R_IRQ_MASK1), ink_rd(s, R_IRQ_MASK2),
		ink_rd(s, R_TCE_VSCAN), clk_get_rate(FB_FIELD(s, struct clk *, FB_CLK_PIX)),
	};
	ink_wr(s, R_IRQ_MASK, 0);
	ink_wr(s, R_IRQ_MASK1, 0);
	ink_wr(s, R_IRQ_MASK2, 0);
	ink_wr(s, R_IRQ + CLR, ~0u);
	ink_wr(s, R_IRQ1 + CLR, ~0u);
	ink_wr(s, R_IRQ2 + CLR, ~0u);
	ink_wr(s, R_WVADDR, wfm_phys);
	ink_wr(s, R_WB_ADDR, wb_phys);
	ink_wr(s, R_WB_ADDR_TCE, wb_phys);
	ink_wr(s, R_TEMP, 0);		/* our waveform: every band shares one block */
	return 0;
}

/*
 * The pixel clock's gate and divider are CLK_SET_RATE_GATE: the rate changes
 * only while unprepared. EPDC_AXI shares the gate bit, so between disable and
 * enable no EPDC register is touched; the TCE must be idle (hw-facts Phase 2).
 */
static int set_pixclk(struct ink_stock *s, unsigned long hz)
{
	struct clk *pix = FB_FIELD(s, struct clk *, FB_CLK_PIX);
	int rc;

	clk_disable_unprepare(pix);
	rc = clk_set_rate(pix, hz);
	clk_prepare_enable(pix);
	return rc;
}

/*
 * Our panel timing: pixel clock `pixclk` (frame rate scales with it) and
 * `vblank_extra` more FRAME_BEGIN lines, so the LUT data fetched in vertical
 * blanking still fits (TCE underrun otherwise, hw-facts). Idle only.
 */
int ink_stock_timing(struct ink_stock *s, unsigned long pixclk, u32 vblank_extra)
{
	struct clk *pix = FB_FIELD(s, struct clk *, FB_CLK_PIX);
	struct clk *src = clk_get_parent(clk_get_parent(pix));	/* above the divider */
	unsigned long src_rate = clk_get_rate(src), before = clk_get_rate(pix);
	long round = clk_round_rate(pix, pixclk);
	/* Blank lines go after the last data line (FRAME_END, bits 23..16). Lines
	 * added to FRAME_BEGIN delay the data against the gate scan: everything
	 * lands that many panel rows late (2026-12-01, camera). */
	u32 vscan = ink_rd(s, R_TCE_VSCAN), end = (vscan >> 16 & 0xFF) + vblank_extra;

	if (round <= 0 || end > 0xFF)
		return -EINVAL;
	if (set_pixclk(s, round) || clk_get_rate(src) != src_rate) {
		set_pixclk(s, before);
		return -EINVAL;
	}
	ink_wr(s, R_TCE_VSCAN, (vscan & ~0xFF0000u) | end << 16);
	return 0;
}

/* Restores the stock configuration; call with no LUT of ours running. */
void ink_stock_return(struct ink_stock *s, const struct ink_saved *sv)
{
	ink_wr(s, R_TCE_VSCAN, sv->vscan);
	if (clk_get_rate(FB_FIELD(s, struct clk *, FB_CLK_PIX)) != sv->pixclk)
		set_pixclk(s, sv->pixclk);
	ink_wr(s, R_WVADDR, sv->wvaddr);
	ink_wr(s, R_WB_ADDR, sv->wb_addr);
	ink_wr(s, R_WB_ADDR_TCE, sv->wb_addr_tce);
	ink_wr(s, R_FORMAT, sv->format);
	ink_wr(s, R_TEMP, sv->temp);
	ink_wr(s, R_DEBUG, sv->debug);
	ink_wr(s, R_IRQ + CLR, ~0u);
	ink_wr(s, R_IRQ1 + CLR, ~0u);
	ink_wr(s, R_IRQ2 + CLR, ~0u);
	ink_wr(s, R_IRQ_MASK, sv->irq_mask);
	ink_wr(s, R_IRQ_MASK1, sv->mask1);
	ink_wr(s, R_IRQ_MASK2, sv->mask2);
	enable_irq(s->irq);
	FB_FIELD(s, bool, FB_POWERING_DOWN) = true;
	s->powerdown(s->fb);
	FB_FIELD(s, bool, FB_UPDATES_ACTIVE) = false;
	*s->paused = 0;
}

/* Starts `lut` in mode 0 over the whole panel (the region doesn't scope drive, P2). */
void ink_stock_start(const struct ink_stock *s, u32 lut)
{
	ktime_t t0;

	ink_wr(s, R_UPD_ADDR, 0);
	ink_wr(s, R_UPD_CORD, 0);
	ink_wr(s, R_UPD_SIZE, 600 << 16 | 800);
	ink_wr(s, R_UPD_FIXED, 0);
	t0 = ktime_get();
	ink_wr(s, R_UPD_CTRL, UPD_FULL_STOCK | lut << 16);
	while ((ink_rd(s, R_STATUS) & STATUS_WB_BUSY) && ktime_us_delta(ktime_get(), t0) < 1000)
		cpu_relax();
}
