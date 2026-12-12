-- Which of Roblox's two text drawings a client uses (docs/text.md "Text modes"): every label below reads
-- differently in the whole-pixel and the quarter-pixel mode. Runs of one letter show the pens; AutomaticSize
-- labels with a backdrop show TextBounds as their rects; a wrapped, a truncated and a TextScaled label show the
-- decisions taken on them. BuilderSans and Gotham at the sizes phones and desktops use most, SourceSans beside.
-- compare: --viewport 960x620 --time 0.2 --background 0,0,0
return function(Target)
	local Fonts = { "BuilderSans", "Gotham", "SourceSans" }
	local Sizes = { 11, 13, 14, 17, 23 }
	local Y = 4
	for _, Size in Sizes do
		for Index, Name in Fonts do
			local X = 4 + (Index - 1) * 318
			-- the pens: no kerning between equal letters
			local Run = Instance.new("TextLabel")
			Run.Name = `Run{Name}{Size}`
			Run.BackgroundTransparency = 1
			Run.TextColor3 = Color3.new(1, 1, 1)
			Run.Font = (Enum.Font :: any)[Name]
			Run.TextSize = Size
			Run.Text = string.rep("n", 14) .. string.rep("i", 10)
			Run.TextXAlignment = Enum.TextXAlignment.Left
			Run.Size = UDim2.fromOffset(312, Size + 4)
			Run.Position = UDim2.fromOffset(X, Y)
			Run.Parent = Target
			-- TextBounds as the rect of an AutomaticSize label
			local Bounds = Instance.new("TextLabel")
			Bounds.Name = `Bounds{Name}{Size}`
			Bounds.BackgroundColor3 = Color3.fromRGB(40, 70, 120)
			Bounds.BorderSizePixel = 0
			Bounds.TextColor3 = Color3.new(1, 1, 1)
			Bounds.Font = (Enum.Font :: any)[Name]
			Bounds.TextSize = Size
			Bounds.Text = "Wavy jolt quiz"
			Bounds.AutomaticSize = Enum.AutomaticSize.XY
			Bounds.Size = UDim2.fromOffset(0, 0)
			Bounds.Position = UDim2.fromOffset(X, Y + Size + 6)
			Bounds.Parent = Target
		end
		Y += 2 * Size + 14
	end
	-- wrapping, truncation and TextScaled, each in a box near where the two modes decide differently
	local Text = "Tiny little lines fill this narrow box"
	for Index, Name in Fonts do
		local X = 4 + (Index - 1) * 318
		local Wrapped = Instance.new("TextLabel")
		Wrapped.Name = `Wrapped{Name}`
		Wrapped.BackgroundColor3 = Color3.fromRGB(30, 30, 30)
		Wrapped.BorderSizePixel = 0
		Wrapped.TextColor3 = Color3.new(1, 1, 1)
		Wrapped.Font = (Enum.Font :: any)[Name]
		Wrapped.TextSize = 14
		Wrapped.Text = Text
		Wrapped.TextWrapped = true
		Wrapped.TextXAlignment = Enum.TextXAlignment.Left
		Wrapped.TextYAlignment = Enum.TextYAlignment.Top
		Wrapped.Size = UDim2.fromOffset(97, 70)
		Wrapped.Position = UDim2.fromOffset(X, Y)
		Wrapped.Parent = Target
		local Cut = Instance.new("TextLabel")
		Cut.Name = `Cut{Name}`
		Cut.BackgroundColor3 = Color3.fromRGB(30, 30, 30)
		Cut.BorderSizePixel = 0
		Cut.TextColor3 = Color3.new(1, 1, 1)
		Cut.Font = (Enum.Font :: any)[Name]
		Cut.TextSize = 13
		Cut.Text = Text
		Cut.TextTruncate = Enum.TextTruncate.AtEnd
		Cut.TextXAlignment = Enum.TextXAlignment.Left
		Cut.Size = UDim2.fromOffset(103, 18)
		Cut.Position = UDim2.fromOffset(X + 104, Y)
		Cut.Parent = Target
		local Scaled = Instance.new("TextLabel")
		Scaled.Name = `Scaled{Name}`
		Scaled.BackgroundColor3 = Color3.fromRGB(30, 30, 30)
		Scaled.BorderSizePixel = 0
		Scaled.TextColor3 = Color3.new(1, 1, 1)
		Scaled.Font = (Enum.Font :: any)[Name]
		Scaled.Text = "Scaled to fit me"
		Scaled.TextScaled = true
		Scaled.Size = UDim2.fromOffset(101, 47)
		Scaled.Position = UDim2.fromOffset(X + 214, Y)
		Scaled.Parent = Target
	end
end
