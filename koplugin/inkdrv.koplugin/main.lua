--[[--
Fast refresh (inkdrv): a checkbox in the Screen menu that routes KOReader's
non-flashing refreshes through the inkdrv kernel driver. See inkfb.lua.

@module koplugin.inkdrv
]]

local Device = require("device")
local InfoMessage = require("ui/widget/infomessage")
local UIManager = require("ui/uimanager")
local WidgetContainer = require("ui/widget/container/widgetcontainer")
local logger = require("logger")
local _ = require("gettext")

if not Device:isKindle() then
    return { disabled = true }
end

local SETTING = "inkdrv_enabled"
local GRAY = "inkdrv_gray"     -- 8 gray tones; on unless the user unticked it

local Drv = require("inkfb")
Drv.gray = G_reader_settings:nilOrTrue(GRAY)
local started = false   -- process-wide: FileManager and ReaderUI each make an instance

-- KOReader UI settings that work against fast refresh, set while the box is
-- ticked; the user's own values are kept in SAVED_UI and put back on untick.
--   flash_ui: tap feedback that inverts a button and waits for that refresh.
--   avoid_flashing_ui: turns menu/dialog flashes into partial refreshes.
local SAVED_UI = "inkdrv_saved_ui"
local UNSET = "unset"
local UI_OVERRIDES = {
    flash_ui = false,
    avoid_flashing_ui = true,
}

local function applyUiOverrides()
    if not G_reader_settings:readSetting(SAVED_UI) then
        local saved = {}
        for key in pairs(UI_OVERRIDES) do
            local v = G_reader_settings:readSetting(key)
            if v == nil then v = UNSET end
            saved[key] = v
        end
        G_reader_settings:saveSetting(SAVED_UI, saved)
    end
    for key, value in pairs(UI_OVERRIDES) do
        G_reader_settings:saveSetting(key, value)
    end
end

-- Puts the user's values back, except where they changed one meanwhile.
local function restoreUiOverrides()
    local saved = G_reader_settings:readSetting(SAVED_UI)
    if not saved then return end
    for key, value in pairs(UI_OVERRIDES) do
        if G_reader_settings:readSetting(key) == value and saved[key] ~= nil then
            if saved[key] == UNSET then
                G_reader_settings:delSetting(key)
            else
                G_reader_settings:saveSetting(key, saved[key])
            end
        end
    end
    G_reader_settings:delSetting(SAVED_UI)
end

local InkDrv = WidgetContainer:extend{
    name = "inkdrv",
    is_doc_only = false,
}

local function showError(msg)
    UIManager:show(InfoMessage:new{
        text = _("Fast refresh (inkdrv) could not start.") .. "\n\n" .. msg,
    })
end

function InkDrv:init()
    self.ui.menu:registerToMainMenu(self)
    if started then return end
    started = true
    if not G_reader_settings:isTrue(SETTING) then
        restoreUiOverrides()    -- left over if KOReader stopped mid-way
        return
    end
    UIManager:scheduleIn(2, function()     -- after the first screen is up
        local ok, msg = Drv:activate()
        if ok then
            applyUiOverrides()
        else
            logger.warn("inkdrv: could not start:", msg)
            G_reader_settings:makeFalse(SETTING)
            restoreUiOverrides()
            showError(msg)
        end
    end)
end

function InkDrv:setEnabled(on)
    if on then
        local ok, msg = Drv:activate()
        if ok then
            G_reader_settings:makeTrue(SETTING)
            applyUiOverrides()
        else
            G_reader_settings:makeFalse(SETTING)
            showError(msg)
        end
    else
        G_reader_settings:makeFalse(SETTING)
        restoreUiOverrides()
        Drv:deactivate()
    end
    UIManager:setDirty("all", "full")     -- redraw everything with a stock flash
end

function InkDrv:addToMainMenu(menu_items)
    menu_items.inkdrv = {
        text = _("Fast refresh (inkdrv)"),
        sorting_hint = "screen",
        help_text = _([[Drives the e-ink panel through the inkdrv kernel driver: only the pixels that change, in 8 gray tones (or black and white), 136 times a second. Changes start to show within a few milliseconds. Flashing refreshes still use the stock waveforms at full quality.

While this is on, it also turns off "Flash buttons and menu items" and turns on "Avoid mandatory black flashes in UI" (Screen → E-ink settings). Your own values come back when you untick it.

inkdrv gives the display back after a few seconds without updates, and isn't used outside 18–30 °C (panel) or with the battery under 10 %. Don't use it together with Fast refresh (kdc).

Long-press for status.]]),
        checked_func = function() return Drv.active end,
        keep_menu_open = true,
        callback = function(touchmenu_instance)
            self:setEnabled(not Drv.active)
            if touchmenu_instance then touchmenu_instance:updateItems() end
        end,
        hold_callback = function()
            UIManager:show(InfoMessage:new{ text = Drv:status() })
        end,
    }
    menu_items.inkdrv_gray = {
        text = _("Fast refresh: 8 gray tones"),
        sorting_hint = "screen",
        help_text = _([[On by default. With Fast refresh (inkdrv) on: draw 8 gray tones. Text keeps smooth edges and images show gray (dithered between neighbouring tones). Untick for black and white, with dithered grays: changes settle a little faster.]]),
        checked_func = function() return Drv.gray end,
        enabled_func = function() return Drv.active end,
        keep_menu_open = true,
        callback = function(touchmenu_instance)
            Drv.gray = not Drv.gray
            G_reader_settings:saveSetting(GRAY, Drv.gray)
            Drv:release()                         -- the next update takes the display in the new mode
            UIManager:setDirty("all", "full")
            if touchmenu_instance then touchmenu_instance:updateItems() end
        end,
    }
end

function InkDrv:onSuspend()
    if Drv.active then Drv:release() end
end

return InkDrv
