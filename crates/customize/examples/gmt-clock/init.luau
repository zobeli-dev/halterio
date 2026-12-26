-- A GMT clock on the new-session canvas (docs/customizations.md). It only
-- draws, so it asks for nothing and turns on as soon as it's saved.

local DAYS = { "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday" }
local MONTHS = { "January", "February", "March", "April", "May", "June", "July",
  "August", "September", "October", "November", "December" }

local function dial(g, w, h, t)
  local cx, cy = w / 2, h / 2
  local r = math.min(w, h) / 2 - 2
  g:circle(cx, cy, r, { stroke = "border", width = 1.5 })
  for i = 0, 59 do
    local a = i / 60 * 2 * math.pi
    local hour = i % 5 == 0
    local from = hour and r - 11 or r - 5
    g:line(cx + math.sin(a) * from, cy - math.cos(a) * from,
      cx + math.sin(a) * (r - 2), cy - math.cos(a) * (r - 2),
      { color = hour and "text" or "faint", width = hour and 2 or 1 })
  end
  local function hand(turns, length, width, color)
    local a = turns * 2 * math.pi
    g:line(cx, cy, cx + math.sin(a) * length, cy - math.cos(a) * length, { color = color, width = width })
  end
  hand((t.hour % 12 + t.min / 60) / 12, r * 0.5, 3.5, "text")
  hand((t.min + t.sec / 60) / 60, r * 0.78, 2.5, "text")
  hand(t.sec / 60, r * 0.86, 1.25, "accent")
  g:circle(cx, cy, 3.5, { fill = "accent" })
end

local function offset(seconds)
  if seconds == 0 then return "GMT" end
  local sign = seconds < 0 and "-" or "+"
  local m = math.abs(seconds) // 60
  if m % 60 == 0 then return string.format("GMT%s%d", sign, m // 60) end
  return string.format("GMT%s%d:%02d", sign, m // 60, m % 60)
end

halterio.place { at = "#new-session", after = function(ctx)
  local now = halterio.now()
  local utc = halterio.date(now, "utc")
  local here = halterio.date(now, "local")
  return ui.row { gap = 28, align = "center", justify = "center",
    ui.canvas { width = 150, height = 150, draw = function(g, w, h) dial(g, w, h, utc) end },
    ui.column { gap = 4, width = 300,
      ui.text { "GMT / UTC", size = "xs", weight = "medium", color = "muted" },
      ui.text { string.format("%02d:%02d:%02d", utc.hour, utc.min, utc.sec), size = "2xl", weight = "semibold", mono = true },
      ui.text { string.format("%s, %d %s %d", DAYS[utc.weekday], utc.day, MONTHS[utc.month], utc.year), size = "sm", color = "muted" },
      ui.text { string.format("Here: %02d:%02d (%s)", here.hour, here.min, offset(here.offset)), size = "sm", color = "faint" },
    },
  }
end }

halterio.every(1, halterio.refresh)
