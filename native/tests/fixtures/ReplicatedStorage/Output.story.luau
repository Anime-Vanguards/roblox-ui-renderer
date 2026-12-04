-- Writes each kind of line the storybook's output panel shows (app/output.rs tests): a print, a warning, LogService's info
-- line and an error in a spawned thread at its mount, then a print and an error in a connection in a later frame
local LogService = game:GetService("LogService")

return function(Target)
	local Label = Instance.new("TextLabel")
	Label.Name = "OutputStory"
	Label.Size = UDim2.fromOffset(240, 60)
	Label.Text = "Output"
	Label.Parent = Target
	print("mounted", 1)
	warn("a warning at the mount")
	LogService:Info("an info line")
	task.spawn(function()
		error("an error in a spawned thread")
	end)
	Label:GetPropertyChangedSignal("Text"):Connect(function()
		error("an error in a connection")
	end)
	task.delay(0.05, function()
		print("a print in a later frame")
		Label.Text = "Changed"
	end)
end
