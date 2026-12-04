-- A story whose mount fails (native/tests/storybook_window.rs: the host channel says so, and app mode still shows the
-- problem card)
return function(Target)
	error("this story fails on purpose")
end
