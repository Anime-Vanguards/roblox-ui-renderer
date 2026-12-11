-- The first TextBounds read after a write that lays a label's text out again (TB-FIRST-READ): every pair (p -> n) of 18 texts
-- in four faces, Text = p and read twice, Text = n and read twice; a pair whose first read differs from its second prints
-- both reads and the earlier one (first/second/previous). Unwrapped, wrapped and rich labels; the earlier text laid out by
-- a frame or never laid out; three writes in a row; TextSize, FontFace and Size writes; UIScale 0.885 and 1.3; TextButton,
-- TextBox and TextScaled; a narrow wrapped label with newlines; tabs and no-break spaces. A 0.747 client's lines at device
-- scales 1, 1.5 and 2: data/studio/text-first-read.json (layout/tests.rs text_bounds_first_read_matches_a_client).
--   node cli/r-interface.mjs render --fixture fixtures/text-probe-first-read.luau --mode play --time 3 --viewport 1200x900
return function(Target)
	task.spawn(function()
		do
			local TextService = game:GetService("TextService")

			local Strings = { "", " ", "  ", "a", "a ", "a  ", " a", "ab", "Hello", "Hello ", "Hello  ", "x", "o", "o  ", "W", "WW", "i", "1 2" }
			local Faces = {
				{ "SourceSansPro", "Regular", 20 },
				{ "GothamSSm", "Medium", 16 },
				{ "LegacyArial", "Regular", 14 },
				{ "FredokaOne", "Regular", 24 },
			}
			local Gui = Instance.new("Frame")
			Gui.Name = "Probe"
			Gui.Size = UDim2.fromScale(1, 1)
			Gui.BackgroundTransparency = 1
			Gui.Parent = Target
			local function face(Spec)
				return Font.new(`rbxasset://fonts/families/{Spec[1]}.json`, Enum.FontWeight[Spec[2]])
			end
			for _, Spec in Faces do
				local Params = Instance.new("GetTextBoundsParams")
				Params.Text = "Warm up a b"
				Params.Font = face(Spec)
				Params.Size = Spec[3]
				pcall(TextService.GetTextBoundsAsync, TextService, Params)
			end
			task.wait(0.5)

			local function fmt(V)
				return string.format("%.9g,%.9g", V.X, V.Y)
			end
			local Kinds = {
				plain = function(L)
					L.Size = UDim2.fromOffset(4000, 400)
				end,
				wrap = function(L)
					L.Size = UDim2.fromOffset(300, 400)
					L.TextWrapped = true
				end,
				autox = function(L)
					L.Size = UDim2.fromOffset(0, 30)
					L.AutomaticSize = Enum.AutomaticSize.X
				end,
				rich = function(L)
					L.Size = UDim2.fromOffset(4000, 400)
					L.RichText = true
				end,
			}
			local function label(Kind, Spec)
				local L = Instance.new("TextLabel")
				L.TextXAlignment = Enum.TextXAlignment.Left
				L.FontFace = face(Spec)
				L.TextSize = Spec[3]
				Kinds[Kind](L)
				L.Text = ""
				L.Parent = Gui
				return L
			end

			local function emitLine(Text)
				print("first-read " .. Text)
			end

			-- 1. every pair, the previous text settled by reads
			for _, Kind in { "plain", "wrap", "rich" } do
				for _, Spec in Faces do
					local L = label(Kind, Spec)
					local Settled = {}
					for I, S in Strings do
						L.Text = S
						local _ = L.TextBounds
						Settled[I] = fmt(L.TextBounds)
					end
					local Stale = {}
					for I, P in Strings do
						for J, N in Strings do
							if I ~= J then
								L.Text = P
								local _ = L.TextBounds
								local Bp = L.TextBounds
								L.Text = N
								local B1 = L.TextBounds
								local B2 = L.TextBounds
								if B1 ~= B2 then
									table.insert(Stale, `{I}>{J}:{fmt(B1)}/{fmt(B2)}/{fmt(Bp)}`)
								end
							end
						end
					end
					emitLine(`pairs {Kind} {Spec[1]}-{Spec[2]}-{Spec[3]} settled={table.concat(Settled, ";")} stale={table.concat(Stale, " ")}`)
					L:Destroy()
				end
			end

			-- 2. the previous text laid out by a frame (no read): one label per pair, written, a frame, then the new text read twice
			for _, Spec in Faces do
				local Labels = {}
				for I, P in Strings do
					for J, _ in Strings do
						if I ~= J then
							local L = label("plain", Spec)
							L.Text = P
							table.insert(Labels, { L, I, J })
						end
					end
				end
				-- (two render steps: the client's job took two task.wait()s, a render step each in a playing client; edit mode
				-- runs four Heartbeats a render step)
				game:GetService("RunService").RenderStepped:Wait()
				game:GetService("RunService").RenderStepped:Wait()
				local Stale = {}
				for _, Entry in Labels do
					local L, I, J = Entry[1], Entry[2], Entry[3]
					L.Text = Strings[J]
					local B1 = L.TextBounds
					local B2 = L.TextBounds
					if B1 ~= B2 then
						table.insert(Stale, `{I}>{J}:{fmt(B1)}/{fmt(B2)}`)
					end
				end
				emitLine(`framed plain {Spec[1]}-{Spec[2]}-{Spec[3]} stale={table.concat(Stale, " ")}`)
				for _, Entry in Labels do
					Entry[1]:Destroy()
				end
			end

			-- 3. the previous text never laid out: created with it, parented, no frame, no read
			for _, Spec in Faces do
				local Stale = {}
				for I, P in Strings do
					for J, N in Strings do
						if I ~= J then
							local L = label("plain", Spec)
							L.Text = P
							L.Text = N
							local B1 = L.TextBounds
							local B2 = L.TextBounds
							if B1 ~= B2 then
								table.insert(Stale, `{I}>{J}:{fmt(B1)}/{fmt(B2)}`)
							end
							L:Destroy()
						end
					end
				end
				emitLine(`unread plain {Spec[1]}-{Spec[2]}-{Spec[3]} stale={table.concat(Stale, " ")}`)
			end

			-- 4. chains: p read, m written unread, n written, read twice (which bounds does the first read give?)
			for _, Spec in Faces do
				local L = label("plain", Spec)
				local Rows = {}
				for _, Chain in { { 9, 10, 11 }, { 9, 11, 10 }, { 11, 9, 10 }, { 4, 6, 5 }, { 6, 4, 5 }, { 3, 1, 2 }, { 1, 3, 2 }, { 12, 13, 14 }, { 13, 12, 14 } } do
					L.Text = Strings[Chain[1]]
					local _ = L.TextBounds
					local Bp = L.TextBounds
					L.Text = Strings[Chain[2]]
					L.Text = Strings[Chain[3]]
					local B1 = L.TextBounds
					local B2 = L.TextBounds
					table.insert(Rows, `{Chain[1]}>{Chain[2]}>{Chain[3]}:{fmt(B1)}/{fmt(B2)}/{fmt(Bp)}`)
				end
				emitLine(`chains plain {Spec[1]}-{Spec[2]}-{Spec[3]} {table.concat(Rows, " ")}`)
				L:Destroy()
			end

			-- 5. other writes: TextSize, FontFace and Size (wrapped) changes on a settled label, Text kept
			for _, Spec in Faces do
				local Rows = {}
				for I, S in Strings do
					local L = label("wrap", Spec)
					L.Text = S
					local _ = L.TextBounds
					local Bp = L.TextBounds
					L.TextSize = Spec[3] + 1
					local B1 = L.TextBounds
					local B2 = L.TextBounds
					local _ = L.TextBounds
					L.FontFace = face(Faces[1] == Spec and Faces[2] or Faces[1])
					local C1 = L.TextBounds
					local C2 = L.TextBounds
					L.Size = UDim2.fromOffset(17, 400)
					local D1 = L.TextBounds
					local D2 = L.TextBounds
					table.insert(Rows, `{I}:{fmt(Bp)}/{fmt(B1)}/{fmt(B2)}/{fmt(C1)}/{fmt(C2)}/{fmt(D1)}/{fmt(D2)}`)
					L:Destroy()
				end
				emitLine(`writes wrap {Spec[1]}-{Spec[2]}-{Spec[3]} {table.concat(Rows, " ")}`)
			end

			Gui:Destroy()
		end
		do
			local TextService = game:GetService("TextService")

			local Strings = { "", " ", "  ", "a", "a ", "a  ", " a", "ab", "Hello", "Hello ", "Hello  ", "x", "o", "o  ", "W", "WW", "i", "1 2" }
			local Faces = { { "SourceSansPro", "Regular", 20 }, { "GothamSSm", "Medium", 16 } }
			local Gui = Instance.new("Frame")
			Gui.Name = "Probe"
			Gui.Size = UDim2.fromScale(1, 1)
			Gui.BackgroundTransparency = 1
			Gui.Parent = Target
			local function face(Spec)
				return Font.new(`rbxasset://fonts/families/{Spec[1]}.json`, Enum.FontWeight[Spec[2]])
			end
			for _, Spec in Faces do
				local Params = Instance.new("GetTextBoundsParams")
				Params.Text = "Warm up a b"
				Params.Font = face(Spec)
				Params.Size = Spec[3]
				pcall(TextService.GetTextBoundsAsync, TextService, Params)
			end
			task.wait(0.5)
			local function fmt(V)
				return string.format("%.9g,%.9g", V.X, V.Y)
			end
			local function emitLine(Text)
				print("first-read " .. Text)
			end
			local function holder(Scale)
				local H = Instance.new("Frame")
				H.Size = UDim2.fromOffset(4000, 400)
				H.BackgroundTransparency = 1
				H.Parent = Gui
				if Scale ~= 1 then
					local U = Instance.new("UIScale")
					U.Scale = Scale
					U.Parent = H
				end
				return H
			end
			local function make(Class, Spec, Parent, Size)
				local L = Instance.new(Class)
				L.TextXAlignment = Enum.TextXAlignment.Left
				L.FontFace = face(Spec)
				L.TextSize = Spec[3]
				L.Size = Size or UDim2.fromOffset(4000, 400)
				L.Text = ""
				if Class == "TextBox" then
					L.ClearTextOnFocus = false
				end
				L.Parent = Parent
				return L
			end
			local function pairsOf(L, List)
				local Settled = {}
				for I, S in List do
					L.Text = S
					local _ = L.TextBounds
					Settled[I] = fmt(L.TextBounds)
				end
				local Stale = {}
				for I, P in List do
					for J, N in List do
						if I ~= J then
							L.Text = P
							local _ = L.TextBounds
							local Bp = L.TextBounds
							L.Text = N
							local B1 = L.TextBounds
							local B2 = L.TextBounds
							if B1 ~= B2 then
								table.insert(Stale, `{I}>{J}:{fmt(B1)}/{fmt(B2)}/{fmt(Bp)}`)
							end
						end
					end
				end
				return `settled={table.concat(Settled, ";")} stale={table.concat(Stale, " ")}`
			end

			-- 1. a UIScale on the holder
			for _, Scale in { 0.885, 1.3 } do
				for _, Spec in Faces do
					local H = holder(Scale)
					local L = make("TextLabel", Spec, H)
					emitLine(`uiscale {Scale} {Spec[1]}-{Spec[2]}-{Spec[3]} {pairsOf(L, Strings)}`)
					H:Destroy()
				end
			end
			-- 2. TextButton, TextBox, TextScaled
			for _, Spec in Faces do
				for _, Class in { "TextButton", "TextBox" } do
					local H = holder(1)
					local L = make(Class, Spec, H)
					emitLine(`class {Class} {Spec[1]}-{Spec[2]}-{Spec[3]} {pairsOf(L, Strings)}`)
					H:Destroy()
				end
				local H = holder(1)
				local L = make("TextLabel", Spec, H, UDim2.fromOffset(120, 24))
				L.TextScaled = true
				emitLine(`scaled TextLabel {Spec[1]}-{Spec[2]}-{Spec[3]} {pairsOf(L, Strings)}`)
				H:Destroy()
			end
			-- 3. wrapped multi-line text and newlines (a 60 px wrapped label), tabs and no-break spaces
			local Wrapped = { "aa bb", "aa bb ", "aa  bb", "aa bb cc", "aa bb cc ", "aa\nbb", "aa\nbb ", "aa \nbb", "aaaa bb", "aa", "aa ", "" }
			local Odd = { "a", "a ", "a\t", "a\t\t", "\t", "a\u{A0}", "a\u{A0}\u{A0}", "a\tb", "a b", "", " " }
			for _, Spec in Faces do
				local H = holder(1)
				local L = make("TextLabel", Spec, H, UDim2.fromOffset(60, 400))
				L.TextWrapped = true
				emitLine(`wrapped TextLabel {Spec[1]}-{Spec[2]}-{Spec[3]} {pairsOf(L, Wrapped)}`)
				L.TextWrapped = false
				L.Size = UDim2.fromOffset(4000, 400)
				emitLine(`odd TextLabel {Spec[1]}-{Spec[2]}-{Spec[3]} {pairsOf(L, Odd)}`)
				H:Destroy()
			end
			Gui:Destroy()
		end
	end)
end
