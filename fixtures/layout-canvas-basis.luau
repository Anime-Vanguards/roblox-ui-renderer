-- ScrollingFrame canvas children in float32 (LA5b): the same canvases (CanvasSize scale against a 200 x 100 holder)
-- with the frame at different fractional positions and scrolled or not, so a child size that follows the frame's
-- position or the scroll shows up. Each cell holds a frame H (200 x 100) with the ScrollingFrame S and four children:
-- C1 as layout-f32-lists2's (anchored, scale + offset), C2 Size (1, 0, 1, 0), C3 C1's size at the canvas origin, C4 a
-- quarter of the canvas at its middle; a hidden label T reads AbsoluteCanvasSize, AbsoluteWindowSize and CanvasPosition.
--   node cli/r-interface.mjs compare --fixture fixtures/layout-canvas-basis.luau --viewport 2160x1270 --time 0.2 --background 20,20,26
return function(Target)
	local Count = 0
	local Reads = {}
	local function Cell(Name)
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
	local Places = { 0, 0.013, 0.0611, 0.2531 }
	for J = 0, 7 do
		for P, Place in Places do
			for _, Scrolled in { false, true } do
				local H, T = Cell(`c{J}_{P}{if Scrolled then "s" else "n"}`)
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
					S.CanvasPosition = Vector2.new(13.37, 21.71)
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
