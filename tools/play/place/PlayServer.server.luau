-- The Play place's server (tools/play/README.md): logs what reaches the server (a ClickDetector's click, a prompt's
-- trigger, a tool's activation) into the player's attributes (PlaySrvLog1 ... and PlaySrvLogCount, which replicate to
-- the client's log probe), and carries out the scenarios' actions asked through the PlaySetup remote. It names no player.
local Players = game:GetService("Players")
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local TeleportService = game:GetService("TeleportService")

-- A place id no place of the run has: the `teleport` action's teleport goes nowhere and fails
local NOWHERE = 1

local Counts = {}
local function Log(Player, Line)
	Counts[Player] = (Counts[Player] or 0) + 1
	Player:SetAttribute("PlaySrvLog" .. Counts[Player], Line)
	Player:SetAttribute("PlaySrvLogCount", Counts[Player])
end

workspace:WaitForChild("Target"):WaitForChild("ClickDetector").MouseClick:Connect(function(Player)
	Log(Player, "SRV click Target")
end)
workspace:WaitForChild("Prompt"):WaitForChild("ProximityPrompt").Triggered:Connect(function(Player)
	Log(Player, "SRV prompt triggered")
end)

-- Where an action puts the character: in front of the ladder, or near the prompt, facing -Z as at the spawn
local Spots = {
	climb = CFrame.new(30, 4, -6),
	prompt = CFrame.new(-30, 4, -4),
}

ReplicatedStorage:WaitForChild("PlaySetup").OnServerEvent:Connect(function(Player, Name)
	local Model = Player.Character
	if Spots[Name] and Model then
		Model:PivotTo(Spots[Name])
	elseif Name == "respawn" then
		Player:LoadCharacter()
	elseif Name == "sound" then
		workspace:WaitForChild("PlaySound"):Play()
	elseif Name == "teleport" then
		task.spawn(function()
			local Ok = pcall(TeleportService.TeleportAsync, TeleportService, NOWHERE, { Player })
			Log(Player, "SRV teleport " .. (if Ok then "went" else "failed"))
		end)
	end
	Log(Player, "SRV act " .. tostring(Name))
end)

TeleportService.TeleportInitFailed:Connect(function(Player, Result)
	Log(Player, "SRV teleport init failed " .. Result.Name)
end)

local function Joined(Player)
	Log(Player, "SRV joined")
	Player.OnTeleport:Connect(function(State)
		Log(Player, "SRV teleport state " .. State.Name)
	end)
	Player.CharacterAdded:Connect(function(Model)
		Model.ChildAdded:Connect(function(Item)
			if Item:IsA("Tool") and not Item:GetAttribute("PlaySrvLogged") then
				Item:SetAttribute("PlaySrvLogged", true)
				Item.Activated:Connect(function()
					Log(Player, "SRV tool activated " .. Item.Name)
				end)
			end
		end)
	end)
end
Players.PlayerAdded:Connect(Joined)
for _, Player in Players:GetPlayers() do
	Joined(Player)
end
