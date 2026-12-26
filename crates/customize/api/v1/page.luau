-- Written for customization API 1. Never edit this file (see everything.luau).

assert(halterio.api == 1)

local opened = 0

halterio.page { title = "Dashboard", icon = "home", build = function(ctx)
	assert(ctx.session == nil)
	opened = opened + 1
	return ui.column { gap = 12,
		ui.row { gap = 8, align = "center",
			ui.icon { "clock", size = 14, color = "muted" },
			ui.text { "Coming soon…", size = "lg", weight = "semibold" },
		},
		ui.text { "In " .. (ctx.project or "every project"), color = "muted" },
		ui.button { label = "Opened " .. opened, on_click = function() halterio.refresh() end },
	}
end }
