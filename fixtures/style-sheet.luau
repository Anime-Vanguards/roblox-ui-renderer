-- UI styling as a client resolves and draws it (StyleSheet, StyleLink, StyleRule; the engine's style pass, r-interface's styled reads):
-- a class rule (TextButton), a tag rule (.Primary), :Hover and :Press state rules, tokens on the sheet ($Accent, $Radius),
-- ::UICorner, ::UIStroke, ::UIPadding and ::UIListLayout pseudo-instances, and AutoButtonColor tinting a :Hover colour (the
-- last button). The actions hover the first button, then press the second and hold it. Styles reach GUI under the
-- PlayerGui, Workspace, StarterGui, Lighting and CoreGui: a play run's story target is in the PlayerGui, an edit run's in
-- CoreGui, and both draw the card styled (a 0.747 client at identity 8 and Studio 0.749's edit session style CoreGui:
-- the engine's style_edit_places parity probe).
--   node cli/r-interface.mjs render --fixture fixtures/style-sheet.luau --mode play --viewport 1200x900 --time 1
--     --actions fixtures/style-sheet.actions.json
return function(Target)
	local Sheet = Instance.new("StyleSheet")
	Sheet:SetAttribute("Accent", Color3.fromRGB(64, 156, 255))
	Sheet:SetAttribute("Radius", UDim.new(0, 12))
	Sheet.Parent = Target
	local Link = Instance.new("StyleLink")
	Link.StyleSheet = Sheet
	Link.Parent = Target
	local function Rule(Selector, Properties)
		local R = Instance.new("StyleRule")
		R.Selector = Selector
		R:SetProperties(Properties)
		R.Parent = Sheet
		return R
	end
	-- (no specificity: of the rules a property matches, the last one in the list wins)
	Rule("#Card", { BackgroundColor3 = Color3.fromRGB(30, 32, 42), BorderSizePixel = 0 })
	Rule("#Card::UICorner", { CornerRadius = UDim.new(0, 20) })
	Rule("#Card::UIStroke", { Color = "$Accent", Thickness = 1, Transparency = 0.5 })
	Rule("#Card::UIPadding", { PaddingTop = UDim.new(0, 20), PaddingBottom = UDim.new(0, 20), PaddingLeft = UDim.new(0, 24), PaddingRight = UDim.new(0, 24) })
	Rule("#Card::UIListLayout", { Padding = UDim.new(0, 14), HorizontalAlignment = Enum.HorizontalAlignment.Center, SortOrder = Enum.SortOrder.LayoutOrder })
	Rule("TextLabel", { BackgroundTransparency = 1, TextColor3 = Color3.fromRGB(235, 238, 245), TextSize = 26, Size = UDim2.new(1, 0, 0, 34) })
	Rule("TextButton", {
		BackgroundColor3 = Color3.fromRGB(52, 56, 72),
		TextColor3 = Color3.fromRGB(225, 228, 238),
		TextSize = 22,
		BorderSizePixel = 0,
		AutoButtonColor = false,
		Size = UDim2.new(1, 0, 0, 52),
	})
	Rule("TextButton::UICorner", { CornerRadius = "$Radius" })
	Rule(".Primary", { BackgroundColor3 = "$Accent", TextColor3 = Color3.fromRGB(255, 255, 255) })
	Rule(".Primary::UIStroke", { Color = Color3.fromRGB(255, 255, 255), Thickness = 2, Transparency = 0.35, ApplyStrokeMode = Enum.ApplyStrokeMode.Border })
	Rule("TextButton:Hover", { BackgroundColor3 = Color3.fromRGB(78, 84, 106) })
	Rule(".Primary:Hover", { BackgroundColor3 = Color3.fromRGB(120, 186, 255) })
	Rule("TextButton:Press", { BackgroundColor3 = Color3.fromRGB(36, 38, 50) })
	Rule(".Primary:Press", { BackgroundColor3 = Color3.fromRGB(36, 112, 220) })
	Rule(".Primary:Press::UIStroke", { Thickness = 4, Transparency = 0 })
	Rule("#Tinted", { AutoButtonColor = true })

	local Card = Instance.new("Frame")
	Card.Name = "Card"
	Card.AnchorPoint = Vector2.new(0.5, 0.5)
	Card.Position = UDim2.fromScale(0.5, 0.5)
	Card.Size = UDim2.fromOffset(360, 272)
	Card.Parent = Target
	local function Add(Class, Name, Order, Text, Tag)
		local O = Instance.new(Class)
		O.Name = Name
		O.LayoutOrder = Order
		O.Text = Text
		if Tag then
			O:AddTag(Tag)
		end
		O.Parent = Card
		return O
	end
	Add("TextLabel", "Title", 1, "Styled")
	Add("TextButton", "Play", 2, "Play", "Primary")
	Add("TextButton", "Settings", 3, "Settings")
	Add("TextButton", "Tinted", 4, "Tinted")
end
