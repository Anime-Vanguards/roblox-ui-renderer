-- Wrapped rich TextTruncate in boxes one line tall (16 px at SourceSans 16): five texts, AtEnd and SplitWord, box widths
-- 10 .. 160 local px (step 3), 22 px free below each box. A client cuts the last visible line as truncate_wrapped_rich in
-- text/layout.rs reads (AtEnd: the line and the ellipsis, or the line as it is; SplitWord: the line and the rest of its
-- paragraph cut by characters) and reports the TextBounds of rich_cut_width there.
-- r-interface compare --fixture fixtures/text-probe-richwrap-trunc.luau --viewport 1560x1528 --time 0.2 --background 0,0,0
return function(Target)
	local Face = Font.new("rbxasset://fonts/families/SourceSansPro.json")
	local Texts = { "A somewhat longer label text", "Guild Halls of the Northern Reach", "aaaa bbbb cccc", "Supercalifragilistic", "Hi there friend" }
	local Row = 0
	for T, Text in Texts do
		for _, Mode in { "AtEnd", "SplitWord" } do
			local X = 4
			for Width = 10, 160, 3 do
				if X + Width > 1556 then
					Row += 1
					X = 4
				end
				local L = Instance.new("TextLabel")
				L.Name = `R_{T}_{Mode}_{Width}`
				L.Position = UDim2.fromOffset(X, 4 + Row * 38)
				L.Size = UDim2.fromOffset(Width, 16)
				L.BackgroundTransparency = 1
				L.TextColor3 = Color3.new(1, 1, 1)
				L.FontFace = Face
				L.TextSize = 16
				L.TextXAlignment = Enum.TextXAlignment.Left
				L.TextYAlignment = Enum.TextYAlignment.Top
				L.Text = Text
				L.TextWrapped = true
				L.RichText = true
				L.TextTruncate = Enum.TextTruncate[Mode]
				L.Parent = Target
				X += Width + 6
			end
			Row += 1
		end
	end
end
