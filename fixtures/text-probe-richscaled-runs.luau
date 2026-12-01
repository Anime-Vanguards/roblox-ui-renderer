-- Rich TextScaled with <font size> runs: a client scales every run with the size it picks and searches on the largest
-- run's size when it is larger than the label's ("Hello<font size="40">  </font>|" fills its box with a line 82 tall,
-- the spaces 82 and "Hello" 49), clamps the runs to a UITextSizeConstraint, and keeps the spaces of a wrapped line's end
-- in its own way (wrap40, open). SourceSansPro, TextSize 24 unless named; the right column is the same text unscaled.
-- compare: --viewport 1200x900 --time 0.2 --background 0,0,0
return function(Target)
	local Face = Font.new("rbxasset://fonts/families/SourceSansPro.json")
	local Cells = {
		{ "space40", "Hello<font size=\"40\">  </font>|" },
		{ "space40wide", "Hello<font size=\"40\">  </font>|", { W = 380, H = 60 } },
		{ "space40narrow", "Hello<font size=\"40\">  </font>|", { W = 150 } },
		{ "glyph40", "Hello<font size=\"40\">AB</font>|" },
		{ "glyph12", "Hello<font size=\"12\">AB</font>|" },
		{ "whole40", "<font size=\"40\">Hello</font>" },
		{ "space40ts12", "Hello<font size=\"40\">  </font>|", { Size = 12 } },
		{ "space40ts48", "Hello<font size=\"40\">  </font>|", { Size = 48 } },
		{ "space80", "Hello<font size=\"80\">  </font>|" },
		{ "tab40", "Hello<font size=\"40\">\t</font>|" },
		{ "space10", "Hello<font size=\"10\">  </font>|" },
		{ "x40", "Hi<font size=\"40\">x</font>" },
		{ "wrap40", "Hello there<font size=\"40\">  </font>world", { W = 150, Wrapped = true } },
		{ "uiscale", "Hello<font size=\"40\">  </font>|", { UIScale = 0.885 } },
		{ "cap30", "Hello<font size=\"40\">  </font>|", { Max = 30 } },
		{ "plain", "Hello  |", { Rich = false } },
		{ "cd40narrow", "Ab<font size=\"40\">cd</font>", { W = 120, H = 40 } },
		{ "cd40low", "Ab<font size=\"40\">cd</font>", { W = 380, H = 40 } },
		{ "first40", "<font size=\"40\">Ab</font>cd" },
		{ "two", "Ab<font size=\"30\">cd</font><font size=\"50\">ef</font>" },
	}
	for Index, Cell in Cells do
		local Options = Cell[3] or {}
		for Scaled = 1, 2 do
			local Holder = Instance.new("Frame")
			Holder.Name = string.format("%s_%s", Cell[1], Scaled == 1 and "scaled" or "ref")
			Holder.BackgroundTransparency = 1
			local Column = (Index - 1) % 2 * 2 + (Scaled - 1)
			local Row = (Index - 1) // 2
			Holder.Position = UDim2.fromOffset(4 + Column * 298, 4 + Row * 88)
			Holder.Size = UDim2.fromOffset(294, 86)
			Holder.Parent = Target
			if Options.UIScale then
				local Scaler = Instance.new("UIScale")
				Scaler.Scale = Options.UIScale
				Scaler.Parent = Holder
			end
			local Label = Instance.new("TextLabel")
			Label.Name = "L"
			Label.BackgroundTransparency = 1
			Label.FontFace = Face
			Label.TextSize = Options.Size or 24
			Label.RichText = Options.Rich ~= false
			Label.Text = Cell[2]
			Label.TextColor3 = Color3.new(1, 1, 1)
			Label.TextXAlignment = Enum.TextXAlignment.Left
			Label.TextYAlignment = Enum.TextYAlignment.Top
			Label.TextWrapped = Options.Wrapped == true or Scaled == 1
			Label.TextScaled = Scaled == 1
			-- boxes at 0.75 of the named size so that a cell fits its 294 x 86 slot
			Label.Size = UDim2.fromOffset((Options.W or 260) * 0.75, (Options.H or 110) * 0.75)
			Label.Position = UDim2.fromOffset(2, 2)
			if Options.Max then
				local Constraint = Instance.new("UITextSizeConstraint")
				Constraint.MaxTextSize = Options.Max
				Constraint.Parent = Label
			end
			local Stroke = Instance.new("UIStroke")
			Stroke.ApplyStrokeMode = Enum.ApplyStrokeMode.Border
			Stroke.Color = Color3.fromRGB(70, 70, 70)
			Stroke.Thickness = 1
			Stroke.Parent = Label
			Label.Parent = Holder
		end
	end
end
