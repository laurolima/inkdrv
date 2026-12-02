// SPDX-License-Identifier: GPL-2.0
/*
 * inkprobe: borrow the i.MX6SLL EPDC from mxc_epdc_v2_fb to answer the
 * hardware questions inkdrv depends on (docs/hw-facts.md, probes P1-P17).
 *
 * /sys/kernel/debug/inkprobe/
 *   cmd        write one command per line; read returns the output log
 *   wb_a, wb_b our two working buffers (800x600 u16, panel coordinates)
 *   wfm        a full .wrf file; "acquire wfm" points the EPDC at its data
 *
 * Commands: acquire [wfm] | release | wbaddr <a|b|s> <a|b|s> | rd <off> [n]
 *   | wr <off> <val> | snap | start <lut> <mode> <x> <y> <w> <h> [ctrl]
 *   | wait <ms> | frames <n> | fill <a|b> <x> <y> <w> <h> <val>
 *   | sum <a|b> <x> <y> <w> <h> | clear
 * Register access is refused unless acquired (the EPDC clocks are gated
 * otherwise). Nothing persists: rmmod or reboot restores everything.
 */
#include <linux/clk.h>
#include <linux/debugfs.h>
#include <linux/delay.h>
#include <linux/dma-mapping.h>
#include <linux/interrupt.h>
#include <linux/io.h>
#include <linux/kallsyms.h>
#include <linux/ktime.h>
#include <linux/module.h>
#include <linux/mutex.h>
#include <linux/slab.h>
#include <linux/uaccess.h>
#include <linux/vmalloc.h>

#define W 800
#define H 600
#define WB_BYTES (W * H * 2)
#define WFM_MAX (64 * 1024)
#define LOG_MAX (32 * 1024)

static bool two_wb;		/* wb_b only for the P1 copy test: contiguous memory is scarce */
module_param(two_wb, bool, 0444);

/* EPDC registers (epdc_v2_regs.h) */
enum {
	R_CTRL = 0x000, R_WB_ADDR_TCE = 0x010, R_WVADDR = 0x020, R_WB_ADDR = 0x030,
	R_FORMAT = 0x050, R_WB_FIELD0 = 0x060, R_UPD_ADDR = 0x100, R_UPD_STRIDE = 0x110,
	R_UPD_CORD = 0x120, R_UPD_SIZE = 0x140, R_UPD_CTRL = 0x160, R_UPD_FIXED = 0x180,
	R_TEMP = 0x1A0, R_IRQ_MASK1 = 0x3C0, R_IRQ_MASK2 = 0x3D0, R_IRQ1 = 0x3E0,
	R_IRQ2 = 0x3F0, R_IRQ_MASK = 0x400, R_IRQ = 0x420, R_STATUS_LUTS = 0x440,
	R_STATUS_LUTS2 = 0x450, R_STATUS_NEXTLUT = 0x460, R_STATUS = 0x4A0,
	R_DEBUG = 0x500, R_DEBUG_LUT = 0x530, R_VERSION = 0x7F0,
	SET = 4, CLR = 8,
	IRQ_FRAME_END = 0x80000, IRQ_TCE_UNDERRUN = 0x40000, IRQ_WB_CMPLT = 0x10000,
};

/* struct mxc_epdc_fb_data offsets, read from the stock module's code (see check_layout) */
enum {
	FB_EPDC_IRQ = 0x3d0, FB_DEV = 0x3d4, FB_POWER_STATE = 0x3d8,
	FB_POWERING_DOWN = 0x63c, FB_UPDATES_ACTIVE = 0x63d, FB_VCOM_STEPS = 0xc1c,
	FB_CLK_PIX = 0x3f4,
};

struct stock {
	void *fb;
	void __iomem *regs;
	int *paused;
	void (*powerup)(void *fb);
	void (*powerdown)(void *fb);
	int (*write_vcom)(u8 steps);
	struct device *dev;
	int irq;
};

struct saved { u32 wvaddr, wb_addr, wb_addr_tce, format, irq_mask, mask1, mask2, temp, debug; };

static struct {
	struct mutex lock;
	struct stock st;
	struct saved sv;
	bool acquired;
	unsigned long clk_saved;	/* pixel clock before our first change, 0 = unchanged */
	u16 *wb[2];
	dma_addr_t wb_phys[2];
	u8 *wfm;
	dma_addr_t wfm_phys;
	size_t wfm_len;
	char *log;
	size_t log_len;
	struct dentry *dir;
} P;

#define FB_FIELD(type, off) (*(type *)((u8 *)P.st.fb + (off)))

static __printf(1, 2) void out(const char *fmt, ...)
{
	va_list ap;

	size_t at = P.log_len;

	va_start(ap, fmt);
	P.log_len += vscnprintf(P.log + P.log_len, LOG_MAX - P.log_len, fmt, ap);
	va_end(ap);
	pr_info("inkprobe: %s", P.log + at);	/* mirrored so a lockup leaves a trace */
}

static u32 rd(u32 off) { return readl(P.st.regs + off); }
static void wr(u32 off, u32 v) { writel(v, P.st.regs + off); }

static void *sym(const char *name)
{
	char full[96];

	snprintf(full, sizeof(full), "mxc_epdc_v2_fb:%s", name);
	return (void *)kallsyms_lookup_name(full);
}

/* Resolves the stock driver and checks the fb_data offsets against live state. */
static int find_stock(void)
{
	void **g_fb = sym("g_fb_data");
	void __iomem **base = sym("epdc_v2_base");

	P.st.paused = sym("mxc_epdc_paused");
	P.st.powerup = sym("epdc_powerup");
	P.st.powerdown = sym("epdc_powerdown");
	P.st.write_vcom = sym("fp9929_write_vcom");
	if (!g_fb || !base || !P.st.paused || !P.st.powerup || !P.st.powerdown || !P.st.write_vcom)
		return -ENOENT;
	P.st.fb = *g_fb;
	P.st.regs = *base;
	if (!P.st.fb || !P.st.regs)
		return -ENODEV;
	P.st.dev = FB_FIELD(struct device *, FB_DEV);
	P.st.irq = FB_FIELD(int, FB_EPDC_IRQ);
	if (!P.st.dev || strcmp(dev_name(P.st.dev), "20f4000.epdc") ||
	    P.st.irq <= 0 || FB_FIELD(int, FB_POWER_STATE) > 1)
		return -EINVAL;
	return 0;
}

static bool luts_busy(void)
{
	return (rd(R_STATUS_LUTS) & ~1u) || rd(R_STATUS_LUTS2);
}

static int wait_idle(unsigned int ms, u32 *us)
{
	ktime_t t0 = ktime_get();

	while (luts_busy()) {
		if (ktime_us_delta(ktime_get(), t0) > ms * 1000L)
			return -ETIMEDOUT;
		usleep_range(50, 100);
	}
	if (us)
		*us = ktime_us_delta(ktime_get(), t0);
	return 0;
}

static u32 wfm_data_phys(void)
{
	return P.wfm_phys + 48 + P.wfm[38] + 1 + 1;
}

static int acquire(bool use_wfm, bool force)
{
	int rc;

	if (P.acquired)
		return -EBUSY;
	if (use_wfm && P.wfm_len < 64)
		return -ENODATA;
	*P.st.paused = 1;
	P.st.powerup(P.st.fb);
	P.st.write_vcom(FB_FIELD(u8, FB_VCOM_STEPS));
	msleep(20);			/* VCOM hrtimer (16 ms) */
	rc = wait_idle(2000, NULL);
	if (rc && force) {
		out("acquire: forced with LUTs busy %08x/%08x\n", rd(R_STATUS_LUTS), rd(R_STATUS_LUTS2));
		rc = 0;
	}
	if (rc) {
		*P.st.paused = 0;
		return rc;
	}
	msleep(50);			/* let the stock interrupt work finish */
	disable_irq(P.st.irq);
	P.sv = (struct saved){ rd(R_WVADDR), rd(R_WB_ADDR), rd(R_WB_ADDR_TCE), rd(R_FORMAT),
			       rd(R_IRQ_MASK), rd(R_IRQ_MASK1), rd(R_IRQ_MASK2), rd(R_TEMP), rd(R_DEBUG) };
	wr(R_IRQ_MASK, 0);
	wr(R_IRQ_MASK1, 0);
	wr(R_IRQ_MASK2, 0);
	if (use_wfm)
		wr(R_WVADDR, wfm_data_phys());
	P.acquired = true;
	out("acquired: irq %d temp %u wvaddr %08x wb %08x/%08x format %08x\n", P.st.irq,
	    P.sv.temp, rd(R_WVADDR), P.sv.wb_addr, P.sv.wb_addr_tce, P.sv.format);
	return 0;
}

static int pixclk_set(unsigned long hz);

static int release(void)
{
	int rc;

	if (!P.acquired)
		return -EINVAL;
	rc = wait_idle(strstr(P.log, "forced") ? 100 : 5000, NULL);
	wr(R_WVADDR, P.sv.wvaddr);
	wr(R_WB_ADDR, P.sv.wb_addr);
	wr(R_WB_ADDR_TCE, P.sv.wb_addr_tce);
	wr(R_FORMAT, P.sv.format);
	wr(R_TEMP, P.sv.temp);
	wr(R_DEBUG, P.sv.debug);
	wr(R_IRQ + CLR, ~0u);
	wr(R_IRQ1 + CLR, ~0u);
	wr(R_IRQ2 + CLR, ~0u);
	wr(R_IRQ_MASK, P.sv.irq_mask);
	wr(R_IRQ_MASK1, P.sv.mask1);
	wr(R_IRQ_MASK2, P.sv.mask2);
	if (P.clk_saved) {
		pixclk_set(P.clk_saved);
		out("pixel clock restored to %lu Hz\n", clk_get_rate(FB_FIELD(struct clk *, FB_CLK_PIX)));
		P.clk_saved = 0;
	}
	enable_irq(P.st.irq);
	FB_FIELD(bool, FB_POWERING_DOWN) = true;
	P.st.powerdown(P.st.fb);
	FB_FIELD(bool, FB_UPDATES_ACTIVE) = false;
	*P.st.paused = 0;
	P.acquired = false;
	out("released%s\n", rc ? " (LUTs still busy after 5 s)" : "");
	return rc;
}

static u32 buf_phys(char c)
{
	switch (c) {
	case 'a': return P.wb_phys[0];
	case 'b': return P.wb[1] ? P.wb_phys[1] : 0;
	case 's': return P.sv.wb_addr;
	}
	return 0;
}

static int buf_index(const char *s)
{
	return *s == 'a' ? 0 : *s == 'b' && P.wb[1] ? 1 : -1;
}

static bool rect_ok(u32 x, u32 y, u32 w, u32 h)
{
	return w && h && x < W && y < H && w <= W - x && h <= H - y;
}

/* Samples n frame-end events from the raw (masked) IRQ status. */
static void frames(unsigned int n)
{
	s64 min = S64_MAX, max = 0, sum = 0;
	ktime_t last = ktime_set(0, 0), t0 = ktime_get();
	unsigned int got = 0, underrun = 0;

	wr(R_IRQ + CLR, IRQ_FRAME_END | IRQ_TCE_UNDERRUN);
	while (got < n && ktime_us_delta(ktime_get(), t0) < 2000000) {
		u32 irq = rd(R_IRQ);

		if (irq & IRQ_TCE_UNDERRUN)
			underrun++;
		if (!(irq & IRQ_FRAME_END)) {
			cpu_relax();
			continue;
		}
		wr(R_IRQ + CLR, IRQ_FRAME_END | IRQ_TCE_UNDERRUN);
		if (got++) {
			s64 d = ktime_us_delta(ktime_get(), last);

			min = min(min, d);
			max = max(max, d);
			sum += d;
		}
		last = ktime_get();
	}
	if (got < 2)
		out("frames: %u frame ends in 2 s (TCE idle?)\n", got);
	else
		out("frames: %u, period us avg %lld min %lld max %lld, underruns %u\n", got,
		    div_s64(sum, got - 1), min, max, underrun);
}

static u32 start_upd(u32 lut, u32 mode, u32 x, u32 y, u32 w, u32 h, u32 ctrl)
{
	ktime_t t0;

	wr(R_UPD_ADDR, 0);
	wr(R_UPD_CORD, y << 16 | x);
	wr(R_UPD_SIZE, h << 16 | w);
	wr(R_UPD_FIXED, 0);
	t0 = ktime_get();
	wr(R_UPD_CTRL, ctrl | lut << 16 | mode << 8);
	while ((rd(R_STATUS) & 1) && ktime_us_delta(ktime_get(), t0) < 100000)
		cpu_relax();
	return ktime_us_delta(ktime_get(), t0);
}

static bool lut_done(u32 lut)
{
	return lut < 32 ? rd(R_IRQ1) & BIT(lut) : rd(R_IRQ2) & BIT(lut - 32);
}

static ktime_t next_frame_end(void)
{
	ktime_t t0 = ktime_get();

	wr(R_IRQ + CLR, IRQ_FRAME_END);
	while (!(rd(R_IRQ) & IRQ_FRAME_END) && ktime_us_delta(ktime_get(), t0) < 100000)
		cpu_relax();
	return ktime_get();
}

/* DEBUG_LUT for one LUT; the LUT_SEL field position is probed (shift 20 or 24). */
static u32 debug_lut(u32 lut, u32 shift)
{
	wr(R_DEBUG, (P.sv.debug & ~(0x3fu << shift)) | lut << shift);
	return rd(R_DEBUG_LUT);
}

/*
 * P4/P11: with a clock LUT running, start `lut` `delay` us after a frame end,
 * then count frame ends until it completes and sample its DEBUG_LUT frame.
 */
static int phase(u32 clock, u32 lut, u32 mode, u32 delay)
{
	ktime_t fe, st, done = ktime_set(0, 0);
	u32 n = 0, i, raw[4], s20[4], s24[4];

	wr(R_IRQ1 + CLR, ~0u);
	wr(R_IRQ2 + CLR, ~0u);
	start_upd(clock, 1, 0, 0, W, H, 0x80000001);
	next_frame_end();
	fe = next_frame_end();
	while (ktime_us_delta(ktime_get(), fe) < delay)
		cpu_relax();
	st = ktime_get();
	start_upd(lut, mode, 0, 0, W, H, 0x80000001);
	for (i = 0; i < 4; i++) {
		next_frame_end();
		n++;
		wr(R_DEBUG, P.sv.debug);
		raw[i] = rd(R_DEBUG_LUT);
		s20[i] = debug_lut(lut, 20);
		s24[i] = debug_lut(lut, 24);
	}
	wr(R_DEBUG, P.sv.debug);
	while (!lut_done(lut) && n < 400) {
		ktime_t t = next_frame_end();

		if (lut_done(lut))
			done = t;
		n++;
	}
	out("phase: start %lld us after frame end; %u frame ends to completion; done %lld us after start\n",
	    ktime_us_delta(st, fe), n, ktime_to_ns(done) ? ktime_us_delta(done, st) : -1LL);
	for (i = 0; i < 4; i++)
		out("  frame %u DEBUG_LUT raw %08x sel@20 %08x sel@24 %08x\n", i + 1, raw[i], s20[i], s24[i]);
	return wait_idle(3000, NULL);
}

/* P12: start LUTs first..last back to back over the full screen. */
static int many(u32 first, u32 last, u32 mode)
{
	u32 l, busy_max = 0;

	for (l = first; l <= last; l++)
		busy_max = max(busy_max, start_upd(l, mode, 0, 0, W, H, 0x80000001));
	out("many %u..%u: max WB busy %u us, LUTS %08x/%08x NEXTLUT %08x STATUS %08x\n", first,
	    last, busy_max, rd(R_STATUS_LUTS), rd(R_STATUS_LUTS2), rd(R_STATUS_NEXTLUT), rd(R_STATUS));
	if (wait_idle(5000, NULL))
		return -ETIMEDOUT;
	out("many: done, IRQ1 %08x IRQ2 %08x\n", rd(R_IRQ1), rd(R_IRQ2));
	wr(R_IRQ1 + CLR, ~0u);
	wr(R_IRQ2 + CLR, ~0u);
	return 0;
}

/*
 * Soft-resets the EPDC the way epdc_init_settings does and restores every
 * configuration register, then clears the LUT status. Recovery experiment.
 */
static void soft_reset(void)
{
	static const u32 cfg[] = {
		R_WB_ADDR_TCE, R_WVADDR, R_WB_ADDR, 0x040, R_FORMAT, R_WB_FIELD0, 0x070, 0x080,
		0x090, 0x0A0, R_TEMP, 0x200, 0x220, 0x240, 0x260, 0x280, 0x2A0, 0x2C0, 0x2E0,
		0x300, 0x310, 0x320, R_DEBUG, 0x700,
	};
	u32 val[ARRAY_SIZE(cfg)], ctrl = rd(R_CTRL) & ~0xC0000000u;
	ktime_t t0 = ktime_get();
	int i;

	for (i = 0; i < ARRAY_SIZE(cfg); i++)
		val[i] = rd(cfg[i]);
	wr(R_CTRL + SET, 0x80000000);			/* SFTRST */
	while (!(rd(R_CTRL) & 0x40000000) && ktime_us_delta(ktime_get(), t0) < 10000)
		cpu_relax();
	wr(R_CTRL + CLR, 0x80000000);
	wr(R_CTRL + CLR, 0x40000000);			/* ungate */
	while ((rd(R_CTRL) & 0xC0000000) && ktime_us_delta(ktime_get(), t0) < 20000)
		cpu_relax();
	wr(R_CTRL, ctrl);
	for (i = 0; i < ARRAY_SIZE(cfg); i++)
		wr(cfg[i], val[i]);
	wr(R_STATUS_LUTS + CLR, ~0u);
	wr(R_STATUS_LUTS2 + CLR, ~0u);
	wr(R_IRQ_MASK, 0);
	wr(R_IRQ + CLR, ~0u);
	out("reset: %lld us, CTRL %08x, LUTS %08x/%08x, TCE_CTRL %08x\n",
	    ktime_us_delta(ktime_get(), t0), rd(R_CTRL), rd(R_STATUS_LUTS), rd(R_STATUS_LUTS2), rd(0x200));
}

/*
 * The pixel clock's gate and divider are CLK_SET_RATE_GATE: the rate changes
 * only while unprepared. EPDC_AXI shares the gate bit, so between disable and
 * enable no EPDC register may be touched; the TCE must be idle (no LUT).
 */
static int pixclk_set(unsigned long hz)
{
	struct clk *pix = FB_FIELD(struct clk *, FB_CLK_PIX);
	int rc;

	clk_disable_unprepare(pix);
	rc = clk_set_rate(pix, hz);
	clk_prepare_enable(pix);
	return rc;
}

/* Phase 2: sets the EPDC pixel clock while idle; refuses if the source above the divider would change. */
static int set_pixclk(unsigned long hz)
{
	/* epdc_pix (gate) -> epdc_podf (divider, may change) -> epdc_pre_sel (must not) */
	struct clk *pix = FB_FIELD(struct clk *, FB_CLK_PIX), *parent = clk_get_parent(clk_get_parent(pix));
	unsigned long before = clk_get_rate(pix), prate = clk_get_rate(parent);
	long round = clk_round_rate(pix, hz);
	int rc;

	if (luts_busy())
		return -EBUSY;
	if (round <= 0)
		return -EINVAL;
	if (!P.clk_saved)
		P.clk_saved = before;
	rc = pixclk_set(round);
	if (rc || clk_get_rate(parent) != prate) {
		pixclk_set(before);
		out("clk: refused (rc %d, parent %lu -> %lu)\n", rc, prate, clk_get_rate(parent));
		return rc ? rc : -EINVAL;
	}
	out("clk: %lu -> %lu Hz (asked %lu, parent %lu)\n", before, clk_get_rate(pix), hz, prate);
	return 0;
}

static void snap(void)
{
	static const struct { const char *n; u32 off; } r[] = {
		{ "CTRL", R_CTRL }, { "FORMAT", R_FORMAT }, { "WVADDR", R_WVADDR },
		{ "WB_ADDR", R_WB_ADDR }, { "WB_ADDR_TCE", R_WB_ADDR_TCE },
		{ "WB_FIELD0", R_WB_FIELD0 }, { "WB_FIELD1", R_WB_FIELD0 + 0x10 },
		{ "WB_FIELD2", R_WB_FIELD0 + 0x20 }, { "WB_FIELD3", R_WB_FIELD0 + 0x30 },
		{ "TEMP", R_TEMP }, { "UPD_CTRL", R_UPD_CTRL }, { "UPD_FIXED", R_UPD_FIXED },
		{ "IRQ", R_IRQ }, { "IRQ1", R_IRQ1 }, { "IRQ2", R_IRQ2 },
		{ "STATUS", R_STATUS }, { "STATUS_LUTS", R_STATUS_LUTS },
		{ "STATUS_LUTS2", R_STATUS_LUTS2 }, { "NEXTLUT", R_STATUS_NEXTLUT },
		{ "DEBUG", R_DEBUG }, { "DEBUG_LUT", R_DEBUG_LUT }, { "VERSION", R_VERSION },
	};
	int i;

	for (i = 0; i < ARRAY_SIZE(r); i++)
		out("%-12s %08x\n", r[i].n, rd(r[i].off));
}

static int command(char *line)
{
	char op[16], a[4] = "", b[4] = "";
	u32 v[7] = { 0 };
	int n = sscanf(line, "%15s", op);

	if (n != 1)
		return 0;
	if (!strcmp(op, "clear")) {
		P.log_len = 0;
		return 0;
	}
	if (!strcmp(op, "acquire"))
		return acquire(strstr(line, "wfm") != NULL, strstr(line, "force") != NULL);
	if (!strcmp(op, "peek")) {	/* read-only, only while stock has the clocks on */
		u32 i;

		if (P.acquired || FB_FIELD(int, FB_POWER_STATE) != 1)
			return -EPERM;
		if (sscanf(line, "%*s %x %u", &v[0], &v[1]) != 2) {
			snap();
			return 0;
		}
		for (i = 0; i < v[1] && v[0] + 4 * i < 0x4000; i++)
			out("%03x: %08x\n", (v[0] & ~3u) + 4 * i, rd((v[0] & ~3u) + 4 * i));
		return 0;
	}
	if (!P.acquired)
		return -EPERM;
	if (!strcmp(op, "release"))
		return release();
	if (!strcmp(op, "clk")) {
		unsigned long hz;

		if (sscanf(line, "%*s %lu", &hz) != 1 || hz < 10000000 || hz > 50000000)
			return -EINVAL;
		return set_pixclk(hz);
	}
	if (!strcmp(op, "reset")) {
		soft_reset();
		return 0;
	}
	if (!strcmp(op, "snap")) {
		snap();
		return 0;
	}
	if (!strcmp(op, "rd")) {
		u32 i;

		n = sscanf(line, "%*s %x %u", &v[0], &v[1]);
		if (n < 1 || v[0] >= 0x4000 || (v[0] & 3))
			return -EINVAL;
		for (i = 0; i < max(v[1], 1u) && v[0] + 4 * i < 0x4000; i++)
			out("%03x: %08x\n", v[0] + 4 * i, rd(v[0] + 4 * i));
		return 0;
	}
	if (!strcmp(op, "wr")) {
		if (sscanf(line, "%*s %x %x", &v[0], &v[1]) != 2 || v[0] >= 0x4000 || (v[0] & 3))
			return -EINVAL;
		wr(v[0], v[1]);
		out("%03x <- %08x, reads %08x\n", v[0], v[1], rd(v[0]));
		return 0;
	}
	if (!strcmp(op, "wbaddr")) {
		if (sscanf(line, "%*s %3s %3s", a, b) != 2 || !buf_phys(*a) || !buf_phys(*b))
			return -EINVAL;
		wr(R_WB_ADDR, buf_phys(*a));
		wr(R_WB_ADDR_TCE, buf_phys(*b));
		out("WB_ADDR %08x WB_ADDR_TCE %08x\n", rd(R_WB_ADDR), rd(R_WB_ADDR_TCE));
		return 0;
	}
	if (!strcmp(op, "start")) {
		n = sscanf(line, "%*s %u %u %u %u %u %u %x", &v[0], &v[1], &v[2], &v[3], &v[4], &v[5], &v[6]);
		if (n < 6 || v[0] > 63 || v[1] > 255 || !rect_ok(v[2], v[3], v[4], v[5]))
			return -EINVAL;
		if (n < 7)
			v[6] = 0x80000001;	/* USE_FIXED | FULL, as stock */
		v[6] = start_upd(v[0], v[1], v[2], v[3], v[4], v[5], v[6]);
		out("start lut %u mode %u: WB busy %u us, LUTS %08x/%08x IRQ %08x\n", v[0], v[1],
		    v[6], rd(R_STATUS_LUTS), rd(R_STATUS_LUTS2), rd(R_IRQ));
		return 0;
	}
	if (!strcmp(op, "phase")) {
		if (sscanf(line, "%*s %u %u %u %u", &v[0], &v[1], &v[2], &v[3]) != 4 ||
		    !v[0] || !v[1] || v[0] > 62 || v[1] > 62 || v[0] == v[1] || v[2] > 255 || v[3] > 11000)
			return -EINVAL;
		return phase(v[0], v[1], v[2], v[3]);
	}
	if (!strcmp(op, "many")) {
		if (sscanf(line, "%*s %u %u %u", &v[0], &v[1], &v[2]) != 3 ||
		    !v[0] || v[1] > 63 || v[0] > v[1] || v[2] > 255)
			return -EINVAL;
		return many(v[0], v[1], v[2]);
	}
	if (!strcmp(op, "wait")) {
		int rc;

		if (sscanf(line, "%*s %u", &v[0]) != 1)
			return -EINVAL;
		rc = wait_idle(v[0], &v[1]);
		out(rc ? "wait: timeout\n" : "wait: idle after %u us\n", v[1]);
		return rc;
	}
	if (!strcmp(op, "frames")) {
		if (sscanf(line, "%*s %u", &v[0]) != 1 || !v[0] || v[0] > 1000)
			return -EINVAL;
		frames(v[0]);
		return 0;
	}
	if (!strcmp(op, "fill") || !strcmp(op, "sum")) {
		bool fill = op[0] == 'f';
		u32 x, y, s = 0;
		int i;

		n = sscanf(line, "%*s %3s %u %u %u %u %x", a, &v[0], &v[1], &v[2], &v[3], &v[4]);
		i = buf_index(a);
		if (n < (fill ? 6 : 5) || i < 0 || !rect_ok(v[0], v[1], v[2], v[3]))
			return -EINVAL;
		for (y = v[1]; y < v[1] + v[3]; y++)
			for (x = v[0]; x < v[0] + v[2]; x++) {
				u16 *p = &P.wb[i][y * W + x];

				if (fill)
					*p = v[4];
				else
					s = s * 31 + *p;
			}
		wmb();
		if (!fill)
			out("sum %s %u,%u %ux%u: %08x (first %04x)\n", a, v[0], v[1], v[2], v[3], s,
			    P.wb[i][v[1] * W + v[0]]);
		return 0;
	}
	return -EINVAL;
}

static ssize_t cmd_write(struct file *f, const char __user *ubuf, size_t len, loff_t *pos)
{
	char line[128];
	int rc;

	if (len >= sizeof(line))
		return -EINVAL;
	if (copy_from_user(line, ubuf, len))
		return -EFAULT;
	line[len] = 0;
	mutex_lock(&P.lock);
	pr_info("inkprobe> %s", line);
	rc = command(line);
	if (rc)
		out("error %d: %s", rc, line);
	mutex_unlock(&P.lock);
	return rc ? rc : len;
}

static ssize_t cmd_read(struct file *f, char __user *ubuf, size_t len, loff_t *pos)
{
	ssize_t n;

	mutex_lock(&P.lock);
	n = simple_read_from_buffer(ubuf, len, pos, P.log, P.log_len);
	mutex_unlock(&P.lock);
	return n;
}

static void *blob(struct file *f, size_t *size)
{
	void *which = f->f_inode->i_private;

	*size = which == P.wfm ? WFM_MAX : WB_BYTES;
	return which;
}

static ssize_t blob_read(struct file *f, char __user *ubuf, size_t len, loff_t *pos)
{
	size_t size;
	void *b = blob(f, &size);

	return simple_read_from_buffer(ubuf, len, pos, b, b == P.wfm ? P.wfm_len : size);
}

static ssize_t blob_write(struct file *f, const char __user *ubuf, size_t len, loff_t *pos)
{
	size_t size;
	void *b = blob(f, &size);
	ssize_t n;

	mutex_lock(&P.lock);
	if (b == P.wfm && P.acquired) {
		n = -EBUSY;		/* the EPDC may be reading it */
	} else {
		n = simple_write_to_buffer(b, size, pos, ubuf, len);
		if (n > 0 && b == P.wfm)
			P.wfm_len = max_t(size_t, P.wfm_len, *pos);
	}
	mutex_unlock(&P.lock);
	return n;
}

static const struct file_operations cmd_fops = {
	.owner = THIS_MODULE, .read = cmd_read, .write = cmd_write, .llseek = default_llseek,
};

static const struct file_operations blob_fops = {
	.owner = THIS_MODULE, .read = blob_read, .write = blob_write, .llseek = default_llseek,
};

static void free_buffers(void)
{
	int i;

	for (i = 0; i < 2; i++)
		if (P.wb[i])
			dma_free_coherent(P.st.dev, WB_BYTES, P.wb[i], P.wb_phys[i]);
	if (P.wfm)
		dma_free_coherent(P.st.dev, WFM_MAX, P.wfm, P.wfm_phys);
	vfree(P.log);
}

static int __init probe_init(void)
{
	int rc = find_stock(), i;

	if (rc) {
		pr_err("inkprobe: stock driver not found or layout mismatch (%d)\n", rc);
		return rc;
	}
	mutex_init(&P.lock);
	P.log = vzalloc(LOG_MAX);
	for (i = 0; i < (two_wb ? 2 : 1); i++)
		P.wb[i] = dma_alloc_coherent(P.st.dev, WB_BYTES, &P.wb_phys[i], GFP_KERNEL);
	P.wfm = dma_alloc_coherent(P.st.dev, WFM_MAX, &P.wfm_phys, GFP_KERNEL);
	if (!P.log || !P.wb[0] || (two_wb && !P.wb[1]) || !P.wfm) {
		free_buffers();
		return -ENOMEM;
	}
	P.dir = debugfs_create_dir("inkprobe", NULL);
	debugfs_create_file("cmd", 0600, P.dir, NULL, &cmd_fops);
	debugfs_create_file("wb_a", 0600, P.dir, P.wb[0], &blob_fops);
	if (P.wb[1])
		debugfs_create_file("wb_b", 0600, P.dir, P.wb[1], &blob_fops);
	debugfs_create_file("wfm", 0600, P.dir, P.wfm, &blob_fops);
	out("inkprobe: fb %p regs %p irq %d power_state %d vcom_steps %u wb_a %pad wb_b %pad\n",
	    P.st.fb, P.st.regs, P.st.irq, FB_FIELD(int, FB_POWER_STATE),
	    FB_FIELD(u8, FB_VCOM_STEPS), &P.wb_phys[0], &P.wb_phys[1]);
	return 0;
}

static void __exit probe_exit(void)
{
	mutex_lock(&P.lock);
	if (P.acquired)
		release();
	mutex_unlock(&P.lock);
	debugfs_remove_recursive(P.dir);
	free_buffers();
}

module_init(probe_init);
module_exit(probe_exit);
MODULE_LICENSE("GPL");
MODULE_DESCRIPTION("inkdrv hardware probes: borrow the EPDC from mxc_epdc_v2_fb");
