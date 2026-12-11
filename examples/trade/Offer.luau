-- examples/trade: the offering player's trade window, the story of the run's own client (the first of the roster in
-- players.json). It offers the item to the other player; the server answers with the trade's state.
--   node cli/r-interface.mjs render --fixture examples/trade/Offer.luau --roots examples/trade/src --mode play --run-context loopback
--     --server-harness examples/trade/trade.harness.luau --client-profile examples/trade/players.json
--     --actions examples/trade/actions.json --time 1.2 [--render-client 93]
local Players = game:GetService("Players")
local Storage = game:GetService("ReplicatedStorage")

return function(Target: Frame)
	local Remotes = Storage:WaitForChild("TradeRemotes")
	local TradeWindow = require(Storage:WaitForChild("TradeWindow"))
	-- (the first other player, in the order they joined: the one the server offers to)
	local Other = "nobody"
	for _, Player in Players:GetPlayers() do
		if Player ~= Players.LocalPlayer then
			Other = Player.DisplayName
			break
		end
	end
	local Status, Offer = TradeWindow.Mount(Target, "offer", Remotes:GetAttribute("Item"), `Offer it to {Other}`)
	Offer.Activated:Connect(function()
		Remotes.Offer:FireServer()
	end)
	Remotes.State.OnClientEvent:Connect(function(What: string, From: string, To: string)
		if What == "waiting" then
			Status.Text = `Waiting for {To}`
			Offer.Visible = false
		elseif What == "done" then
			Status.Text = `{To} accepted: traded`
		end
		print(`{Players.LocalPlayer.Name} sees: {Status.Text}`)
	end)
end
