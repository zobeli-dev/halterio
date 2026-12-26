-- Checkout status: a chip above the message box with the session's branch,
-- how far it is ahead of or behind its upstream, and how many files changed.
-- The git work happens in service.luau, on Halterio's engine; this side only
-- draws, in a sandbox with no files, programs or network.

local by_cwd = {} -- cwd -> the service's answer, or { error = … }
local asking = {} -- cwd -> true while a call is out

local function ask(cwd)
	if asking[cwd] then
		return
	end
	asking[cwd] = true
	halterio.call("status", { cwd = cwd }, function(status, err)
		asking[cwd] = nil
		by_cwd[cwd] = status or { error = err }
	end)
end

-- Read again every 10 s what the window has shown.
halterio.every(10, function()
	for cwd in by_cwd do
		ask(cwd)
	end
end)

local function plural(n, one, many)
	return if n == 1 then "1 " .. one else n .. " " .. many
end

halterio.place({
	at = "#chat-composer",
	after = function(ctx)
		local session = ctx.session
		if not session or not session.cwd then
			return nil
		end
		local cwd = session.cwd
		local s = by_cwd[cwd]
		if s == nil then
			ask(cwd)
			return ui.text({ "Reading git…", size = "xs", color = "faint" })
		end
		if s.error then
			return nil -- not a checkout (or git isn't installed): draw nothing
		end
		local head = s.branch or "detached"
		if s.ahead > 0 then
			head ..= " ↑" .. s.ahead
		end
		if s.behind > 0 then
			head ..= " ↓" .. s.behind
		end
		return ui.row({
			gap = 6,
			align = "center",
			on_click = function()
				ask(cwd)
			end,
			ui.text({ head, size = "xs", weight = "medium", color = "text" }),
			ui.text({
				if s.changed == 0 then "clean" else plural(s.changed, "file changed", "files changed"),
				size = "xs",
				color = if s.changed == 0 then "success" else "muted",
			}),
		})
	end,
})
