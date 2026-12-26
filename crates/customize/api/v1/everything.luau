-- Written for customization API 1. Never edit this file: it stands for the
-- customizations people already have, and every Halterio from here on has
-- to run it as it is (crates/customize/src/api.rs).

assert(halterio.api == 1)
assert(type(halterio.id) == "string")

local state = { clicks = 0, answer = nil, on = false, tab = "a", level = 3 }

halterio.hide("#new-session-mark")
halterio.hide { "#new-session-headline", "#new-session-summary", "#session-header-agent", ".session-row-agent" }

halterio.call("all", { name = "x" }, function(value, err)
	state.answer = value and value.kept or tostring(err)
end)

halterio.every(1, function()
	state.clicks = state.clicks + 0
	halterio.refresh()
end)

local function when()
	local utc = halterio.date(halterio.now(), "utc")
	local here = halterio.date()
	return string.format("%04d-%02d-%02d %02d:%02d:%02d.%03d %d %d %d", utc.year, utc.month, utc.day, utc.hour, utc.min,
		utc.sec, utc.ms, utc.weekday, utc.yday, here.offset)
end

local function session_line(s)
	return table.concat({ s.id, s.title, s.status, tostring(s.harness), s.device, s.cwd, s.branch, s.project,
		tostring(s.updated) }, " ")
end

halterio.place { at = "#chat-composer", before = function(ctx)
	if not ctx.session then return nil end
	return ui.row { gap = 4, align = "center",
		ui.icon { "branch", size = 12, color = "muted" },
		ui.text { ctx.session.branch or "?", size = "xs", color = "muted", mono = true, truncate = true },
	}
end }

halterio.place { at = "#chat-composer", after = function(ctx)
	return ui.button { label = "Clicked " .. state.clicks, on_click = function()
		state.clicks = state.clicks + 1
		halterio.call("all", { name = ctx.project or "none" }, function(value, err)
			state.answer = value and value.kept or tostring(err)
		end)
	end }
end }

halterio.place { at = "#session-header", after = function(ctx)
	return ui.text { ctx.session.status, size = "xs", color = ui.color("accent", 0.8) }
end }

halterio.place { at = "#session-header", replace = function(ctx)
	if ctx.session.status == "idle" then return nil end
	return ui.row { gap = 6, align = "center",
		ui.icon { name = "chat" },
		ui.text { ui.span { ctx.session.title, weight = "medium" }, " ", ui.span { ctx.session.project or "", color = "muted" } },
	}
end }

halterio.place { at = ".session-row", after = function(ctx)
	return ui.text { ctx.session.status, size = "xs", color = ui.mix("muted", "accent", 0.5) }
end }

halterio.place { at = ".session-row", replace = function(ctx)
	if ctx.row.compact or ctx.row.height < 30 then return nil end
	return ui.column { gap = 2,
		ui.row { justify = "between", align = "center",
			ui.text { ctx.session.project or "", size = "xs", color = "muted" },
			ui.icon { ctx.session.status == "working" and "play" or "check", size = 11,
				color = ctx.row.selected and "accent" or "muted" },
		},
		ui.text { session_line(ctx.session), size = "sm", truncate = true },
	}
end }

halterio.place { at = "#new-session", after = function(ctx)
	assert(ctx.session == nil)
	return ui.column { gap = 8, align = "center",
		ui.text { when(), mono = true, size = "lg" },
		ui.row { gap = 16,
			ui.stat { value = "3", label = "running", delta = "+1", tone = "success" },
			ui.stat { value = ui.fmt(1234.5, { unit = "ms", decimals = 1 }), label = ctx.project or "no project" },
		},
		ui.canvas { height = 40, draw = function(c) end },
	}
end }

halterio.place { at = "#new-session", replace = function(ctx)
	return ui.column { gap = 6, align = "center",
		ui.image { "art/hello.png", height = 48, fit = "contain", radius = 8 },
		ui.text { "Good to see you", size = "xl", weight = "semibold" },
	}
end }

halterio.panel { title = "Everything", build = function(ctx)
	return ui.column { gap = 12,
		ui.text { ctx.session and ctx.session.title or "No session", size = "lg" },
		ui.rule {},
		ui.grid { columns = 2, gap = 8, ui.text { "a" }, ui.text { state.answer or "waiting" } },
		ui.space { size = 8 },
		ui.table { columns = { "Name", { label = "N", align = "end" } }, rows = { { "one", 1 }, { "two", 2 } } },
		ui.chart { type = "bar", height = 120, x = { "a", "b" }, series = { { name = "n", values = { 1, 2 }, color = ui.series(1) } } },
		ui.tabs { options = { "a", "b" }, value = state.tab, on_change = function(v) state.tab = v end },
		ui.toggle { label = "On", value = state.on, on_change = function(v) state.on = v end },
		ui.slider { label = "Level", value = state.level, min = 0, max = 10, step = 1, on_change = function(v) state.level = v end },
		ui.link { label = "Halterio", url = "https://halterio.com" },
		ui.text { table.concat(ui.map(ui.range(3), function(v) return tostring(ui.clamp(ui.lerp(0, 10, v / 3), 0, 9)) end), ",") },
		ui.text { tostring(ui.scale(0, 10, 0, 100)(5)) .. " " .. #ui.ticks(0, 10, 5) },
	}
end }

print("loaded", halterio.id)
