-- The Play place's client log (tools/play/README.md): what the client's input, GUI, character and world input did, a
-- line each, kept in the local player's attributes (PlayLog1, PlayLog2 ... and PlayLogCount) for the scenarios' log
-- probe. It names no player.
local Players = game:GetService("Players")
local UserInputService = game:GetService("UserInputService")
local ContextActionService = game:GetService("ContextActionService")
local ProximityPromptService = game:GetService("ProximityPromptService")
local TeleportService = game:GetService("TeleportService")
local Me = Players.LocalPlayer

local Count = 0
local function Log(Line)
	Count += 1
	Me:SetAttribute("PlayLog" .. Count, Line)
	Me:SetAttribute("PlayLogCount", Count)
end

local function N(Value)
	local Text = string.format("%.2f", Value)
	return if tonumber(Text) == 0 then "0.00" else Text
end

for _, Signal in { "InputBegan", "InputChanged", "InputEnded" } do
	UserInputService[Signal]:Connect(function(Input, Sunk)
		local At = Input.Position
		Log(string.format("UIS %s %s %s %s at %s %s %s delta %s %s sunk %s", Signal, Input.UserInputType.Name, Input.KeyCode.Name, Input.UserInputState.Name, N(At.X), N(At.Y), N(At.Z), N(Input.Delta.X), N(Input.Delta.Y), tostring(Sunk)))
	end)
end
UserInputService.PointerAction:Connect(function(Wheel, Pan, Pinch, Sunk)
	Log(string.format("UIS PointerAction wheel %s pan %s %s pinch %s sunk %s", N(Wheel), N(Pan.X), N(Pan.Y), N(Pinch), tostring(Sunk)))
end)
UserInputService.LastInputTypeChanged:Connect(function(Kind)
	Log("UIS LastInputType " .. Kind.Name)
end)
UserInputService.GamepadConnected:Connect(function(Gamepad)
	Log("UIS GamepadConnected " .. Gamepad.Name)
end)

-- Two actions on one key: the higher priority sinks it, so the lower one never runs
ContextActionService:BindActionAtPriority("PlayActLow", function(_, State, Input)
	Log("CAS PlayActLow " .. State.Name .. " " .. Input.KeyCode.Name)
	return Enum.ContextActionResult.Pass
end, false, 1000, Enum.KeyCode.F, Enum.KeyCode.ButtonX)
ContextActionService:BindActionAtPriority("PlayAct", function(_, State, Input)
	Log("CAS PlayAct " .. State.Name .. " " .. Input.KeyCode.Name)
	return Enum.ContextActionResult.Sink
end, false, 3000, Enum.KeyCode.F, Enum.KeyCode.ButtonX)

Me:GetMouse().Button1Down:Connect(function()
	local Target = Me:GetMouse().Target
	Log("MOUSE Button1Down on " .. (if Target then Target.Name else "nothing"))
end)

ProximityPromptService.PromptShown:Connect(function(Prompt)
	Log("PROMPT shown " .. Prompt.Parent.Name)
end)
ProximityPromptService.PromptHidden:Connect(function(Prompt)
	Log("PROMPT hidden " .. Prompt.Parent.Name)
end)
ProximityPromptService.PromptTriggered:Connect(function(Prompt)
	Log("PROMPT triggered " .. Prompt.Parent.Name)
end)

local Target = workspace:WaitForChild("Target")
local Detector = Target:WaitForChild("ClickDetector")
Detector.MouseHoverEnter:Connect(function()
	Log("CLICK hover " .. Target.Name)
end)
Detector.MouseHoverLeave:Connect(function()
	Log("CLICK leave " .. Target.Name)
end)
Detector.MouseClick:Connect(function()
	Log("CLICK click " .. Target.Name)
end)

local function Tool(Item)
	if Item:IsA("Tool") and not Item:GetAttribute("PlayLogged") then
		Item:SetAttribute("PlayLogged", true)
		Item.Equipped:Connect(function()
			Log("TOOL equipped " .. Item.Name)
		end)
		Item.Activated:Connect(function()
			Log("TOOL activated " .. Item.Name)
		end)
		Item.Unequipped:Connect(function()
			Log("TOOL unequipped " .. Item.Name)
		end)
	end
end

local Seen = {}
local function Spawned(Model)
	if Seen[Model] then
		return
	end
	Seen[Model] = true
	Log("CHAR added")
	local Humanoid = Model:WaitForChild("Humanoid")
	Humanoid.StateChanged:Connect(function(Old, New)
		Log("HUM " .. Old.Name .. " -> " .. New.Name)
	end)
	local Backpack = Me:WaitForChild("Backpack")
	for _, Item in Backpack:GetChildren() do
		Tool(Item)
	end
	Backpack.ChildAdded:Connect(Tool)
end
Me.CharacterAdded:Connect(Spawned)

local PlayerGui = Me:WaitForChild("PlayerGui")
PlayerGui.ChildAdded:Connect(function(Gui)
	if string.sub(Gui.Name, 1, 4) == "Play" then
		Log("GUI added " .. Gui.Name)
	end
end)
local Hud = PlayerGui:WaitForChild("PlayHud")
local Button = Hud:WaitForChild("Button")
Button.MouseEnter:Connect(function()
	Log("GUI enter Button")
end)
Button.MouseLeave:Connect(function()
	Log("GUI leave Button")
end)
Button.MouseButton1Click:Connect(function()
	Log("GUI MouseButton1Click Button")
end)
Button.Activated:Connect(function(Input)
	Log("GUI Activated Button by " .. Input.UserInputType.Name)
end)
local Box = Hud:WaitForChild("Box")
Box.Focused:Connect(function()
	Log("GUI Focused Box")
end)
Box.FocusLost:Connect(function(Enter)
	Log("GUI FocusLost Box enter " .. tostring(Enter))
end)

-- what the client hears of a teleport the server starts for it
Me.OnTeleport:Connect(function(State)
	Log("TELEPORT state " .. State.Name)
end)
TeleportService.TeleportInitFailed:Connect(function(_, Result)
	Log("TELEPORT init failed " .. Result.Name)
end)

if Me.Character then
	task.spawn(Spawned, Me.Character)
end
Me:SetAttribute("PlayLogReady", true)
