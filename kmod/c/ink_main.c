// SPDX-License-Identifier: GPL-2.0
/*
 * inkdrv: fast per-pixel e-ink drive for the Kindle Basic 3 (i.MX6SLL EPDC).
 *
 * Kernel glue only; the logic is the Rust core (ink_rs_*). While a client
 * holds /dev/inkdrv acquired, the EPDC is borrowed from mxc_epdc_v2_fb: our
 * working buffer and waveform, its interrupt off, a frame thread that runs
 * one engine tick per panel frame. Release, fd close, suspend and reboot all
 * hand the EPDC back.
 */
#include <linux/cpufreq.h>
#include <linux/debugfs.h>
#include <linux/delay.h>
#include <linux/io.h>
#include <linux/dma-mapping.h>
#include <linux/kthread.h>
#include <linux/miscdevice.h>
#include <linux/mm.h>
#include <linux/module.h>
#include <linux/mutex.h>
#include <linux/reboot.h>
#include <linux/sched.h>
#include <linux/seq_file.h>
#include <linux/slab.h>
#include <linux/suspend.h>
#include <linux/uaccess.h>
#include <linux/vmalloc.h>
#include <linux/wait.h>

#include "ink_abi.h"
#include "ink_rs.h"
#include "ink_stock.h"

static unsigned int lut_cap = 40;	/* concurrent LUTs; vblank_extra keeps 40 safe at 136 Hz */
module_param(lut_cap, uint, 0444);
static unsigned int drive = 28;		/* full push to black: trails at the camera floor (docs/phase3) */
module_param(drive, uint, 0444);
static unsigned int drive_white = 24;	/* full push to white: trails at the camera floor (docs/phase3) */
module_param(drive_white, uint, 0444);
static unsigned long pixclk_hz = 40000000;	/* 136 Hz frames (stock 25 MHz = 85 Hz) */
module_param(pixclk_hz, ulong, 0444);
static unsigned int vblank_extra = 8;	/* FRAME_END lines added: LUT fetch time in vblank */
module_param(vblank_extra, uint, 0444);
static unsigned int tick_lead_us = 1200;	/* tick this long before the frame end */
module_param(tick_lead_us, uint, 0644);
/* Panel temperature window: pushes are calibrated at ~25 °C (docs/phase3); outside
 * it acquire fails and a borrowed EPDC is handed back, both with -ERANGE. */
static int temp_min_c = 18;
module_param(temp_min_c, int, 0644);
static int temp_max_c = 30;
module_param(temp_max_c, int, 0644);
#define TEMP_EVERY (10 * HZ)
/* Pixel starts per LUT (0: no cap): the plugin sets it on a low battery, which
 * can't take the inrush of a full-screen start; the rest starts on the next frames. */
static unsigned int start_cap;
module_param(start_cap, uint, 0644);
/* 1: drive the stock working buffer in place (normally only when the 1 MB
 * contiguous allocation fails at load; see alloc_all). */
static unsigned int wb_inplace;
module_param(wb_inplace, uint, 0444);

#define WB_BYTES (INK_PIXELS * 2)
#define WFM_BYTES PAGE_SIZE * 16

static struct {
	struct mutex lock;		/* engine, planes, hardware */
	struct ink_stock st;
	struct ink_saved sv;
	struct ink_engine *eng;
	struct ink_planes pl;
	u16 *wb;
	dma_addr_t wb_phys;
	u8 *wfm;
	dma_addr_t wfm_phys;
	u8 *shadow;
	struct task_struct *thread;
	wait_queue_head_t wake, idle_wq;
	atomic_t open;
	bool acquired, releasing, kick, running, idle, dead;
	bool temp_out;			/* handed back for temperature: submits get -ERANGE */
	bool vcom_wait;			/* the first LUT since acquire waits for st.vcom_ready */
	u32 applied_cap;		/* start_cap as the engine has it */
	bool inplace;			/* D.wb is the stock WB (uncached alias), not our own */
	u16 *scratch;			/* in place: the stock entries at acquire, for import and hand-back */
	unsigned long temp_next;	/* jiffies of the next temperature reading */
	bool fe_valid;			/* last_fe is the previous frame end (TCE running) */
	u32 invert;
	ktime_t last_fe;
	ktime_t pending_since;		/* oldest submit whose changes no LUT has started yet */
	bool pending;
	struct ink_stats stats;
} D;

/*
 * Telemetry rings, read at /sys/kernel/debug/inkdrv/stats while a client
 * (KOReader) holds the device: where the time goes in real use.
 */
#define RING 64
static struct {
	struct { u32 at_ms, borrow, temp, timing, sync, import, total; u8 gray; } acq[16];
	struct { u32 at_ms, total; } rel[16];
	struct { u32 at_ms, area, changed, ingest_us; } sub[RING];
	struct { u32 at_ms, latency_us, tick_us, frame; } start[RING];
	u32 acq_n, rel_n, sub_n, start_n;
	ktime_t t0;
	struct dentry *dir;
} T;

static u32 now_ms(void)
{
	return (u32)ktime_ms_delta(ktime_get(), T.t0);
}

/* Emergency stop from the Rust panic handler: hand back, then park. */
void __noreturn ink_fatal(u32 line)
{
	pr_emerg("inkdrv: fatal error in Rust core (line %u); handing the EPDC back\n", line);
	D.dead = true;
	if (D.acquired)
		ink_stock_return(&D.st, &D.sv);
	D.acquired = false;
	wake_up_all(&D.idle_wq);
	for (;;)
		msleep(1000);
}

static u32 us_since(ktime_t t0)
{
	return (u32)ktime_us_delta(ktime_get(), t0);
}

/* One engine tick; runs with D.lock held and the EPDC borrowed. */
static void tick(void)
{
	u32 irq = ink_rd(&D.st, R_IRQ), lo = ink_rd(&D.st, R_IRQ1), hi = ink_rd(&D.st, R_IRQ2);
	ktime_t t0 = ktime_get();
	int lut;

	if (irq & IRQ_TCE_UNDERRUN) {	/* unrecoverable without a reboot (hw-facts) */
		D.stats.underruns++;
		D.dead = true;
		pr_err("inkdrv: TCE underrun; handing back, reboot to use inkdrv again\n");
		return;
	}
	ink_wr(&D.st, R_IRQ1 + CLR, lo);
	ink_wr(&D.st, R_IRQ2 + CLR, hi);
	if (start_cap != D.applied_cap) {
		D.applied_cap = start_cap;
		ink_rs_set_start_cap(D.eng, start_cap);
	}
	lut = ink_rs_tick(D.eng, &D.pl, lo, hi, D.stats.frames, !D.releasing);
	if (lut > 0) {
		wmb();			/* WB entries land before the LUT starts */
		ink_stock_start(&D.st, lut);
		{
			u32 n = T.start_n++ % RING;

			T.start[n].at_ms = now_ms();
			T.start[n].latency_us = D.pending ? us_since(D.pending_since) : 0;
			T.start[n].tick_us = us_since(t0);
			T.start[n].frame = D.stats.frames;
		}
		if (D.pending) {
			u32 lat = us_since(D.pending_since);

			D.stats.latency_us_max = max(D.stats.latency_us_max, lat);
			D.stats.latency_us_sum += lat;
			D.stats.latencies++;
			D.pending = false;
		}
	}
	D.stats.tick_us_max = max(D.stats.tick_us_max, us_since(t0));
	D.stats.tick_us_sum += us_since(t0);
	D.running = !ink_rs_quiescent(D.eng);
	D.idle = ink_rs_idle(D.eng);
	if (!D.running)
		D.fe_valid = false;	/* the TCE stops; no frame ends until the next start */
	if (D.idle || !D.running)
		wake_up_all(&D.idle_wq);
}

/* Spins for the frame-end flag up to `limit_us`; true (and cleared) if it came. */
static bool spin_frame_end(u32 limit_us)
{
	ktime_t t0 = ktime_get();

	while (!(ink_rd(&D.st, R_IRQ) & IRQ_FRAME_END)) {
		if (us_since(t0) > limit_us)
			return false;
		cpu_relax();
	}
	ink_wr(&D.st, R_IRQ + CLR, IRQ_FRAME_END);
	return true;
}

/*
 * Waits for the next frame end without burning CPU. The period is exact (set
 * by the pixel clock, hw-facts Phase 2), so once anchored on one observed
 * frame end the thread sleeps until just past the predicted one, checks the
 * flag, and advances the anchor by whole periods: a late wakeup costs nothing
 * (frames slept through count as missed). If the flag isn't up yet (the
 * prediction drifted early), it spins briefly and re-anchors. Only the first
 * frame end of a run (TCE idle before) is caught by spinning.
 */
static void wait_frame_end(void)
{
	u32 period = D.stats.frame_us, n;
	ktime_t predicted = ktime_add_us(D.last_fe, period);
	s64 late;

	if (!D.fe_valid) {
		if (!spin_frame_end(2 * period)) {
			D.stats.missed_frames++;
			return;
		}
		D.last_fe = ktime_get();
		D.fe_valid = true;
		D.stats.frames++;
		return;
	}
	late = ktime_us_delta(ktime_get(), predicted);
	if (late < -80)
		usleep_range(-late + 80, -late + 130);
	if (ink_rd(&D.st, R_IRQ) & IRQ_FRAME_END) {
		ink_wr(&D.st, R_IRQ + CLR, IRQ_FRAME_END);
		late = max_t(s64, ktime_us_delta(ktime_get(), predicted), 0);
		n = 1 + (u32)late / period;
		D.last_fe = ktime_add_us(predicted, (s64)(n - 1) * period);
	} else if (spin_frame_end(300) || spin_frame_end(2 * period)) {
		n = 1;
		D.last_fe = ktime_get();
	} else {
		D.stats.missed_frames++;
		D.fe_valid = false;
		return;
	}
	D.stats.frames += n;
	D.stats.missed_frames += n - 1;
}

/*
 * While LUTs run, tick `tick_lead_us` before the predicted frame end: a LUT
 * started late in a frame runs from the very next boundary (hw-facts P4),
 * a frame sooner than one started just after the frame end. Idle (no frame
 * ends), a submit ticks at once.
 */
static void sleep_until_tick(void)
{
	s64 due = D.stats.frame_us - tick_lead_us - ktime_us_delta(ktime_get(), D.last_fe);

	if (D.running && D.fe_valid && due > 100)
		usleep_range(due, due + 50);
}

/* Reads the panel temperature (an I2C byte, well under a frame); true if inside
 * the window. Only while borrowed: the PMIC is powered then. */
static bool temp_ok(void)
{
	D.stats.temp_c = D.st.get_temp(__LINE__);
	D.temp_next = jiffies + TEMP_EVERY;
	return D.stats.temp_c >= temp_min_c && D.stats.temp_c <= temp_max_c;
}

/* Writes the panel state into the stock WB before a hand-back, so the stock
 * driver's next update starts from what is shown. Needs every push finished. */
static void export_stock(void)
{
	u16 *stock_wb = ink_stock_wb(&D.st, &D.sv);
	int rc;

	if (D.inplace) {
		/* Our rows are in the stock WB itself: always put stock entries back
		 * (the scratch copy keeps its LUT/PTS bits), with our tones if we can. */
		rc = D.dead ? -EIO : ink_rs_export(D.eng, &D.pl, D.scratch);
		if (rc) {
			D.stats.export_skips++;
			pr_warn("inkdrv: panel state not handed back (%d); stock entries from the takeover restored\n", rc);
		}
		memcpy(D.wb, D.scratch, WB_BYTES);
		wmb();
		ink_stock_wb_sync(&D.st);	/* drop the stock driver's stale cached lines */
		return;
	}
	if (!stock_wb || D.dead) {
		D.stats.export_skips++;
		return;
	}
	rc = ink_rs_export(D.eng, &D.pl, stock_wb);
	if (rc) {
		D.stats.export_skips++;
		pr_warn("inkdrv: panel state not handed back (%d); the next stock update may misdrive\n", rc);
		return;
	}
	ink_stock_wb_sync(&D.st);
}

/* Every TEMP_EVERY while borrowed: outside the window, stop starting LUTs and,
 * once the running ones have finished, hand the EPDC back. D.lock held. */
static void check_temp(void)
{
	if (!D.acquired || D.dead)
		return;
	if (!D.temp_out && !D.releasing && time_after_eq(jiffies, D.temp_next) && !temp_ok()) {
		D.temp_out = D.releasing = true;
		D.stats.temp_handbacks++;
		pr_warn("inkdrv: panel at %d C, outside %d..%d C; handing back\n",
			D.stats.temp_c, temp_min_c, temp_max_c);
	}
	if (D.temp_out && !D.running) {
		export_stock();
		ink_stock_return(&D.st, &D.sv);
		D.acquired = D.releasing = false;
		D.stats.acquired = 0;
		wake_up_all(&D.idle_wq);
	}
}

static int frame_thread(void *unused)
{
	struct sched_param prio = { .sched_priority = 50 };
	bool go;

	sched_setscheduler(current, SCHED_FIFO, &prio);
	while (!kthread_should_stop()) {
		/* the timeout wakes an idle borrow for its temperature readings */
		wait_event_interruptible_timeout(D.wake, kthread_should_stop() || D.kick || D.running, TEMP_EVERY);
		sleep_until_tick();
		if (D.vcom_wait) {		/* cold acquire: VCOM comes on 17 ms after powerup */
			s64 left = ktime_us_delta(D.st.vcom_ready, ktime_get());

			if (left > 0)
				usleep_range(left, left + 100);
			D.vcom_wait = false;
		}
		mutex_lock(&D.lock);
		go = D.kick || D.running;
		D.kick = false;
		if (go && D.acquired && !D.dead)
			tick();
		check_temp();	/* after the tick: ~6 ms remain before the next one */
		mutex_unlock(&D.lock);
		if (D.running && D.acquired && !D.dead)
			wait_frame_end();
	}
	return 0;
}

static int do_acquire(const struct ink_acquire *a)
{
	u16 *stock_wb;
	ktime_t t0 = ktime_get(), t;
	u32 n = T.acq_n % 16;
	int rc;

	if (a->rotate != 3)
		return -EINVAL;
	if (D.dead)
		return -EIO;
	if (D.acquired)
		return -EBUSY;
	rc = ink_stock_borrow(&D.st, &D.sv, D.wb_phys, D.wfm_phys);
	if (rc)
		return rc;
	T.acq[n].at_ms = now_ms();
	T.acq[n].borrow = us_since(t0);
	t = ktime_get();
	if (!temp_ok()) {
		/* Just powered up cold, the PMIC answers 0 (-2 C) for a few ms:
		 * read again every 2 ms until VCOM is due, when it is up for sure. */
		bool ok = false;

		while (!ok && ktime_us_delta(D.st.vcom_ready, ktime_get()) > 0) {
			usleep_range(2000, 2200);
			ok = temp_ok();
		}
		if (!ok && !temp_ok()) {
			ink_stock_return(&D.st, &D.sv);
			pr_info("inkdrv: panel at %d C, outside %d..%d C; not borrowing\n",
				D.stats.temp_c, temp_min_c, temp_max_c);
			return -ERANGE;
		}
	}
	T.acq[n].temp = us_since(t);
	t = ktime_get();
	rc = ink_stock_timing(&D.st, pixclk_hz, vblank_extra);
	if (rc) {
		ink_stock_return(&D.st, &D.sv);
		return rc;
	}
	T.acq[n].timing = us_since(t);
	D.temp_out = false;
	D.invert = a->flags & INK_FLAG_INVERT;
	/* What the panel shows: the stock WB's NP fields, else the client's shadow. */
	stock_wb = ink_stock_wb(&D.st, &D.sv);
	if (D.inplace && !stock_wb) {	/* in place needs the stock WB to be the one in use */
		ink_stock_return(&D.st, &D.sv);
		return -ENODEV;
	}
	t = ktime_get();
	if (stock_wb)
		ink_stock_wb_sync(&D.st);
	if (D.inplace) {		/* read through our uncached alias; import from a copy */
		memcpy(D.scratch, D.wb, WB_BYTES);
		stock_wb = D.scratch;
	}
	T.acq[n].sync = us_since(t);
	t = ktime_get();
	ink_rs_import(D.eng, &D.pl, D.invert, stock_wb, a->flags & INK_FLAG_GRAY);
	wmb();
	T.acq[n].import = us_since(t);
	T.acq[n].total = us_since(t0);
	T.acq[n].gray = !!(a->flags & INK_FLAG_GRAY);
	T.acq_n++;
	D.vcom_wait = true;
	D.acquired = true;
	D.idle = true;
	D.running = false;
	D.fe_valid = false;
	D.last_fe = ktime_get();
	/* 11 770 us at 25 MHz and 608 lines; div_u64 takes 32-bit divisors only */
	D.stats.frame_us = (u32)div_u64(div_u64(11770ULL * 25000000 * (608 + vblank_extra), 608), pixclk_hz);
	D.stats.acquired = 1;
	return 0;
}

/* Lets running LUTs finish (nothing new starts), then hands the EPDC back. */
static int do_release(void)
{
	ktime_t t0 = ktime_get();
	long left;

	mutex_lock(&D.lock);
	if (!D.acquired) {
		mutex_unlock(&D.lock);
		return 0;
	}
	D.releasing = true;
	D.kick = true;
	mutex_unlock(&D.lock);
	wake_up(&D.wake);
	left = wait_event_timeout(D.idle_wq, !D.running || D.dead || !D.acquired, 2 * HZ);
	mutex_lock(&D.lock);
	if (D.acquired) {
		export_stock();
		ink_stock_return(&D.st, &D.sv);
	}
	D.acquired = D.releasing = D.running = false;
	D.stats.acquired = 0;
	T.rel[T.rel_n % 16].at_ms = now_ms();
	T.rel[T.rel_n % 16].total = us_since(t0);
	T.rel_n++;
	mutex_unlock(&D.lock);
	return left ? 0 : -ETIMEDOUT;
}

/* Lab126's ondemand governor hook (also used by touch input): full CPU speed
 * for 2 s plus a 1 s grace. Asked at most once a second, while content moves. */
unsigned int cpufreq_override(unsigned int is_override);

static void boost_cpu(void)
{
	static unsigned long last;

	if (time_after(jiffies, last + HZ)) {
		last = jiffies;
		cpufreq_override(1);
	}
}

static long submit(const struct ink_submit __user *arg)
{
	struct ink_submit s;
	ktime_t t0;
	int i, changed = 0;

	if (copy_from_user(&s, arg, sizeof(s)) || s.n > INK_MAX_RECTS)
		return -EINVAL;
	mutex_lock(&D.lock);
	if (!D.acquired || D.releasing || D.dead) {
		mutex_unlock(&D.lock);
		return D.temp_out ? -ERANGE : -ENODEV;
	}
	t0 = ktime_get();
	for (i = 0; i < s.n; i++)
		changed += max(ink_rs_ingest(D.eng, &D.pl, &s.rects[i], D.invert), 0);
	D.stats.ingest_us_max = max(D.stats.ingest_us_max, us_since(t0));
	D.stats.ingest_us_sum += us_since(t0);
	D.stats.ingests++;
	{
		u32 n = T.sub_n++ % RING, area = 0;

		for (i = 0; i < s.n; i++)
			area += s.rects[i].w * s.rects[i].h;
		T.sub[n].at_ms = now_ms();
		T.sub[n].area = area;
		T.sub[n].changed = changed;
		T.sub[n].ingest_us = us_since(t0);
	}
	if (changed) {
		D.idle = false;
		D.kick = true;
		if (!D.pending) {
			D.pending = true;
			D.pending_since = t0;
		}
	}
	mutex_unlock(&D.lock);
	if (changed) {
		wake_up(&D.wake);
		boost_cpu();
	}
	return changed;
}

static long ink_ioctl(struct file *f, unsigned int cmd, unsigned long arg)
{
	void __user *p = (void __user *)arg;

	switch (cmd) {
	case INK_IOC_ACQUIRE: {
		struct ink_acquire a;
		int rc;

		if (copy_from_user(&a, p, sizeof(a)))
			return -EFAULT;
		mutex_lock(&D.lock);
		rc = do_acquire(&a);
		mutex_unlock(&D.lock);
		return rc;
	}
	case INK_IOC_RELEASE:
		return do_release();
	case INK_IOC_SUBMIT:
		return submit(p);
	case INK_IOC_WAIT_IDLE: {
		u32 ms;
		long left;

		if (get_user(ms, (u32 __user *)p))
			return -EFAULT;
		left = wait_event_interruptible_timeout(D.idle_wq, D.idle || !D.acquired, msecs_to_jiffies(ms));
		return left < 0 ? left : left ? 0 : -ETIMEDOUT;
	}
	case INK_IOC_STATS: {
		struct ink_stats s;

		mutex_lock(&D.lock);
		ink_rs_stats(D.eng, &D.stats.engine);
		s = D.stats;
		mutex_unlock(&D.lock);
		return copy_to_user(p, &s, sizeof(s)) ? -EFAULT : 0;
	}
	}
	return -ENOTTY;
}

static int ink_mmap(struct file *f, struct vm_area_struct *vma)
{
	if (vma->vm_pgoff || vma->vm_end - vma->vm_start > PAGE_ALIGN(INK_FB_BYTES))
		return -EINVAL;
	return remap_vmalloc_range(vma, D.shadow, 0);
}

static int ink_open(struct inode *i, struct file *f)
{
	return atomic_cmpxchg(&D.open, 0, 1) ? -EBUSY : 0;
}

static int ink_close(struct inode *i, struct file *f)
{
	do_release();
	atomic_set(&D.open, 0);
	return 0;
}

static const struct file_operations ink_fops = {
	.owner = THIS_MODULE,
	.open = ink_open,
	.release = ink_close,
	.unlocked_ioctl = ink_ioctl,
	.mmap = ink_mmap,
};

static struct miscdevice ink_misc = {
	.minor = MISC_DYNAMIC_MINOR, .name = "inkdrv", .fops = &ink_fops, .mode = 0666,
};

static int tele_show(struct seq_file *m, void *unused)
{
	u32 i, n;

	mutex_lock(&D.lock);
	seq_printf(m, "now %u ms; acquired %d; frames %u missed %u underruns %u\n", now_ms(), D.acquired,
		   D.stats.frames, D.stats.missed_frames, D.stats.underruns);
	seq_puts(m, "acquires (us): at_ms mode borrow temp timing sync import total\n");
	for (i = T.acq_n > 16 ? T.acq_n - 16 : 0; i < T.acq_n; i++) {
		n = i % 16;
		seq_printf(m, "  %u %s %u %u %u %u %u %u\n", T.acq[n].at_ms, T.acq[n].gray ? "gray" : "bw",
			   T.acq[n].borrow, T.acq[n].temp, T.acq[n].timing, T.acq[n].sync, T.acq[n].import, T.acq[n].total);
	}
	seq_puts(m, "releases (us): at_ms total\n");
	for (i = T.rel_n > 16 ? T.rel_n - 16 : 0; i < T.rel_n; i++)
		seq_printf(m, "  %u %u\n", T.rel[i % 16].at_ms, T.rel[i % 16].total);
	seq_puts(m, "submits: at_ms area changed ingest_us\n");
	for (i = T.sub_n > RING ? T.sub_n - RING : 0; i < T.sub_n; i++) {
		n = i % RING;
		seq_printf(m, "  %u %u %u %u\n", T.sub[n].at_ms, T.sub[n].area, T.sub[n].changed, T.sub[n].ingest_us);
	}
	seq_puts(m, "LUT starts: at_ms latency_us tick_us frame\n");
	for (i = T.start_n > RING ? T.start_n - RING : 0; i < T.start_n; i++) {
		n = i % RING;
		seq_printf(m, "  %u %u %u %u\n", T.start[n].at_ms, T.start[n].latency_us, T.start[n].tick_us, T.start[n].frame);
	}
	mutex_unlock(&D.lock);
	return 0;
}

static int tele_open(struct inode *inode, struct file *f)
{
	return single_open(f, tele_show, NULL);
}

static const struct file_operations tele_fops = {
	.owner = THIS_MODULE, .open = tele_open, .read = seq_read, .llseek = seq_lseek, .release = single_release,
};

static int ink_pm(struct notifier_block *nb, unsigned long ev, void *unused)
{
	if (ev == PM_SUSPEND_PREPARE || ev == PM_HIBERNATION_PREPARE)
		do_release();
	return NOTIFY_DONE;
}

static int ink_reboot(struct notifier_block *nb, unsigned long ev, void *unused)
{
	do_release();
	return NOTIFY_DONE;
}

static struct notifier_block pm_nb = { .notifier_call = ink_pm };
static struct notifier_block reboot_nb = { .notifier_call = ink_reboot };

static void free_all(void)
{
	if (D.wb && D.inplace)
		iounmap((void __iomem __force *)D.wb);
	else if (D.wb)
		dma_free_coherent(D.st.dev, WB_BYTES, D.wb, D.wb_phys);
	vfree(D.scratch);
	if (D.wfm)
		dma_free_coherent(D.st.dev, WFM_BYTES, D.wfm, D.wfm_phys);
	vfree(D.pl.wbs);
	vfree(D.pl.tgt);
	vfree(D.pl.lvl);
	vfree(D.pl.dc);
	vfree(D.shadow);
	vfree(D.eng);
}

static int alloc_all(void)
{
	int len;

	if (!wb_inplace)
		D.wb = dma_alloc_coherent(D.st.dev, WB_BYTES, &D.wb_phys, GFP_KERNEL | __GFP_NOWARN);
	if (!D.wb && D.st.wb_virt) {
		/*
		 * No 1 MB of contiguous memory (long uptime fragments it), or forced:
		 * drive the stock WB in place. It lives in a no-map reserved region,
		 * so an uncached alias of ours doesn't shadow kernel memory; the stock
		 * driver's cached alias is idle while we borrow, and every hand-back
		 * flushes it.
		 */
		D.wb = (u16 __force *)ioremap_wc(D.st.wb_phys, WB_BYTES);
		D.scratch = vmalloc(WB_BYTES);
		if (D.wb && D.scratch) {
			D.inplace = true;
			D.wb_phys = D.st.wb_phys;
			pr_info("inkdrv: driving the stock working buffer in place\n");
		}
	}
	D.wfm = dma_alloc_coherent(D.st.dev, WFM_BYTES, &D.wfm_phys, GFP_KERNEL);
	D.pl.wbs = vzalloc(WB_BYTES);
	D.pl.tgt = vzalloc(INK_PIXELS);
	D.pl.lvl = vzalloc(INK_PIXELS);
	D.pl.dc = vzalloc(INK_PIXELS);
	D.shadow = vmalloc_user(PAGE_ALIGN(INK_FB_BYTES));
	D.eng = vzalloc(ink_rs_engine_size());
	if (!D.wb || (D.inplace && !D.scratch) || !D.wfm || !D.pl.wbs || !D.pl.tgt || !D.pl.lvl || !D.pl.dc || !D.shadow || !D.eng)
		return -ENOMEM;
	memset(D.shadow, 0xFF, INK_FB_BYTES);
	D.pl.wb = D.wb;
	D.pl.shadow = D.shadow;
	if (ink_rs_engine_init(D.eng, lut_cap, drive, drive_white))
		return -EINVAL;
	len = ink_rs_waveform(D.eng, D.wfm, WFM_BYTES);
	return len < 0 ? len : 0;
}

static int __init ink_init(void)
{
	int rc;

	BUILD_BUG_ON(sizeof(struct ink_submit) != 8 + 16 * 16);
	BUILD_BUG_ON(sizeof(struct ink_stats) != 32 + 64);
	if (ink_rs_engine_align() > PAGE_SIZE)
		return -EINVAL;
	rc = ink_stock_find(&D.st);
	if (rc) {
		pr_err("inkdrv: stock driver not found or layout mismatch (%d)\n", rc);
		return rc;
	}
	mutex_init(&D.lock);
	init_waitqueue_head(&D.wake);
	init_waitqueue_head(&D.idle_wq);
	D.stats.frame_us = 11770;
	rc = alloc_all();
	if (rc)
		goto fail;
	D.thread = kthread_run(frame_thread, NULL, "inkdrv");
	if (IS_ERR(D.thread)) {
		rc = PTR_ERR(D.thread);
		goto fail;
	}
	rc = misc_register(&ink_misc);
	if (rc) {
		kthread_stop(D.thread);
		goto fail;
	}
	register_pm_notifier(&pm_nb);
	register_reboot_notifier(&reboot_nb);
	T.t0 = ktime_get();
	T.dir = debugfs_create_dir("inkdrv", NULL);
	if (!IS_ERR_OR_NULL(T.dir))
		debugfs_create_file("stats", 0400, T.dir, NULL, &tele_fops);
	pr_info("inkdrv: abi %u, engine %u B, LUT cap %u, pushes %u/%u frames (black/white), %lu Hz pixel clock, +%u vblank lines, %d..%d C, stock WB %s%s\n",
		ink_rs_abi_version(), ink_rs_engine_size(), lut_cap, drive, drive_white, pixclk_hz, vblank_extra,
		temp_min_c, temp_max_c, D.st.wb_virt ? "found" : "NOT found (no hand-back of the picture)",
		D.inplace ? ", driven in place" : "");
	return 0;
fail:
	free_all();
	return rc;
}

static void __exit ink_exit(void)
{
	debugfs_remove_recursive(T.dir);
	unregister_reboot_notifier(&reboot_nb);
	unregister_pm_notifier(&pm_nb);
	misc_deregister(&ink_misc);
	do_release();
	kthread_stop(D.thread);
	free_all();
}

module_init(ink_init);
module_exit(ink_exit);
MODULE_LICENSE("GPL");
MODULE_DESCRIPTION("Fast per-pixel e-ink drive (borrows the EPDC from mxc_epdc_v2_fb)");
