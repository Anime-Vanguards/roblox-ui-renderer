-- What a backdrop shows through (tests/sky_backdrop.rs): a card with a soft drop shadow, and a half-transparent bar over
-- the top of the screen
return function(Target)
	local Bar = Instance.new("Frame")
	Bar.Name = "Bar"
	Bar.Size = UDim2.new(1, 0, 0, 72)
	Bar.BackgroundColor3 = Color3.fromRGB(12, 16, 28)
	Bar.BackgroundTransparency = 0.5
	Bar.BorderSizePixel = 0
	Bar.Parent = Target

	local Card = Instance.new("Frame")
	Card.Name = "Card"
	Card.AnchorPoint = Vector2.new(0.5, 0.5)
	Card.Position = UDim2.fromScale(0.5, 0.58)
	Card.Size = UDim2.fromOffset(280, 160)
	Card.BackgroundColor3 = Color3.fromRGB(248, 248, 250)
	Card.BorderSizePixel = 0
	local Corner = Instance.new("UICorner")
	Corner.CornerRadius = UDim.new(0, 14)
	Corner.Parent = Card
	local Shadow = Instance.new("UIShadow")
	Shadow.Color = Color3.new(0, 0, 0)
	Shadow.Transparency = 0.35
	Shadow.BlurRadius = UDim.new(0, 28)
	Shadow.Offset = UDim2.fromOffset(0, 10)
	Shadow.Parent = Card
	Card.Parent = Target
end
