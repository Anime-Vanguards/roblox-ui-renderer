-- Writes the Play scenarios' test places (tools/play/README.md), as XML so a change reads in a diff, or binary into
-- another folder, as the capture's client loads them:
--
--   lune run tools/play/place.luau [<folder> binary]
--
-- tools/play/places/playground.rbxlx: a floor and a SpawnLocation, a wall with a ClickDetector (Target), a TrussPart
-- (Ladder), a part with a ProximityPrompt (Prompt), a looped Sound, a ScreenGui with a TextButton and a TextBox, a
-- second ScreenGui that resets on spawn, a Tool in StarterPack, the place's log (place/PlayLog.client.luau), its server
-- (place/PlayServer.server.luau) and its own controls (place/PlayerModule.luau) in place of Roblox's player scripts,
-- which a client then leaves out (as it leaves out RbxCharacterSounds and the character's Animate here: empty ones).
-- tools/play/places/roblox-scripts.rbxlx: the same without the controls and the empty scripts, so a client (and r-interface
-- play) adds Roblox's own. Characters spawn without the avatar's appearance; signals are deferred.
local fs = require("@lune/fs")
local process = require("@lune/process")
local roblox = require("@lune/roblox")

local Instance, Vector3, CFrame, UDim2, Enum = roblox.Instance, roblox.Vector3, roblox.CFrame, roblox.UDim2, roblox.Enum
local Here = "tools/play/"

local function Make(Class, Properties, Parent)
	local Object = Instance.new(Class)
	for Key, Value in Properties do
		Object[Key] = Value
	end
	Object.Parent = Parent
	return Object
end

local function Script(Class, Name, File, Parent)
	return Make(Class, { Name = Name, Source = if File then fs.readFile(Here .. "place/" .. File) else "" }, Parent)
end

local function Place(OwnControls)
	local game = Instance.new("DataModel")
	local Workspace = game:GetService("Workspace")
	Workspace.SignalBehavior = Enum.SignalBehavior.Deferred
	for _, Name in { "Players", "Lighting", "ReplicatedStorage", "ServerScriptService", "StarterGui", "StarterPack", "StarterPlayer", "SoundService", "TextChatService" } do
		game:GetService(Name)
	end
	for _, Class in { "ChatWindowConfiguration", "ChatInputBarConfiguration", "BubbleChatConfiguration", "ChannelTabsConfiguration" } do
		Make(Class, {}, game:GetService("TextChatService"))
	end
	local Camera = Make("Camera", { Name = "Camera" }, Workspace)
	Workspace.CurrentCamera = Camera

	local function Part(Class, Name, Size, At, Parent)
		local Made = Make(Class, { Name = Name, Anchored = true, Size = Size, CFrame = At }, Parent or Workspace)
		Made:SetAttribute("Play", true)
		return Made
	end
	Part("Part", "Floor", Vector3.new(200, 2, 200), CFrame.new(0, -1, 0))
	local Spawn = Part("SpawnLocation", "SpawnLocation", Vector3.new(4, 1, 4), CFrame.new(0, 0.5, 0))
	Spawn.Duration = 0
	local Target = Part("Part", "Target", Vector3.new(24, 12, 1), CFrame.new(0, 6, -30))
	Make("ClickDetector", { MaxActivationDistance = 100 }, Target)
	Part("TrussPart", "Ladder", Vector3.new(2, 20, 2), CFrame.new(30, 10, -10))
	local Prompt = Part("Part", "Prompt", Vector3.new(2, 2, 2), CFrame.new(-30, 1, -10))
	Make("ProximityPrompt", { ActionText = "Use", KeyboardKeyCode = Enum.KeyCode.E, HoldDuration = 0, MaxActivationDistance = 10, RequiresLineOfSight = false }, Prompt)
	Make("Sound", { Name = "PlaySound", SoundId = "rbxasset://sounds/uuhhh.mp3", Looped = true, Volume = 0.5 }, Workspace)

	Make("RemoteEvent", { Name = "PlaySetup" }, game:GetService("ReplicatedStorage"))
	Script("Script", "PlayServer", "PlayServer.server.luau", game:GetService("ServerScriptService"))

	local StarterPlayer = game:GetService("StarterPlayer")
	StarterPlayer.LoadCharacterAppearance = false
	local PlayerScripts = Make("StarterPlayerScripts", {}, StarterPlayer)
	local CharacterScripts = Make("StarterCharacterScripts", {}, StarterPlayer)
	Script("LocalScript", "PlayLog", "PlayLog.client.luau", PlayerScripts)
	if OwnControls then
		Script("ModuleScript", "PlayerModule", "PlayerModule.luau", PlayerScripts)
		Make("LocalScript", { Name = "PlayerScriptsLoader", Source = "require(script.Parent:WaitForChild(\"PlayerModule\"))\n" }, PlayerScripts)
		Script("LocalScript", "RbxCharacterSounds", nil, PlayerScripts)
		Script("LocalScript", "Animate", nil, CharacterScripts)
	end

	local StarterGui = game:GetService("StarterGui")
	local Hud = Make("ScreenGui", { Name = "PlayHud", ResetOnSpawn = false, IgnoreGuiInset = true, ScreenInsets = Enum.ScreenInsets.None, DisplayOrder = 1 }, StarterGui)
	Make("TextButton", { Name = "Button", Position = UDim2.fromOffset(40, 100), Size = UDim2.fromOffset(200, 60), Text = "Button" }, Hud)
	Make("TextBox", { Name = "Box", Position = UDim2.fromOffset(40, 180), Size = UDim2.fromOffset(200, 40), Text = "", ClearTextOnFocus = false }, Hud)
	local Respawn = Make("ScreenGui", { Name = "PlayRespawn", ResetOnSpawn = true, IgnoreGuiInset = true, ScreenInsets = Enum.ScreenInsets.None }, StarterGui)
	Make("TextLabel", { Name = "Label", Position = UDim2.fromOffset(40, 240), Size = UDim2.fromOffset(200, 30), Text = "Resets on spawn" }, Respawn)

	local Tool = Make("Tool", { Name = "PlayTool" }, game:GetService("StarterPack"))
	Make("Part", { Name = "Handle", Size = Vector3.new(1, 1, 3), CanCollide = false }, Tool)
	return game
end

local Folder, Binary = process.args[1] or (Here .. "places"), process.args[2] == "binary"
local Extension = if Binary then ".rbxl" else ".rbxlx"
fs.writeDir(Folder)
fs.writeFile(Folder .. "/playground" .. Extension, roblox.serializePlace(Place(true), not Binary))
fs.writeFile(Folder .. "/roblox-scripts" .. Extension, roblox.serializePlace(Place(false), not Binary))
print("wrote playground" .. Extension .. " and roblox-scripts" .. Extension .. " in " .. Folder)
