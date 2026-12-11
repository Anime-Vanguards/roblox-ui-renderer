-- ScrollingFrame canvas children in float32 (LA5b), part 2: the canvases of layout-canvas-basis under UIScale 1 / 0.885
-- / 1.3 on the holder, unscrolled and scrolled by two CanvasPositions, so the canvas basis's local units and the
-- scroll's part in it show up. Each cell holds a frame H (200 x 100) with the ScrollingFrame S and five children: C1 as
-- layout-f32-lists2's (anchored, scale + offset), C2 Size (1, 0, 1, 0), C3 C1's size at the canvas origin, C4 a quarter
-- of the canvas at its middle, C5 10 x 6 at (5, 3); a hidden label T reads AbsoluteCanvasSize, AbsoluteWindowSize and
-- CanvasPosition.
--   node cli/r-interface.mjs compare --fixture fixtures/layout-canvas-basis2.luau --viewport 2160x1270 --time 0.2 --background 20,20,26
return function(Target)
	local Count = 0
	local Reads = {}
	local function Cell(Name, Scale)
		local Cell = Instance.new("Frame")
		Cell.Name = Name
		Cell.Position = UDim2.fromOffset((Count % 8) * 270, (Count // 8) * 140)
		Cell.Size = UDim2.fromOffset(266, 136)
		Cell.BackgroundColor3 = Color3.fromRGB(30, 30, 38)
		Cell.BorderSizePixel = 0
		Cell.Parent = Target
		Count += 1
		local H = Instance.new("Frame")
		H.Name = "H"
		H.Position = UDim2.fromOffset(2, 2)
		H.Size = UDim2.fromOffset(200, 100)
		H.BackgroundTransparency = 1
		H.Parent = Cell
		if Scale ~= 1 then
			local UIScale = Instance.new("UIScale")
			UIScale.Scale = Scale
			UIScale.Parent = H
		end
		local T = Instance.new("TextLabel")
		T.Name = "T"
		T.Position = UDim2.fromOffset(2, 120)
		T.Size = UDim2.fromOffset(260, 14)
		T.BackgroundTransparency = 1
		T.TextTransparency = 1
		T.Text = ""
		T.Parent = Cell
		return H, T
	end
	local Scrolls = { n = false, s = Vector2.new(13.37, 21.71), t = Vector2.new(4.9, 7.3) }
	for Index, Scale in { 1, 0.885, 1.3 } do
		for _, Mode in { "n", "s", "t" } do
			for J = 0, 7 do
				local Place = 0.013
				local Scrolled = Scrolls[Mode]
				local H, T = Cell(`u{Index}{Mode}_{J}`, Scale)
				local S = Instance.new("ScrollingFrame")
				S.Name = "S"
				S.Position = UDim2.new(Place, 1, 0.1 + 0.011 * J, 0)
				S.Size = UDim2.new(0.37 + 0.021 * J, 3, 0.3 + 0.017 * J, 1)
				S.CanvasSize = UDim2.new(1.7 + 0.031 * J, 11, 2.3 + 0.023 * J, 7)
				S.ScrollBarThickness = 7
				S.BackgroundColor3 = Color3.fromRGB(60, 60, 80)
				S.BorderSizePixel = 0
				S.Parent = H
				if Scrolled then
					S.CanvasPosition = Scrolled
				end
				local function Child(Name, Position, Size, Anchor, Color)
					local Child = Instance.new("Frame")
					Child.Name = Name
					Child.Position = Position
					Child.Size = Size
					Child.AnchorPoint = Anchor
					Child.BackgroundColor3 = Color
					Child.BorderSizePixel = 0
					Child.Parent = S
				end
				Child("C1", UDim2.new(0.21, 1, 0.17, 3), UDim2.new(0.19, 1, 0.13, 0), Vector2.new(0.3, 0.2), Color3.fromRGB(200, 70, 50))
				Child("C2", UDim2.new(), UDim2.fromScale(1, 1), Vector2.zero, Color3.fromRGB(40, 40, 50))
				Child("C3", UDim2.new(), UDim2.new(0.19, 1, 0.13, 0), Vector2.zero, Color3.fromRGB(200, 130, 50))
				Child("C4", UDim2.fromScale(0.5, 0.5), UDim2.fromScale(0.25, 0.25), Vector2.zero, Color3.fromRGB(80, 160, 90))
				Child("C5", UDim2.fromOffset(5, 3), UDim2.fromOffset(10, 6), Vector2.zero, Color3.fromRGB(90, 90, 200))
				table.insert(Reads, function()
					local Canvas, Window, Position = S.AbsoluteCanvasSize, S.AbsoluteWindowSize, S.CanvasPosition
					T.Text = string.format("%.9g %.9g %.9g %.9g %.9g %.9g", Canvas.X, Canvas.Y, Window.X, Window.Y, Position.X, Position.Y)
				end)
			end
		end
	end
	task.wait()
	for _, Read in Reads do
		Read()
	end
end
