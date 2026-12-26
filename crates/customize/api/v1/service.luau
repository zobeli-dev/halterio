-- Written for customization API 1. Never edit this file (see everything.luau).

halterio.serve("all", function(args)
	local ran = halterio.run("git", { "status", "--porcelain=v1" }, { cwd = "/work/app", timeout = 5, env = { LANG = "C" } })
	local fetched = halterio.fetch("https://api.example.com/x", { method = "GET", headers = { Accept = "application/json" }, timeout = 5 })
	halterio.set("name", args.name)
	local decoded = halterio.json.decode(halterio.json.encode({ ok = true }))
	print("served", halterio.id, ran.status)
	return { ran = ran.stdout, fetched = fetched.status, kept = halterio.get("name"), round = decoded.ok }
end)
