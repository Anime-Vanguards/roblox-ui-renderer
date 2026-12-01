-- examples/trade: two players trade in one loopback run (docs/render.md "Several players in one run"). The server keeps
-- the trade: the run's own player (the story's client, Offer.luau) offers the item to the other player, whose window this
-- harness's Client builds, and who accepts it. The server checks both: only the offering player offers, only the player
-- offered to accepts, and by 1 s the trade is done.
local Players = game:GetService("Players")
local Storage = game:GetService("ReplicatedStorage")

local ITEM = "Golden Sword"

return {
	Server = function(Context)
		local Remotes = Instance.new("Folder")
		Remotes.Name = "TradeRemotes"
		Remotes:SetAttribute("Item", ITEM)
		-- (the run's own player: its client shows the story)
		Remotes:SetAttribute("Offerer", Context.Player.UserId)
		local function Remote(Name: string): RemoteEvent
			local Made = Instance.new("RemoteEvent")
			Made.Name = Name
			Made.Parent = Remotes
			return Made
		end
		local Offer, Accept, State = Remote("Offer"), Remote("Accept"), Remote("State")
		Remotes.Parent = Storage
		local Trade: { From: Player?, To: Player?, Accepted: boolean } = { Accepted = false }
		Offer.OnServerEvent:Connect(function(Player: Player)
			assert(Player.UserId == Remotes:GetAttribute("Offerer"), `{Player.Name} offered, not the offering player`)
			-- (the first other player, in the order they joined)
			for _, Other in Players:GetPlayers() do
				if Other ~= Player then
					Trade.From, Trade.To = Player, Other
					break
				end
			end
			assert(Trade.To, "nobody to offer to")
			print(`{Player.Name} offers {ITEM} to {Trade.To.Name}`)
			State:FireClient(Trade.To, "request", Player.DisplayName, Trade.To.DisplayName)
			State:FireClient(Player, "waiting", Player.DisplayName, Trade.To.DisplayName)
		end)
		Accept.OnServerEvent:Connect(function(Player: Player)
			assert(Trade.To == Player, `{Player.Name} accepted a trade not offered to them`)
			Trade.Accepted = true
			print(`{Player.Name} accepts {ITEM} from {Trade.From.Name}`)
			State:FireAllClients("done", Trade.From.DisplayName, Player.DisplayName)
		end)
		task.wait(1)
		assert(Trade.From and Trade.To and Trade.Accepted, "the trade was not offered and accepted by 1 s")
		print(`trade checked: {Trade.From.Name} ({Trade.From.UserId}) gave {ITEM} to {Trade.To.Name} ({Trade.To.UserId})`)
	end,
	Client = function(Context)
		local Me = Players.LocalPlayer
		local Remotes = Storage:WaitForChild("TradeRemotes")
		-- (the offering player's window is the story's)
		if Me.UserId == Remotes:GetAttribute("Offerer") then
			return
		end
		local TradeWindow = require(Storage:WaitForChild("TradeWindow"))
		local Gui = Instance.new("ScreenGui")
		Gui.Name = "TradeGui"
		local Status, Accept = TradeWindow.Mount(Gui, "accept", Remotes:GetAttribute("Item"), "No offer yet")
		Gui.Parent = Me:WaitForChild("PlayerGui")
		Accept.Activated:Connect(function()
			Remotes.Accept:FireServer()
		end)
		Remotes.State.OnClientEvent:Connect(function(What: string, From: string)
			if What == "request" then
				Status.Text = `{From} offers you this`
				Accept.Visible = true
			elseif What == "done" then
				Status.Text = `Traded with {From}`
				Accept.Visible = false
			end
			print(`{Me.Name} sees: {Status.Text}`)
		end)
	end,
}
