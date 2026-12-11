-- ScrollingFrame canvases under a UIScale, held out from layout-canvas-basis2 (UIScale 0.6 / 0.77 / 1 / 1.17 / 1.3 /
-- 1.45, scroll bars 5 / 7 / 12 px, five scrolls, other canvas offsets) for the canvas basis, the canvas children's float32
-- positions and AbsoluteWindowSize, which reads where the scroll bar starts. Column w holds one frame shape (UIScale 1.3,
-- lists2's s3_0) with its cell moved by small fractions of a px. Each cell holds a frame H (200 x 100) with the
-- ScrollingFrame S and five children: C1 anchored, scale + offset, C2 Size (1, 0, 1, 0), C3 C1's size at the canvas origin,
-- C4 a quarter of the canvas at its middle, C5 10 x 6 at (5, 3); a hidden label T reads AbsoluteCanvasSize,
-- AbsoluteWindowSize and CanvasPosition.
--   node cli/r-interface.mjs compare --fixture fixtures/layout-canvas-window.luau --viewport 1600x1000 --time 0.2 --background 20,20,26
return function(Target)
	local Reads = {}
	local function Cell(Name, X, Y, Scale)
		local Cell = Instance.new("Frame")
		Cell.Name = Name
		Cell.Position = UDim2.fromOffset(X, Y)
		Cell.Size = UDim2.fromOffset(262, 136)
		Cell.BackgroundColor3 = Color3.fromRGB(30, 30, 38)
		Cell.BorderSizePixel = 0
		Cell.Parent = Target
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
		T.Size = UDim2.fromOffset(256, 14)
		T.BackgroundTransparency = 1
		T.TextTransparency = 1
		T.Text = ""
		T.Parent = Cell
		return H, T
	end
	local function Frame(H, T, J, Place, Thickness, Canvas, Scroll)
		local S = Instance.new("ScrollingFrame")
		S.Name = "S"
		S.Position = UDim2.new(Place, 1, 0.1 + 0.011 * J, 0)
		S.Size = UDim2.new(0.37 + 0.021 * J, 3, 0.3 + 0.017 * J, 1)
		S.CanvasSize = UDim2.new(1.7 + 0.031 * J, Canvas.X, 2.3 + 0.023 * J, Canvas.Y)
		S.ScrollBarThickness = Thickness
		S.BackgroundColor3 = Color3.fromRGB(60, 60, 80)
		S.BorderSizePixel = 0
		S.Parent = H
		if Scroll then
			S.CanvasPosition = Scroll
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
			local CanvasSize, Window, Position = S.AbsoluteCanvasSize, S.AbsoluteWindowSize, S.CanvasPosition
			T.Text = string.format("%.9g %.9g %.9g %.9g %.9g %.9g", CanvasSize.X, CanvasSize.Y, Window.X, Window.Y, Position.X, Position.Y)
		end)
	end
	-- column w: one frame shape, its cell moved by fractions of a px
	for Row, Shift in { 0, 0.25, 0.5, 1, 2, 4, 8 } do
		local H, T = Cell(`w{Row - 1}`, Shift, (Row - 1) * 142, 1.3)
		Frame(H, T, 0, 0.05, 7, Vector2.new(11, 7), Vector2.new(13.37, 21.71))
	end
	-- columns 1-5: held-out scales, bars, canvases and scrolls
	local Scales = { 1.3, 0.885, 1.17, 0.77, 1, 1.45, 0.6 }
	local Thicknesses = { 7, 12, 5 }
	local Scrolls = { Vector2.new(13.37, 21.71), Vector2.new(4.9, 7.3), false, Vector2.new(0.7, 2.2), Vector2.new(31.1, 9.45) }
	for K = 0, 34 do
		local Column, Row = 1 + K % 5, K // 5
		local H, T = Cell(`g{K}`, Column * 266, Row * 142, Scales[1 + K % 7])
		Frame(H, T, K % 8, 0.013 + 0.007 * (K % 6), Thicknesses[1 + K % 3], Vector2.new(11 + K % 4, 7 + K % 3), Scrolls[1 + K % 5])
	end
	task.wait()
	for _, Read in Reads do
		Read()
	end
end
