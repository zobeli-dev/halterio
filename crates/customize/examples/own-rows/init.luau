-- Own rows: the reference for drawing in place of Halterio's own
-- (docs/customizations.md, "In place of Halterio's own"). Because of that
-- it waits for the person once, though it only draws.
--
-- Halterio keeps its own rows, title and heading in the app. They come back
-- whenever a build here returns nil or fails, so nothing this file does can
-- leave the window without them.

-- The parts of Halterio's own window this hides (describe_elements lists them).
halterio.hide { "#new-session-summary", "#session-header-agent" }

local glyph = { working = "play", needs_you = "bell", errored = "error", done = "check", idle = "chat" }
local tone = { working = "accent", needs_you = "warning", errored = "danger", done = "success", idle = "faint" }

-- "17m", "3h", "2d" since `seconds` (seconds since 1970).
local function ago(seconds)
  local minutes = math.max(0, math.floor((halterio.now() - seconds) / 60))
  if minutes < 60 then return minutes .. "m" end
  if minutes < 1440 then return math.floor(minutes / 60) .. "h" end
  return math.floor(minutes / 1440) .. "d"
end

-- A sidebar row's lines. The row itself stays Halterio's: its height
-- (ctx.row.height), hover and selection, the click that opens the session,
-- its menu and its drag.
halterio.place { at = ".session-row", replace = function(ctx)
  -- Compact rows have one line of room: leave those to Halterio.
  if ctx.row.compact then return nil end
  local s = ctx.session
  return ui.column { gap = 3,
    ui.row { gap = 6, align = "center",
      ui.icon { glyph[s.status] or "chat", size = 12, color = tone[s.status] or "muted" },
      ui.text { s.title or "Untitled", size = "sm", weight = ctx.row.selected and "semibold" or "medium",
        truncate = true, grow = true },
      ui.text { ago(s.updated), size = "xs", color = "faint" },
    },
    ui.row { gap = 5, align = "center",
      ui.icon { "branch", size = 10, color = "faint" },
      ui.text { (s.branch or "no branch") .. "  ·  " .. (s.project or ""), size = "xs", color = "muted",
        truncate = true },
    },
  }
end }

-- The open session's title, with its branch.
halterio.place { at = "#session-header", replace = function(ctx)
  return ui.row { gap = 6, align = "center",
    ui.icon { "target", size = 13, color = "accent" },
    ui.text { ctx.session.title or "Untitled", size = "sm", weight = "medium" },
    ui.text { "· " .. (ctx.session.branch or "no branch"), size = "xs", color = "muted" },
  }
end }
