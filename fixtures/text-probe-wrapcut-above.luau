-- Plain wrapped AtEnd cut on line two of a word that line starts, without room for the ellipsis (TM5): whether the
-- glyphs the cut keeps give way to the ellipsis depends on the line above (as wide as the ellipsis or wider: they do).
-- Eight texts varying that line ("A", "Hi.", "Relax", "Relax."), the text size (16, 20) and the cut's length (a long word
-- or "somewhat"), in boxes exactly two lines tall. White on black, left / top aligned; labels named
-- R_<text>_AtEnd_<height>_<width>.
-- compare: --viewport 1560x760 --time 0.2 --background 0,0,0
return function(Target)
	local Face = Font.new("rbxasset://fonts/families/SourceSansPro.json")
	local Long = "Thisisaverylongwordthatwillnotfit at all"
	local Sets = {
		{ Text = "Relax " .. Long, Size = 20, From = 50, To = 160, Step = 5 },
		{ Text = "Relax. " .. Long, Size = 16, From = 40, To = 160, Step = 5 },
		{ Text = "A " .. Long, Size = 20, From = 20, To = 160, Step = 5 },
		{ Text = "A " .. Long, Size = 16, From = 16, To = 160, Step = 5 },
		{ Text = "A somewhat longer label text", Size = 20, From = 13, To = 80, Step = 3 },
		{ Text = "Hi. there friend", Size = 16, From = 13, To = 60, Step = 3 },
		{ Text = "Relax. somewhat longer label text", Size = 16, From = 36, To = 62, Step = 2 },
		{ Text = "Relax. " .. Long, Size = 20, From = 50, To = 98, Step = 4 },
	}
	local X, Y, RowHeight = 4, 4, 0
	for Index, Set in Sets do
		local H = Set.Size * 2
		for Width = Set.From, Set.To, Set.Step do
			if X + Width > 1556 then
				X = 4
				Y += RowHeight
				RowHeight = 0
			end
			local L = Instance.new("TextLabel")
			L.Name = `R_{Index}_AtEnd_{H}_{Width}`
			L.Position = UDim2.fromOffset(X, Y)
			L.Size = UDim2.fromOffset(Width, H)
			L.BackgroundTransparency = 1
			L.TextColor3 = Color3.new(1, 1, 1)
			L.FontFace = Face
			L.TextSize = Set.Size
			L.TextXAlignment = Enum.TextXAlignment.Left
			L.TextYAlignment = Enum.TextYAlignment.Top
			L.Text = Set.Text
			L.TextWrapped = true
			L.TextTruncate = Enum.TextTruncate.AtEnd
			L.Parent = Target
			X += Width + 6
			RowHeight = math.max(RowHeight, H + Set.Size + 8)
		end
		X = 4
		Y += RowHeight
		RowHeight = 0
	end
end
