-- Checkout status, the git half: run by Halterio's engine once you allow it.
-- `git` runs by name, with no shell, hooks off, and Halterio's guard on its
-- arguments.

local function branch_of(head)
	-- "main...origin/main [ahead 1, behind 2]", "No commits yet on main",
	-- "HEAD (no branch)"
	local name = string.match(head, "^(.-)%.%.%.") or string.match(head, "^(%S+)")
	if string.match(head, "^No commits yet on ") then
		name = string.match(head, "^No commits yet on (%S+)")
	end
	if name == "HEAD" then
		return nil
	end
	return name
end

halterio.serve("status", function(args)
	if type(args.cwd) ~= "string" or args.cwd == "" then
		error("no folder to read", 0)
	end
	local r = halterio.run("git", { "status", "--porcelain=v1", "--branch" }, { cwd = args.cwd, timeout = 10 })
	if r.status ~= 0 then
		error(r.stderr ~= "" and r.stderr or "not a git checkout", 0)
	end
	local status = { branch = nil, ahead = 0, behind = 0, changed = 0 }
	for line in string.gmatch(r.stdout, "[^\n]+") do
		if string.sub(line, 1, 3) == "## " then
			local head = string.sub(line, 4)
			status.branch = branch_of(head)
			status.ahead = tonumber(string.match(head, "ahead (%d+)")) or 0
			status.behind = tonumber(string.match(head, "behind (%d+)")) or 0
		else
			status.changed += 1
		end
	end
	return status
end)
