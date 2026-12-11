-- World GUIs drawn as ScreenGuis (docs/render.md "World GUIs"): this fixture's ScreenGui holds a BillboardGui's content
-- (RInterfaceWorldGui = "BillboardGui"), and a ScreenGui inside it a SurfaceGui's (a root of its own). Measured in a 0.747
-- client at device scales 1 and 1.5 beside the same labels in a ScreenGui (r-interface R11b): a billboard's TextScaled text is its
-- layout at TextSize 100 scaled to 0.99 of the largest fit, wrapped as it scales, a UITextSizeConstraint ignored, its
-- TextBounds fractional ("Larry" 37.8675 x 16.83, "Constrained" 79.2 x 19.36, three wrapped lines of 16.5, "Cap" 135 x
-- 100); a SurfaceGui's keeps a ScreenGui's whole sizes. A Path2D in either is its Thickness + 1 strip, solid at 4
-- samples a pixel. Each label prints its TextBounds and TextFits.
-- r-interface render --fixture fixtures/world-guis.luau --viewport 720x500 --scale 1
return function(Target)
	local Screen = Target:FindFirstAncestorOfClass("ScreenGui")
	Screen:SetAttribute("RInterfaceWorldGui", "BillboardGui")
	local Source, Bold, Fredoka = Font.fromEnum(Enum.Font.SourceSans), Font.fromEnum(Enum.Font.SourceSansBold), Font.fromEnum(Enum.Font.FredokaOne)
	local Back = Instance.new("Frame")
	Back.Name = "Back"
	Back.BorderSizePixel = 0
	Back.BackgroundColor3 = Color3.new(0, 0, 0)
	Back.Size = UDim2.fromOffset(700, 480)
	Back.Parent = Target
	local Labels = {}
	local function Label(Parent: Instance, Name: string, X: number, Y: number, W: number, H: number, Face: Font, Text: string): TextLabel
		local Item = Instance.new("TextLabel")
		Item.Name = Name
		Item.BackgroundTransparency = 1
		Item.Position = UDim2.fromOffset(X, Y)
		Item.Size = UDim2.fromOffset(W, H)
		Item.FontFace = Face
		Item.TextSize = 14
		Item.TextColor3 = Color3.new(1, 1, 1)
		Item.TextXAlignment = Enum.TextXAlignment.Left
		Item.TextYAlignment = Enum.TextYAlignment.Top
		Item.Text = Text
		Item.TextWrapped = true
		Item.TextScaled = true
		Item.Parent = Parent
		table.insert(Labels, Item)
		return Item
	end
	-- the lobby's team tag: centred rich text
	local Larry = Label(Back, "Larry", 4, 4, 60, 17, Fredoka, "Larry")
	Larry.RichText = true
	Larry.TextXAlignment = Enum.TextXAlignment.Center
	Larry.TextYAlignment = Enum.TextYAlignment.Center
	Label(Back, "Scaled", 70, 4, 72, 16, Bold, "Scaled Text")
	Label(Back, "Wrap", 4, 26, 60, 50, Source, "The quick brown fox jumps")
	Label(Back, "Wrap4", 70, 26, 120, 30, Source, "The quick brown fox jumps")
	Label(Back, "LineHeight", 196, 26, 60, 50, Source, "The quick brown fox jumps").LineHeight = 1.5
	local Limited = Label(Back, "Limited", 4, 80, 80, 22, Source, "Constrained")
	local Limit = Instance.new("UITextSizeConstraint")
	Limit.MaxTextSize = 12
	Limit.Parent = Limited
	Label(Back, "Narrow", 90, 80, 37, 100, Font.fromEnum(Enum.Font.Arial), "fox 0.5%")
	local Bottom = Label(Back, "Bottom", 130, 80, 60, 20, Source, "Bottom")
	Bottom.TextXAlignment = Enum.TextXAlignment.Right
	Bottom.TextYAlignment = Enum.TextYAlignment.Bottom
	Label(Back, "Space", 196, 80, 70, 20, Source, "two  words ")
	Label(Back, "Rich", 270, 80, 90, 18, Source, "<b>Bold</b> plain").RichText = true
	Label(Back, "Cap", 4, 184, 196, 116, Bold, "Cap")
	Label(Back, "Fixed", 210, 184, 100, 20, Source, "Fixed size").TextScaled = false
	-- Path2Ds of Thickness 1, 2 and 4 across, one down and a curve
	local function Path(Parent: Instance, Name: string, Thickness: number, Points: { { number } })
		local Item = Instance.new("Path2D")
		Item.Name = Name
		Item.Color3 = Color3.new(1, 1, 1)
		Item.Thickness = Thickness
		local List = {}
		for Index, Entry in Points do
			List[Index] = Path2DControlPoint.new(UDim2.fromOffset(Entry[1], Entry[2]), UDim2.fromOffset(Entry[3] or 0, Entry[4] or 0), UDim2.fromOffset(Entry[5] or 0, Entry[6] or 0))
		end
		Item:SetControlPoints(List)
		Item.Parent = Parent
	end
	local Paths = Instance.new("Frame")
	Paths.Name = "Paths"
	Paths.BackgroundTransparency = 1
	Paths.Position = UDim2.fromOffset(320, 184)
	Paths.Size = UDim2.fromOffset(200, 120)
	Paths.Parent = Back
	Path(Paths, "Across1", 1, { { 10, 10 }, { 90, 10 } })
	Path(Paths, "Across2", 2, { { 10, 25.5 }, { 90, 25.5 } })
	Path(Paths, "Across4", 4, { { 10, 40.25 }, { 90, 40.25 } })
	Path(Paths, "Down2", 2, { { 100, 10 }, { 100, 70 } })
	Path(Paths, "Arc", 2, { { 110, 10, 0, 0, 40, 0 }, { 180, 70, 0, -35, 0, 0 } })
	-- a SurfaceGui's content: TextScaled keeps a ScreenGui's whole sizes, a Path2D is drawn solid as in a billboard
	local Surface = Instance.new("ScreenGui")
	Surface.Name = "SurfaceContent"
	Surface:SetAttribute("RInterfaceWorldGui", "SurfaceGui")
	Surface.Parent = Back
	local SurfaceBack = Instance.new("Frame")
	SurfaceBack.Name = "Back"
	SurfaceBack.BorderSizePixel = 0
	SurfaceBack.BackgroundColor3 = Color3.new(0.1, 0.1, 0.1)
	SurfaceBack.Position = UDim2.fromOffset(4, 320)
	SurfaceBack.Size = UDim2.fromOffset(300, 120)
	SurfaceBack.Parent = Surface
	Label(SurfaceBack, "SurfaceLarry", 4, 4, 60, 17, Fredoka, "Larry")
	Label(SurfaceBack, "SurfaceWrap", 70, 4, 60, 50, Source, "The quick brown fox jumps")
	Path(SurfaceBack, "SurfaceAcross2", 2, { { 140, 20.5 }, { 280, 20.5 } })
	task.defer(function()
		for _, Item in Labels do
			print(string.format("%s %.4f x %.4f fits %s", Item.Name, Item.TextBounds.X, Item.TextBounds.Y, tostring(Item.TextFits)))
		end
	end)
end
