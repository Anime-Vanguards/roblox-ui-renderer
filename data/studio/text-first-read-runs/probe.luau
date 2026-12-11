-- (the parity backlog's probe R100-LAYOUT-2 job tb_runs, as a 0.747 client ran it, its gui in CoreGui: client.json;
-- r-interface's layout test text_bounds_first_read_counts_the_last_lines_run replays it, its gui in the PlayerGui)
-- TB-FIRST-READ-RUNS: the first TextBounds read after a Text write (U03's rule: stale when the float32 change of the
-- unrounded TextBounds.X is the device-px advance of the last whitespace run of the new text's last paragraph) for texts
-- with two separate runs of spaces or tabs. For each label kind and face: the settled bounds of every string, then every
-- ordered pair (p -> n): Text = p, read twice (settled), Text = n, read twice; a pair whose first read differs from its
-- second is printed with both reads and the settled one.
local CoreGui = game:GetService("CoreGui")
local TextService = game:GetService("TextService")

local Strings = {
	"ab", "ab ", "ab  ", "a b", "a b ", "a b  ", "a  b", "a  b ", "a  b  ", " a b",
	"a\tb ", "a b\t", "a\tb\t", "Hello World ", "Hello  World ", "Hello World  ", "x y z ", "x  y z ",
}
local Faces = {
	{ "SourceSansPro", "Regular", 20 },
	{ "GothamSSm", "Medium", 16 },
	{ "LegacyArial", "Regular", 14 },
	{ "FredokaOne", "Regular", 24 },
}
local Gui = Instance.new("ScreenGui")
Gui.Name = "R100L2TB"
Gui.IgnoreGuiInset = true
Gui.Parent = CoreGui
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
	narrow = function(L)
		L.Size = UDim2.fromOffset(30, 400)
		L.TextWrapped = true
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

local Out = {}
local function emitLine(Text)
	table.insert(Out, Text)
	if #Out >= 20 then
		emit(table.concat(Out, "\n"))
		table.clear(Out)
	end
end
for _, Kind in { "plain", "wrap", "narrow" } do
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
		emitLine(`runs {Kind} {Spec[1]}-{Spec[2]}-{Spec[3]} settled={table.concat(Settled, ";")} stale={table.concat(Stale, " ")}`)
		L:Destroy()
	end
end
Gui:Destroy()
if #Out > 0 then
	emit(table.concat(Out, "\n"))
end
return "scale " .. tostring(workspace.CurrentCamera.ViewportSize)
