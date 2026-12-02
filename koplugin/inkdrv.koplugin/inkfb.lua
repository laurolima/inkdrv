--[[--
inkdrv fast refresh for KOReader on the Kindle Basic 3: the screen side.

While active, KOReader draws into inkdrv's shadow framebuffer (mmap of
/dev/inkdrv) instead of fb0.

  * Non-flashing refreshes (partial, ui, fast, a2) are submitted to inkdrv,
    which drives only the pixels that change, in black and white, at 136 Hz.
  * Flashing refreshes (full, flashui, flashpartial) stay stock: inkdrv
    finishes and hands the display back (with the picture: the kernel writes
    what the panel shows into the stock working buffer), the shadow is copied
    into fb0, and KOReader's own ioctl runs.

inkdrv takes the display on the first refresh that needs it, from what the
stock driver last showed, and gives it back after IDLE_S seconds without
updates, on suspend and at exit. One instance per process.
@module inkfb
]]

local ffi = require("ffi")
local C = ffi.C
local Device = require("device")
local UIManager = require("ui/uimanager")
local logger = require("logger")
local time = require("ui/time")
require("ffi/posix_h")

-- /dev/inkdrv ABI 4 (inkdrv/kmod/c/ink_abi.h; sizes checked there and in core/src/abi.rs).
ffi.cdef[[
struct inkfb_rect { uint32_t x, y, w, h; };
struct inkfb_acquire { uint32_t flags, rotate; };
struct inkfb_submit { uint32_t n, flags; struct inkfb_rect rects[16]; };
struct inkfb_stats {
    uint32_t ticks, luts_started, px_started, px_parked, px_retargeted, lut_starve, px_ingested, active_luts;
    uint32_t frames, missed_frames, underruns, tick_us_max, ingest_us_max, frame_us, acquired;
    uint32_t tick_us_sum, ingest_us_sum, ingests, latency_us_max, latency_us_sum, latencies;
    int32_t temp_c;
    uint32_t temp_handbacks, export_skips;
};
]]
local IOC_ACQUIRE   = 0x40084901
local IOC_RELEASE   = 0x00004902
local IOC_SUBMIT    = 0x41084903
local IOC_WAIT_IDLE = 0x40044904
local IOC_STATS     = 0x80604905
local FLAG_INVERT, FLAG_GRAY = 1, 2
local ERANGE, ENOTTY, EBUSY = 34, 25, 16

-- Settings that are not in the menu.
local IDLE_S = 3            -- hand the display back after this long without updates
local COOLDOWN_S = 60       -- after inkdrv refused (temperature, error), use stock this long
local MIN_BATTERY_PCT = 10  -- full-screen pushes draw current; leave a nearly empty battery to stock
local CAP_BATTERY_PCT = 20  -- below this, spread big changes: at most CAP_PIXELS start per frame
local CAP_PIXELS = 120000
local CAP_PARAM = "/sys/module/inkdrv/parameters/start_cap"
local WAIT_MS = 1000        -- longest wait for pushes in flight (a full push is ~0.2 s)
local FB_W, FB_H, FB_STRIDE = 600, 800, 608

local here = debug.getinfo(1, "S").source:match("^@(.*)/[^/]*$") or "."
if here:sub(1, 1) ~= "/" then
    local lfs = require("libs/libkoreader-lfs")
    here = lfs.currentdir() .. "/" .. here
end

local Drv = {
    dir = here,
    script = here .. "/inkdrv.sh",
    log = here .. "/inkdrv.log",
    active = false,         -- hooks installed, KOReader draws into the shadow
    fd = -1,
    acquired = false,
    acq_inv = false,
    gray = false,           -- 8 gray tones instead of black and white (from the plugin's setting)
    acq_gray = false,
    cooldown_until = 0,
    last_activity = 0,
    idle_scheduled = false,
    last_error = nil,
    n_acquires = 0,
    n_ink = 0,
    n_stock = 0,
    orig = {},
    own = {},
}

local HOOKED = {
    "refreshPartialImp", "refreshFlashPartialImp", "refreshUIImp", "refreshFlashUIImp",
    "refreshFullImp", "refreshFastImp", "refreshA2Imp", "refreshWaitForLastImp", "close",
}
local VIA_INK = {
    refreshPartialImp = true, refreshUIImp = true, refreshFastImp = true, refreshA2Imp = true,
}

local function errstr(e)
    return ffi.string(C.strerror(e)) .. " (" .. e .. ")"
end

local function readNumber(path)
    local f = io.open(path, "r")
    if not f then return nil end
    local v = tonumber(f:read("*l"))
    f:close()
    return v
end

function Drv:ioctl(req, arg)
    if C.ioctl(self.fd, ffi.cast("unsigned long", req), arg) < 0 then
        return false, ffi.errno()
    end
    return true
end

function Drv:runScript(cmd)
    local r = os.execute(string.format("sh '%s' %s >> '%s' 2>&1", self.script, cmd, self.log))
    return r == 0 or r == true
end

function Drv:logTail(n)
    local f = io.open(self.log, "r")
    if not f then return "" end
    local lines = {}
    for line in f:lines() do
        lines[#lines + 1] = line
        if #lines > n then table.remove(lines, 1) end
    end
    f:close()
    return table.concat(lines, "\n")
end

function Drv:stats()
    local s = ffi.new("struct inkfb_stats")
    if self.fd >= 0 and self:ioctl(IOC_STATS, s) then return s end
end

-- Rectangle in the framebuffer's physical coordinates, as mxc_update does it.
function Drv:physRect(fb, x, y, w, h, dither)
    local bb = fb.full_bb or fb.bb
    x, y, w, h = bb:getBoundedRect(x, y, w, h, dither and fb.dither_alignment_constraint or fb.alignment_constraint)
    x, y, w, h = bb:getPhysicalRect(x, y, w, h)
    x, y = math.max(0, x), math.max(0, y)
    w = math.min(w, FB_W - x)
    h = math.min(h, FB_H - y)
    return x, y, w, h
end

function Drv:mirror()
    ffi.copy(self.fbmem, self.shadow, self.size)
end

function Drv:refuse(why)
    self.last_error = why
    self.cooldown_until = time.now() + time.s(COOLDOWN_S)
    logger.warn("inkdrv:", why)
end

---------------------------------------------------------------- the display

function Drv:acquire(fb)
    if time.now() < self.cooldown_until then return false end
    local batt = readNumber("/sys/class/power_supply/bd71827_bat/capacity")
    if batt and batt < MIN_BATTERY_PCT then
        self:refuse("battery at " .. batt .. " %")
        return false
    end
    local f = io.open(CAP_PARAM, "w")
    if f then
        f:write((batt and batt < CAP_BATTERY_PCT) and tostring(CAP_PIXELS) or "0")
        f:close()
    end
    -- The stock driver's last update must be done: inkdrv imports what it shows.
    self.orig.refreshWaitForLastImp(fb)
    local inv = fb:getHWNightmode() and true or false
    local flags = (inv and FLAG_INVERT or 0) + (self.gray and FLAG_GRAY or 0)
    local ok, e = self:ioctl(IOC_ACQUIRE, ffi.new("struct inkfb_acquire", { flags, 3 }))
    if not ok and e == EBUSY then
        return false            -- the stock driver is still updating: this refresh goes stock, no cooldown
    end
    if not ok then
        local s = self:stats()
        self:refuse(e == ERANGE and string.format("panel at %d C, outside inkdrv's range", s and s.temp_c or 0)
                    or "acquire failed: " .. errstr(e))
        return false
    end
    self.acquired, self.acq_inv, self.acq_gray = true, inv, self.gray
    self.n_acquires = self.n_acquires + 1
    self.last_error = nil
    return true
end

-- Lets pushes in flight finish, then hands the display back with the picture.
function Drv:release()
    if not self.acquired then return end
    self:ioctl(IOC_WAIT_IDLE, ffi.new("uint32_t[1]", WAIT_MS))
    local ok, e = self:ioctl(IOC_RELEASE, nil)
    if not ok then logger.warn("inkdrv: release:", errstr(e)) end
    self.acquired = false
end

function Drv:scheduleIdle(delay)
    if self.idle_scheduled then return end
    self.idle_scheduled = true
    UIManager:scheduleIn(delay or IDLE_S, self.idle_cb)
end

function Drv:onIdleCheck()
    self.idle_scheduled = false
    if not self.acquired then return end
    local since = time.to_s(time.now() - self.last_activity)
    if since >= IDLE_S then
        self:release()
    else
        self:scheduleIdle(math.max(0.2, IDLE_S - since))
    end
end

---------------------------------------------------------------- refreshes

function Drv:stockRefresh(name, fb, x, y, w, h, d)
    self:release()
    self:mirror()
    self.n_stock = self.n_stock + 1
    return self.orig[name](fb, x, y, w, h, d)
end

function Drv:inkRefresh(name, fb, x, y, w, h, d)
    local px, py, pw, ph = self:physRect(fb, x, y, w, h, d)
    if pw <= 0 or ph <= 0 then return end
    if self.acquired and (self.acq_inv ~= (fb:getHWNightmode() and true or false) or self.acq_gray ~= self.gray) then
        self:release()      -- night mode or gray mode changed: inkdrv reads them at acquire
    end
    if not self.acquired and not self:acquire(fb) then
        return self:stockRefresh(name, fb, x, y, w, h, d)
    end
    local s = ffi.new("struct inkfb_submit")
    s.n = 1
    s.rects[0].x, s.rects[0].y, s.rects[0].w, s.rects[0].h = px, py, pw, ph
    local ok, e = self:ioctl(IOC_SUBMIT, s)
    if not ok then
        -- ERANGE: the panel left the temperature window and inkdrv already
        -- handed back; release is harmless then, and needed otherwise.
        self:release()
        self:refuse(e == ERANGE and "panel left inkdrv's temperature range" or "submit failed: " .. errstr(e))
        return self:stockRefresh(name, fb, x, y, w, h, d)
    end
    self.n_ink = self.n_ink + 1
    self.last_activity = time.now()
    self:scheduleIdle()
end

function Drv:wrap(name)
    if name == "close" then
        return function(fb, reinit)
            pcall(self.deactivate, self)     -- exiting or reinitialising: give everything back
            return self.orig.close(fb, reinit)
        end
    elseif name == "refreshWaitForLastImp" then
        return function(fb)
            if self.acquired then
                self:ioctl(IOC_WAIT_IDLE, ffi.new("uint32_t[1]", WAIT_MS))
            else
                return self.orig[name](fb)
            end
        end
    end
    local via_ink = VIA_INK[name]
    return function(fb, x, y, w, h, d)
        local ok, err = pcall(via_ink and self.inkRefresh or self.stockRefresh, self, name, fb, x, y, w, h, d)
        if not ok then
            logger.err("inkdrv:", err)
            self.last_error = tostring(err)
            pcall(self.release, self)
            self:mirror()
            return self.orig[name](fb, x, y, w, h, d)
        end
    end
end

---------------------------------------------------------------- activate / deactivate

-- Loads the module if needed (inkdrv.sh setup), opens /dev/inkdrv and takes
-- the screen over. Returns true, or false and a message.
function Drv:activate()
    if self.active then return true end
    local fb = Device.screen
    if not Device:isKindle() or fb.fb_bpp ~= 8 or fb.viewport or fb.full_bb or fb.forced_rotation
        or fb._vinfo.xres ~= FB_W or fb._vinfo.yres ~= FB_H or fb._finfo.line_length ~= FB_STRIDE then
        return false, "unsupported framebuffer (needs a Kindle Basic 3 at 8 bpp, 600x800)"
    end
    if readNumber("/sys/class/graphics/fb0/rotate") ~= 3 then
        return false, "unsupported framebuffer rotation (needs 3)"
    end
    local ok_kdc, kdc = pcall(require, "kdcdrv")
    if ok_kdc and kdc.active then
        return false, "turn off Fast refresh (kdc) first"
    end
    if not self:runScript("setup") then
        return false, "loading the module failed:\n" .. self:logTail(6)
    end
    local fd = C.open("/dev/inkdrv", bit.bor(C.O_RDWR, C.O_CLOEXEC))
    if fd < 0 then
        local e = ffi.errno()
        return false, "cannot open /dev/inkdrv: " .. errstr(e) .. (e == EBUSY and " (another program is using it)" or "")
    end
    self.fd = fd
    if not self:stats() then
        local e = ffi.errno()
        C.close(fd)
        self.fd = -1
        return false, e == ENOTTY and "the loaded inkdrv module doesn't match this plugin; reboot or rmmod it"
                      or "inkdrv stats failed: " .. errstr(e)
    end
    self.size = FB_STRIDE * FB_H
    local p = C.mmap(nil, self.size, bit.bor(C.PROT_READ, C.PROT_WRITE), C.MAP_SHARED, fd, 0)
    if p == ffi.cast("void *", -1) then
        local e = ffi.errno()
        C.close(fd)
        self.fd = -1
        return false, "cannot map inkdrv's framebuffer: " .. errstr(e)
    end
    fb:refreshWaitForLastImp()
    self.shadow = ffi.cast("uint8_t *", p)
    self.fbmem = ffi.cast("uint8_t *", fb.data)
    ffi.copy(self.shadow, self.fbmem, self.size)
    self.data_type = ffi.typeof(fb.bb.data)
    fb.bb.data = ffi.cast(self.data_type, self.shadow)
    self.idle_cb = self.idle_cb or function() self:onIdleCheck() end
    for _, name in ipairs(HOOKED) do
        self.orig[name] = fb[name]
        self.own[name] = rawget(fb, name)
        fb[name] = self:wrap(name)
    end
    self.cooldown_until = 0
    self.active = true
    logger.info("inkdrv: active")
    return true
end

-- Gives the screen back: display, framebuffer pointer and hooks.
function Drv:deactivate()
    if not self.active then return true end
    local fb = Device.screen
    self:release()
    if self.idle_scheduled then
        UIManager:unschedule(self.idle_cb)
        self.idle_scheduled = false
    end
    self:mirror()
    fb.bb.data = ffi.cast(self.data_type, self.fbmem)
    for _, name in ipairs(HOOKED) do
        fb[name] = self.own[name]
    end
    C.munmap(self.shadow, self.size)
    C.close(self.fd)
    self.fd, self.shadow = -1, nil
    self.active = false
    logger.info("inkdrv: off")
    return true
end

function Drv:version()
    local f = io.open(self.dir .. "/BUILD", "r") or io.open(self.dir .. "/VERSION", "r")
    if not f then return "?" end
    local v = f:read("*l")
    f:close()
    return v or "?"
end

function Drv:status()
    local lines = {}
    local function add(s) lines[#lines + 1] = s end
    add("inkdrv " .. self:version() .. ".")
    if not self.active then
        add("Off.")
    else
        add((self.gray and "8 gray tones. " or "Black and white. ") ..
            (self.acquired and "Driving the display." or
             "Idle (the stock driver has the display until the next update)."))
        local s = self:stats()
        if s then
            add(string.format("Panel %d C. Frames %d (%d missed), pushes started %d, LUT waits %d, underruns %d.",
                s.temp_c, s.frames, s.missed_frames, s.px_started, s.lut_starve, s.underruns))
            if s.export_skips > 0 then
                add(string.format("Hand-backs without the picture: %d.", s.export_skips))
            end
        end
        if time.now() < self.cooldown_until then
            add(string.format("Using stock refreshes for %d s more.", time.to_s(self.cooldown_until - time.now())))
        end
    end
    add(string.format("Takeovers: %d. Refreshes via inkdrv: %d, stock: %d.", self.n_acquires, self.n_ink, self.n_stock))
    if self.last_error then add("Last problem: " .. self.last_error) end
    return table.concat(lines, "\n")
end

return Drv
