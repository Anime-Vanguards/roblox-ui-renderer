-- The storybook's host channel and app mode (native/tests/storybook_window.rs): a label filling the story's frame that
-- shows its Label control, a print at its mount and a print each time the control changes
return {
	controls = {
		Label = "Start",
	},
	render = function(Props)
		local Label = Instance.new("TextLabel")
		Label.Name = "HostStory"
		Label.Size = UDim2.fromScale(1, 1)
		Label.BackgroundColor3 = Color3.fromRGB(40, 92, 160)
		Label.BorderSizePixel = 0
		Label.TextColor3 = Color3.new(1, 1, 1)
		Label.TextSize = 40
		Label.Text = Props.controls.Label
		Label.Parent = Props.target
		print("mounted with", Props.controls.Label)
		local Unsubscribe = Props.subscribe(function(Values)
			Label.Text = Values.Label
			print("label", Values.Label)
		end)
		return function()
			Unsubscribe()
			Label:Destroy()
		end
	end,
}
