-- Touch gesture cases, run in a 0.747 sim client on the frame clock and by input::tests::touch_gestures_fire_like_a_frame_clocked_client: each case is a plan of touches,
-- one list a frame ({finger, state 0 down / 1 move / 2 up, x, y}), an optional GUI scene and the frames to wait after it.
-- Screen 800x600, no inset (a ScreenGui with IgnoreGuiInset).
local Cases = {}
local function Add(P, K, E)
	P[K] = P[K] or {}
	table.insert(P[K], E)
end
local function Case(Label, Build, After, Scene)
	local P = {}
	Build(P)
	table.insert(Cases, { label = Label, plan = P, after = After or 40, scene = Scene })
end
-- finger F down at (X, Y) on frame S, N moves of (DX, DY) a frame, up Hold frames after its last move (nil: stays down)
local function Path(P, F, S, X, Y, N, DX, DY, Hold)
	Add(P, S, { F, 0, X, Y })
	for I = 1, N do
		X += DX
		Y += DY
		Add(P, S + I, { F, 1, X, Y })
	end
	if Hold then
		Add(P, S + N + 1 + Hold, { F, 2, X, Y })
	end
	return X, Y
end

-- Taps: held 1-14 frames (the client's limit is 0.2 s), moved before the release, two and three fingers, two taps in a row.
for _, Hold in { 1, 2, 5, 10, 11, 12, 13, 14 } do
	Case("tap hold " .. Hold, function(P)
		Path(P, 1, 1, 300, 300, 0, 0, 0, Hold - 1)
	end)
end
for _, D in { 3, 4, 4.9, 5, 5.1, 7, 20 } do
	Case("tap moved " .. D, function(P)
		Add(P, 1, { 1, 0, 300, 300 })
		Add(P, 2, { 1, 1, 300 + D, 300 })
		Add(P, 3, { 1, 2, 300 + D, 300 })
	end)
end
Case("tap moved back", function(P)
	Add(P, 1, { 1, 0, 300, 300 })
	Add(P, 2, { 1, 1, 320, 300 })
	Add(P, 3, { 1, 1, 300, 300 })
	Add(P, 4, { 1, 2, 300, 300 })
end)
Case("tap two fingers", function(P)
	Add(P, 1, { 1, 0, 300, 300 })
	Add(P, 1, { 2, 0, 400, 300 })
	Add(P, 3, { 1, 2, 300, 300 })
	Add(P, 3, { 2, 2, 400, 300 })
end)
Case("tap two fingers staggered", function(P)
	Add(P, 1, { 1, 0, 300, 300 })
	Add(P, 2, { 2, 0, 400, 300 })
	Add(P, 3, { 1, 2, 300, 300 })
	Add(P, 5, { 2, 2, 400, 300 })
end)
Case("tap three fingers", function(P)
	for F = 1, 3 do
		Add(P, 1, { F, 0, 200 + F * 100, 300 })
		Add(P, 3, { F, 2, 200 + F * 100, 300 })
	end
end)
for _, Gap in { 2, 6, 11, 12, 13, 20 } do
	Case("tap twice gap " .. Gap, function(P)
		Path(P, 1, 1, 300, 300, 0, 0, 0, 1)
		Path(P, 2, 3 + Gap, 350, 300, 0, 0, 0, 1)
	end)
end

-- Long presses: held still 25-40 frames and 60, moved during the hold before and after it begins, two fingers.
for _, Hold in { 28, 29, 30, 31, 32, 60 } do
	Case("press hold " .. Hold, function(P)
		Path(P, 1, 1, 200, 200, 0, 0, 0, Hold - 1)
	end)
end
for _, D in { 2, 5, 10, 20 } do
	Case("press moved " .. D .. " early", function(P)
		Add(P, 1, { 1, 0, 200, 200 })
		Add(P, 10, { 1, 1, 200 + D, 200 })
		Add(P, 50, { 1, 2, 200 + D, 200 })
	end)
	Case("press moved " .. D .. " late", function(P)
		Add(P, 1, { 1, 0, 200, 200 })
		Add(P, 40, { 1, 1, 200 + D, 200 })
		Add(P, 41, { 1, 1, 200 + 2 * D, 200 })
		Add(P, 50, { 1, 2, 200 + 2 * D, 200 })
	end)
end
Case("press two fingers", function(P)
	Path(P, 1, 1, 200, 200, 0, 0, 0, 44)
	Path(P, 2, 1, 300, 200, 0, 0, 0, 44)
end)
Case("press second finger later", function(P)
	Path(P, 1, 1, 200, 200, 0, 0, 0, 59)
	Path(P, 2, 20, 300, 200, 0, 0, 0, 30)
end)

-- Pans, drags and swipes: one finger at 1, 2, 5, 10, 30 px a frame along each axis and a diagonal, then released at
-- once, after a rest, or held; two fingers moving together.
for _, V in { 1, 2, 5, 10, 30 } do
	Case("pan right " .. V, function(P)
		Path(P, 1, 1, 200, 300, 10, V, 0, 0)
	end)
end
Case("pan left 10", function(P)
	Path(P, 1, 1, 500, 300, 10, -10, 0, 0)
end)
Case("pan up 10", function(P)
	Path(P, 1, 1, 400, 450, 10, 0, -10, 0)
end)
Case("pan down 10", function(P)
	Path(P, 1, 1, 400, 150, 10, 0, 10, 0)
end)
Case("pan diagonal 10", function(P)
	Path(P, 1, 1, 200, 150, 10, 10, 10, 0)
end)
Case("pan steep 10", function(P)
	Path(P, 1, 1, 300, 150, 10, 4, 10, 0)
end)
Case("pan then rest", function(P)
	Path(P, 1, 1, 200, 300, 10, 10, 0, 10)
end)
Case("pan then hold 60", function(P)
	Path(P, 1, 1, 200, 300, 10, 10, 0, 60)
end)
Case("pan slow 0.5", function(P)
	Path(P, 1, 1, 200, 300, 30, 0.5, 0, 0)
end)
Case("pan speeds up", function(P)
	local X = 200
	Add(P, 1, { 1, 0, X, 300 })
	for I = 1, 12 do
		X += I * 2
		Add(P, 1 + I, { 1, 1, X, 300 })
	end
	Add(P, 14, { 1, 2, X, 300 })
end)
Case("pan every other frame", function(P)
	local X = 200
	Add(P, 1, { 1, 0, X, 300 })
	for I = 1, 8 do
		X += 20
		Add(P, 1 + 2 * I, { 1, 1, X, 300 })
	end
	Add(P, 18, { 1, 2, X, 300 })
end)
for _, V in { 10, 30 } do
	Case("swipe two fingers " .. V, function(P)
		Path(P, 1, 1, 200, 250, 8, V, 0, 0)
		Path(P, 2, 1, 200, 350, 8, V, 0, 0)
	end)
end
Case("swipe up 40", function(P)
	Path(P, 1, 1, 400, 500, 5, 0, -40, 0)
end)
Case("swipe left 40", function(P)
	Path(P, 1, 1, 600, 300, 5, -40, 0, 0)
end)

-- Pinches: apart and together at 2, 5 and 10 px a finger a frame, one finger still, then released.
for _, V in { 2, 5, 10 } do
	Case("pinch out " .. V, function(P)
		Path(P, 1, 1, 350, 300, 10, -V, 0, 0)
		Path(P, 2, 1, 450, 300, 10, V, 0, 0)
	end)
	Case("pinch in " .. V, function(P)
		Path(P, 1, 1, 250, 300, 10, V, 0, 0)
		Path(P, 2, 1, 550, 300, 10, -V, 0, 0)
	end)
end
Case("pinch one still", function(P)
	Path(P, 1, 1, 300, 300, 0, 0, 0, 12)
	Path(P, 2, 1, 400, 300, 10, 10, 0, 1)
end)
Case("pinch vertical", function(P)
	Path(P, 1, 1, 400, 250, 10, 0, -5, 0)
	Path(P, 2, 1, 400, 350, 10, 0, 5, 0)
end)

-- Rotations: two fingers 200 px apart turning about their middle by 3 degrees a frame each way, and turning while apart.
local function Turn(P, Degrees, N, Grow)
	local CX, CY, R = 400, 300, 100
	Add(P, 1, { 1, 0, CX - R, CY })
	Add(P, 1, { 2, 0, CX + R, CY })
	local X1, Y1, X2, Y2
	for I = 1, N do
		local A = math.rad(Degrees * I)
		local RI = R + (Grow or 0) * I
		X1, Y1 = CX - RI * math.cos(A), CY - RI * math.sin(A)
		X2, Y2 = CX + RI * math.cos(A), CY + RI * math.sin(A)
		Add(P, 1 + I, { 1, 1, X1, Y1 })
		Add(P, 1 + I, { 2, 1, X2, Y2 })
	end
	Add(P, 2 + N, { 1, 2, X1, Y1 })
	Add(P, 2 + N, { 2, 2, X2, Y2 })
end
Case("rotate 3", function(P)
	Turn(P, 3, 15)
end)
Case("rotate -3", function(P)
	Turn(P, -3, 15)
end)
Case("rotate 1", function(P)
	Turn(P, 1, 15)
end)
Case("rotate and pinch", function(P)
	Turn(P, 3, 15, 4)
end)

-- With GUI: a tap, a press, a pan and a pinch on an Active button, on a Frame that is not Active, and on a ScrollingFrame
-- (U14's touch scrolling), and IN12d's XY frame dragged straight down.
local function GuiCase(Label, Scene, Build, After)
	Case(Label, Build, After, Scene)
end
local Button = { class = "TextButton", props = { Name = "B", Position = { 100, 100 }, Size = { 200, 200 } } }
local Plain = { class = "Frame", props = { Name = "F", Position = { 100, 100 }, Size = { 200, 200 }, Active = false } }
local Scroll = {
	class = "ScrollingFrame",
	props = { Name = "S", Position = { 100, 100 }, Size = { 200, 300 }, CanvasSize = { 0, 3000 }, ScrollBarThickness = 8 },
}
local ScrollXY = {
	class = "ScrollingFrame",
	props = { Name = "S", Position = { 100, 100 }, Size = { 200, 300 }, CanvasSize = { 2000, 3000 }, ScrollBarThickness = 8, ScrollingDirection = "XY" },
}
for _, Scene in { { "button", Button }, { "frame", Plain }, { "scroller", Scroll } } do
	GuiCase("gui " .. Scene[1] .. " tap", Scene[2], function(P)
		Path(P, 1, 1, 200, 200, 0, 0, 0, 1)
	end)
	GuiCase("gui " .. Scene[1] .. " press", Scene[2], function(P)
		Path(P, 1, 1, 200, 200, 0, 0, 0, 39)
	end)
	GuiCase("gui " .. Scene[1] .. " pan", Scene[2], function(P)
		Path(P, 1, 1, 200, 350, 10, 0, -10, 0)
	end, 80)
	GuiCase("gui " .. Scene[1] .. " pinch", Scene[2], function(P)
		Path(P, 1, 1, 180, 200, 8, -5, 0, 0)
		Path(P, 2, 1, 220, 200, 8, 5, 0, 0)
	end)
end
GuiCase("gui tap beside", Button, function(P)
	Path(P, 1, 1, 500, 200, 0, 0, 0, 1)
end)
GuiCase("gui pan out of button", Button, function(P)
	Path(P, 1, 1, 200, 200, 15, 20, 0, 0)
end)
GuiCase("gui pan into button", Button, function(P)
	Path(P, 1, 1, 600, 200, 15, -20, 0, 0)
end)
GuiCase("in12d xy down", ScrollXY, function(P)
	Path(P, 1, 1, 200, 200, 10, 0, 10, 0)
end, 80)
GuiCase("in12d xy up", ScrollXY, function(P)
	Path(P, 1, 1, 200, 350, 10, 0, -10, 0)
end, 80)
GuiCase("in12d xy left", ScrollXY, function(P)
	Path(P, 1, 1, 280, 250, 10, -10, 0, 0)
end, 80)
GuiCase("in12d y down", Scroll, function(P)
	Path(P, 1, 1, 200, 200, 10, 0, 10, 0)
end, 80)
return Cases
