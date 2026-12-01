-- E10 helpers (prepended to each case by build.mjs): a character the probe owns, tools that log their events, presses
local T = Enum.UserInputType
local KC = Enum.KeyCode
local function boundNames()
	local names = {}
	for name in CAS:GetAllBoundActionInfo() do
		table.insert(names, name)
	end
	table.sort(names)
	return table.concat(names, ",")
end
local function rig(name)
	local character = Instance.new("Model")
	character.Name = name
	make("Humanoid", character, {})
	make("Part", character, { Name = "HumanoidRootPart", Anchored = true, Position = Vector3.new(0, 200, 0) })
	character.Parent = workspace
	table.insert(Guis, character)
	return character
end
local function tool(name, props)
	local t = Instance.new("Tool")
	t.Name = name
	t.RequiresHandle = false
	for k, v in props or {} do
		t[k] = v
	end
	for _, s in { "Activated", "Deactivated", "Equipped", "Unequipped" } do
		connect(t[s], function()
			ev(name .. "." .. s)
		end)
	end
	table.insert(Guis, t)
	return t
end
local function clean()
	for i = #Events, 1, -1 do
		if string.find(Events[i], "^UIS.InputChanged") then
			table.remove(Events, i)
		else
			Events[i] = string.gsub(Events[i], "IO%[(%w+) (%w+) (%w+) .-%]", "%1 %2 %3")
		end
	end
end
local function press(label, code)
	key(true, code) frames(2) clean() take(label .. " down")
	key(false, code) frames(2) clean() take(label .. " up")
end
local function click(label, b, x, y)
	button(true, x or 400, y or 500, b or 0) frames(2) clean() take(`{label} down`)
	button(false, x or 400, y or 500, b or 0) frames(2) clean() take(`{label} up`)
end
-- one line for a key's press and release
local function try(label, codes)
	for _, code in codes do
		key(true, code) frames(2)
		key(false, code) frames(2)
		clean()
		take(label .. ": " .. code.Name)
	end
end
local function pad(down, code)
	VIM:HandleGamepadButtonInput(0, code, if down then 1 else 0)
end
local function padTry(label, codes)
	for _, code in codes do
		pad(true, code) frames(2)
		pad(false, code) frames(2)
		clean()
		take(label .. ": " .. code.Name)
	end
end
