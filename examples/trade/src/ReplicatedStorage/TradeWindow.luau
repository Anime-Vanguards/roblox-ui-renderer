-- A trade window, as each player of examples/trade sees it (docs/render.md "Several players in one run"): the item, the
-- trade's state and one button, Offer for the player who offers and Accept for the one offered to (shown once an offer
-- arrives).
local TradeWindow = {}

local function Label(Name: string, Parent: Instance, Text: string, Y: number, Size: number, Bold: boolean): TextLabel
	local Made = Instance.new("TextLabel")
	Made.Name = Name
	Made.BackgroundTransparency = 1
	Made.Position = UDim2.new(0, 20, 0, Y)
	Made.Size = UDim2.new(1, -40, 0, Size + 8)
	Made.Font = if Bold then Enum.Font.GothamBold else Enum.Font.Gotham
	Made.TextSize = Size
	Made.TextColor3 = Color3.fromRGB(236, 239, 246)
	Made.TextXAlignment = Enum.TextXAlignment.Left
	Made.Text = Text
	Made.Parent = Parent
	return Made
end

-- The window in `Parent` for `Role` ("offer" or "accept"): returns its status label and its button
function TradeWindow.Mount(Parent: Instance, Role: string, Item: string, Status: string): (TextLabel, TextButton)
	local Panel = Instance.new("Frame")
	Panel.Name = "Trade"
	Panel.AnchorPoint = Vector2.new(0.5, 0.5)
	Panel.Position = UDim2.fromScale(0.5, 0.55)
	Panel.Size = UDim2.fromOffset(380, 230)
	Panel.BackgroundColor3 = Color3.fromRGB(30, 34, 46)
	Panel.BorderSizePixel = 0
	local Corner = Instance.new("UICorner")
	Corner.CornerRadius = UDim.new(0, 12)
	Corner.Parent = Panel
	Label("Title", Panel, "Trade", 16, 26, true)
	Label("Item", Panel, Item, 56, 20, false)
	local StatusLabel = Label("Status", Panel, Status, 90, 18, false)
	StatusLabel.TextColor3 = Color3.fromRGB(170, 182, 206)
	local Button = Instance.new("TextButton")
	Button.Name = if Role == "offer" then "Offer" else "Accept"
	Button.AnchorPoint = Vector2.new(0.5, 1)
	Button.Position = UDim2.new(0.5, 0, 1, -20)
	Button.Size = UDim2.fromOffset(220, 52)
	Button.BackgroundColor3 = if Role == "offer" then Color3.fromRGB(62, 118, 232) else Color3.fromRGB(44, 162, 96)
	Button.BorderSizePixel = 0
	Button.Font = Enum.Font.GothamBold
	Button.TextSize = 22
	Button.TextColor3 = Color3.new(1, 1, 1)
	Button.Text = Button.Name
	Button.Visible = Role == "offer"
	local ButtonCorner = Instance.new("UICorner")
	ButtonCorner.CornerRadius = UDim.new(0, 10)
	ButtonCorner.Parent = Button
	Button.Parent = Panel
	Panel.Parent = Parent
	return StatusLabel, Button
end

return TradeWindow
