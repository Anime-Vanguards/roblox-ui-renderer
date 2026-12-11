--!nocheck
-- r-interface play's request handler on the server (play/teleport.rs, the emulator's Context.OnRequest): the launcher's `--requests`
-- module answers first; then a teleport the playing player is in, to a place of the project, is let through and followed
-- (Teleported says whether it is), and a ReserveServer goes through where the run plays a project's places (Reachable).
-- Any other teleport request gets Studio's answer for a session with no web (Studio, engine/cli.rs studio_teleports), and
-- any other request goes on as with no handler.
local Requests, Teleported, Reachable, Studio = ...
local HttpService = game:GetService("HttpService")

return function(Request)
	if Requests then
		local Answer = Requests(Request)
		if Answer ~= nil then
			return Answer
		end
	end
	if Request.Service ~= "TeleportService" then
		return nil
	end
	if Request.Method ~= "TeleportAsync" then
		if Request.Method == "ReserveServer" and Reachable() then
			return nil
		end
		return Studio(Request)
	end
	local Ids = {}
	for _, Player in Request.Players do
		table.insert(Ids, Player.UserId)
	end
	-- (what the options say of the server it goes to, and the data the players carry, as JSON as a teleport carries it)
	local Options, Data, Code, Server = Request.Options, nil, "", ""
	if Options then
		local Given = Options:GetTeleportData()
		if Given ~= nil then
			Data = HttpService:JSONEncode(Given)
		end
		Code = Options.ReservedServerAccessCode
		Server = if Options.ShouldReserveServer then "new"
			elseif Options.ReservedServerId ~= "" then Options.ReservedServerId
			elseif Options.VipServerId ~= "" then Options.VipServerId
			else ""
	end
	if Teleported(Request.PlaceId, Ids, Code, Server, Data) then
		return nil
	end
	return Studio(Request)
end
