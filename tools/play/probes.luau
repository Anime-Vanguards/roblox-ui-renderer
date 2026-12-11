-- The Play scenarios' probes (tools/play/README.md). Each reads what a step checks on the client and returns it as one
-- line, the same on a Roblox client (the capture's job) and in r-interface play (the session's eval), so the two lines can be
-- compared (a step's line is its label, a colon and what its probe returned). A probe never yields. Numbers have two decimals unless a probe says otherwise; a step may compare them
-- within a tolerance. Nothing a probe returns names the player or the account: the captures are public.
local Players = game:GetService("Players")
local Me = Players.LocalPlayer
local Probe = {}

local function N(Value, Places)
	local Format = "%." .. (Places or 2) .. "f"
	local Text = string.format(Format, Value)
	-- (no "-0.00")
	return if tonumber(Text) == 0 then string.format(Format, 0) else Text
end

local function V3(Value, Places)
	return N(Value.X, Places) .. " " .. N(Value.Y, Places) .. " " .. N(Value.Z, Places)
end

local function OnOff(Value)
	return if Value then "on" else "off"
end

local function Character()
	local Model = Me.Character
	local Humanoid = Model and Model:FindFirstChildOfClass("Humanoid")
	local Root = Model and Model:FindFirstChild("HumanoidRootPart")
	return Model, Humanoid, Root
end

local function Sorted(List)
	table.sort(List)
	return if #List > 0 then table.concat(List, ", ") else "none"
end

-- Frame 0 of a scenario: the character is in the world with its Humanoid and root, the place's log is listening, and the
-- controls are there (the place's own, or Roblox's PlayerModule in a place without them).
function Probe.ready()
	local Model, Humanoid, Root = Character()
	if not (Model and Humanoid and Root and Model.Parent) or Me:GetAttribute("PlayLogReady") ~= true then
		return false
	end
	local Scripts = Me:FindFirstChild("PlayerScripts")
	return Me:GetAttribute("PlayControls") == true or (Scripts ~= nil and Scripts:FindFirstChild("PlayerModule") ~= nil)
end

-- The place's own parts in the Workspace
function Probe.place()
	local Names = {}
	for _, Child in workspace:GetChildren() do
		if Child:IsA("BasePart") and Child:GetAttribute("Play") then
			table.insert(Names, Child.Name)
		end
	end
	return "parts " .. Sorted(Names)
end

function Probe.character()
	local Model, Humanoid, Root = Character()
	if not Model then
		return "none"
	end
	local Parts = 0
	for _, Part in Model:GetDescendants() do
		if Part:IsA("BasePart") then
			Parts += 1
		end
	end
	return string.format(
		"%s, %s, health %s / %s, %d parts",
		if Humanoid then Humanoid.RigType.Name else "no Humanoid",
		if Root then "a root" else "no root",
		if Humanoid then N(Humanoid.Health, 0) else "-",
		if Humanoid then N(Humanoid.MaxHealth, 0) else "-",
		Parts
	)
end

function Probe.root()
	local _, _, Root = Character()
	return if Root then "root at " .. V3(Root.Position) else "no root"
end

-- Which way the character faces
function Probe.facing()
	local _, _, Root = Character()
	return if Root then "facing " .. V3(Root.CFrame.LookVector) else "no root"
end

function Probe.humanoid()
	local _, Humanoid = Character()
	if not Humanoid then
		return "no Humanoid"
	end
	return string.format("%s, moving %s, on %s", Humanoid:GetState().Name, V3(Humanoid.MoveDirection), Humanoid.FloorMaterial.Name)
end

-- The PlayerGui's ScreenGuis the place made (Roblox's own are left out), in DisplayOrder
function Probe.gui()
	local PlayerGui = Me:FindFirstChildOfClass("PlayerGui")
	local Guis = {}
	for _, Gui in (if PlayerGui then PlayerGui:GetChildren() else {}) do
		if Gui:IsA("ScreenGui") and string.sub(Gui.Name, 1, 4) == "Play" then
			table.insert(Guis, Gui)
		end
	end
	table.sort(Guis, function(A, B)
		return if A.DisplayOrder ~= B.DisplayOrder then A.DisplayOrder < B.DisplayOrder else A.Name < B.Name
	end)
	local Names = {}
	for _, Gui in Guis do
		table.insert(Names, Gui.Name .. (if Gui.Enabled then "" else " (off)"))
	end
	return if #Names > 0 then table.concat(Names, ", ") else "none"
end

function Probe.backpack()
	local Backpack = Me:FindFirstChildOfClass("Backpack")
	local Names = {}
	for _, Tool in (if Backpack then Backpack:GetChildren() else {}) do
		table.insert(Names, Tool.Name)
	end
	return Sorted(Names)
end

function Probe.tool()
	local Model = Me.Character
	local Held = Model and Model:FindFirstChildOfClass("Tool")
	return if Held then "holding " .. Held.Name else "holding nothing"
end

function Probe.camera()
	local Camera = workspace.CurrentCamera
	local Subject = Camera.CameraSubject
	return string.format("%s, following %s, field of view %s", Camera.CameraType.Name, if Subject then Subject.ClassName else "nothing", N(Camera.FieldOfView, 1))
end

-- Where the camera is and which way it looks
function Probe.view()
	local Frame = workspace.CurrentCamera.CFrame
	return "at " .. V3(Frame.Position) .. ", looking " .. V3(Frame.LookVector)
end

function Probe.coreGui()
	local StarterGui = game:GetService("StarterGui")
	local States = {}
	for _, Kind in { "PlayerList", "Health", "Backpack", "Chat", "EmotesMenu" } do
		table.insert(States, Kind .. " " .. OnOff(StarterGui:GetCoreGuiEnabled(Enum.CoreGuiType[Kind])))
	end
	return table.concat(States, ", ")
end

-- The place's button where the client lays it out (AbsolutePosition and AbsoluteSize) and its ScreenGui's frame, with
-- the ScreenGui's insets: the button sits at offset (40, 100) in a ScreenGui that ignores the top bar's inset
function Probe.button()
	local PlayerGui = Me:FindFirstChildOfClass("PlayerGui")
	local Hud = PlayerGui and PlayerGui:FindFirstChild("PlayHud")
	local Button = Hud and Hud:FindFirstChild("Button")
	if not Button then
		return "no button"
	end
	return string.format(
		"button at %s %s size %s %s; ScreenGui at %s %s size %s %s, %s, inset %s",
		N(Button.AbsolutePosition.X),
		N(Button.AbsolutePosition.Y),
		N(Button.AbsoluteSize.X),
		N(Button.AbsoluteSize.Y),
		N(Hud.AbsolutePosition.X),
		N(Hud.AbsolutePosition.Y),
		N(Hud.AbsoluteSize.X),
		N(Hud.AbsoluteSize.Y),
		Hud.ScreenInsets.Name,
		if Hud.IgnoreGuiInset then "ignored" else "kept"
	)
end

-- GuiService's insets: GetGuiInset's two corners, then where the top bar's Rect ends. Not where it starts: the
-- capture's clients (Roblox clients with core scripts on a fixed frame clock, headless or rendered) read 0 there, where the
-- rendered clients of r-interface's earlier measurements read 164, past the menu button and the Unibar (notes/interaction.md,
-- "Roblox's own GUI"); which one a player's client reads is not settled here
function Probe.inset()
	local GuiService = game:GetService("GuiService")
	local TopLeft, BottomRight = GuiService:GetGuiInset()
	local Bar = GuiService.TopbarInset
	return string.format(
		"%s %s / %s %s, top bar to %s %s",
		N(TopLeft.X, 0),
		N(TopLeft.Y, 0),
		N(BottomRight.X, 0),
		N(BottomRight.Y, 0),
		N(Bar.Max.X, 0),
		N(Bar.Max.Y, 0)
	)
end

function Probe.mouse()
	local UserInputService = game:GetService("UserInputService")
	local At = UserInputService:GetMouseLocation()
	return string.format("at %s %s, %s, icon %s", N(At.X, 0), N(At.Y, 0), UserInputService.MouseBehavior.Name, OnOff(UserInputService.MouseIconEnabled))
end

-- What the player's Mouse points at
function Probe.hit()
	local Mouse = Me:GetMouse()
	return (if Mouse.Target then Mouse.Target.Name else "nothing") .. " at " .. V3(Mouse.Hit.Position, 1)
end

function Probe.input()
	local UserInputService = game:GetService("UserInputService")
	local Keys = {}
	for _, Key in UserInputService:GetKeysPressed() do
		table.insert(Keys, Key.KeyCode.Name)
	end
	return string.format(
		"last %s, keys %s, %d gamepads, touch %s, keyboard %s",
		UserInputService:GetLastInputType().Name,
		Sorted(Keys),
		#UserInputService:GetConnectedGamepads(),
		OnOff(UserInputService.TouchEnabled),
		OnOff(UserInputService.KeyboardEnabled)
	)
end

function Probe.box()
	local PlayerGui = Me:FindFirstChildOfClass("PlayerGui")
	local Hud = PlayerGui and PlayerGui:FindFirstChild("PlayHud")
	local Box = Hud and Hud:FindFirstChild("Box")
	if not Box then
		return "no box"
	end
	return string.format("%q, %s", Box.Text, if Box:IsFocused() then "focused" else "not focused")
end

function Probe.sound()
	local Sound = workspace:FindFirstChild("PlaySound")
	if not Sound then
		return "no sound"
	end
	return string.format("%s at %s s", if Sound.IsPlaying then "playing" else "stopped", N(Sound.TimePosition, 1))
end

function Probe.players()
	local Count, Characters = 0, 0
	for _, Player in Players:GetPlayers() do
		Count += 1
		if Player.Character and Player.Character.Parent then
			Characters += 1
		end
	end
	return string.format("%d players, %d characters", Count, Characters)
end

-- The head's LocalTransparencyModifier (1 in first person)
function Probe.head()
	local Model = Me.Character
	local Head = Model and Model:FindFirstChild("Head")
	return if Head then "transparency " .. N(Head.LocalTransparencyModifier) else "no head"
end

-- The Animator's leading tracks: the playing ones with the most target weight (a track fading out has a target of 0,
-- and how many still fade when the step reads depends on the frame's timing), each by its animation's set, the value
-- that holds it in the Animate script (idle, walk, run: Animate picks one of a set's animations at random), else by its
-- animation's name
function Probe.tracks()
	local _, Humanoid = Character()
	local Animator = Humanoid and Humanoid:FindFirstChildOfClass("Animator")
	if not Animator then
		return "no Animator"
	end
	local Most, Names = 0, {}
	for _, Track in Animator:GetPlayingAnimationTracks() do
		local Weight = Track.WeightTarget
		local Animation = Track.Animation
		local Set = Animation and Animation.Parent
		local Name = if Set and Set:IsA("StringValue") then Set.Name elseif Animation then Animation.Name else Track.Name
		if Weight > Most + 1e-4 then
			Most, Names = Weight, { [Name] = true }
		elseif Weight > 0 and math.abs(Weight - Most) <= 1e-4 then
			Names[Name] = true
		end
	end
	local List = {}
	for Name in Names do
		table.insert(List, Name)
	end
	return Sorted(List)
end

-- Roblox's touch controls (the PlayerModule's TouchGui)
function Probe.touchGui()
	local PlayerGui = Me:FindFirstChildOfClass("PlayerGui")
	local Touch = PlayerGui and PlayerGui:FindFirstChild("TouchGui")
	local Frame = Touch and Touch:FindFirstChild("TouchControlFrame")
	if not Frame then
		return "none"
	end
	local Names = {}
	for _, Child in Frame:GetChildren() do
		if Child:IsA("GuiObject") and Child.Visible then
			table.insert(Names, Child.Name)
		end
	end
	return Sorted(Names)
end

-- What the client arrived with: the teleport data and the arriving teleport GUI a teleport brings (none in a plain
-- join), and whether its server is a private one
function Probe.teleport()
	local TeleportService = game:GetService("TeleportService")
	local Data = TeleportService:GetLocalPlayerTeleportData()
	local Gui = TeleportService:GetArrivingTeleportGui()
	return "data " .. typeof(Data) .. ", arriving gui " .. (if Gui then Gui.ClassName else "none") .. ", private server " .. (if game.PrivateServerId ~= "" then "yes" else "no")
end

-- The lines the place's log kept since the last read of that side ("client": its PlayLog script, "server": its
-- PlayServer script, through the player's attributes), each that starts with one of the given words. Reading marks them
-- read.
function Probe.log(Side, ...)
	local Prefix = if Side == "server" then "PlaySrvLog" else "PlayLog"
	local Count = Me:GetAttribute(Prefix .. "Count") or 0
	local Read = Me:GetAttribute(Prefix .. "Read") or 0
	local Words = { ... }
	local Lines = {}
	for Index = Read + 1, Count do
		local Line = Me:GetAttribute(Prefix .. Index)
		if type(Line) == "string" then
			local Word = string.match(Line, "^(%S+)")
			if #Words == 0 or table.find(Words, Word) then
				table.insert(Lines, Line)
			end
		end
	end
	Me:SetAttribute(Prefix .. "Read", Count)
	return if #Lines > 0 then table.concat(Lines, "; ") else "nothing"
end

-- A scenario's action that is no input: on the client ("client:" names) or asked of the place's server script
function Probe.act(Name)
	local StarterGui = game:GetService("StarterGui")
	if Name == "client:hide-player-list" then
		StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.PlayerList, false)
	elseif Name == "client:hide-all" then
		StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.All, false)
	elseif Name == "client:show-all" then
		StarterGui:SetCoreGuiEnabled(Enum.CoreGuiType.All, true)
	elseif Name == "client:hud-device-safe" or Name == "client:hud-below-bar" then
		local Hud = Me:FindFirstChildOfClass("PlayerGui"):FindFirstChild("PlayHud")
		if Name == "client:hud-device-safe" then
			Hud.ScreenInsets = Enum.ScreenInsets.DeviceSafeInsets
		else
			Hud.IgnoreGuiInset = false
			Hud.ScreenInsets = Enum.ScreenInsets.CoreUISafeInsets
		end
	else
		local Remote = game:GetService("ReplicatedStorage"):FindFirstChild("PlaySetup")
		if not Remote then
			return "act: no PlaySetup remote"
		end
		Remote:FireServer(Name)
	end
	return "act: " .. Name
end
