-- U16 loopback harness for r-interface: the sim kit's server.luau (load, kill, remove), with automatic loads off and the
-- StarterGui's ResetOnSpawn ScreenGui the sim place holds
return {
	Server = function(Context)
		local RS = game:GetService("ReplicatedStorage")
		local Players = game:GetService("Players")
		Players.CharacterAutoLoads = false
		local Reset = Instance.new("ScreenGui")
		Reset.Name = "ResetGui"
		Reset.ResetOnSpawn = true
		local Mark = Instance.new("Frame")
		Mark.Name = "Mark"
		Mark.Size = UDim2.fromOffset(10, 10)
		Mark.Parent = Reset
		Reset.Parent = game:GetService("StarterGui")
		local f = Instance.new("RemoteFunction")
		f.Name = "U16"
		f.OnServerInvoke = function(player, op, a)
			if op == "load" then
				player.CanLoadCharacterAppearance = false
				player:LoadCharacter()
				return player.Character ~= nil
			elseif op == "kill" then
				local h = player.Character and player.Character:FindFirstChildOfClass("Humanoid")
				if h then
					h.Health = 0
				end
				return h ~= nil
			elseif op == "remove" then
				if player.Character then
					player.Character:Destroy()
				end
				player.Character = nil
				return true
			elseif op == "ping" then
				return "pong"
			end
			return false
		end
		f.Parent = RS
	end,
}
