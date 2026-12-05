-- Reads and drives meetings for the Meeting Mute plugin. Run as: osascript meeting.applescript <command> [<argument>]
-- zoom-menu         the names of the items in Zoom's Meeting menu, one per line, or "no_meeting" (Zoom is running:
--                   the plugin checks with pgrep first, so this never starts it)
-- zoom-click <name> clicks that item of Zoom's Meeting menu
-- input-volume      the Mac's input volume, 0 to 100, or "none" when the input device has no volume
-- set-input <n>     sets the Mac's input volume
-- teams-key <key>   brings Microsoft Teams to the front, sends Command-Shift-<key>, and gives the front back
-- Menus and keys need the Accessibility permission (System Events), the volume nothing.
on run argv
	set verb to item 1 of argv
	if verb is "zoom-menu" then
		tell application "System Events"
			tell application process "zoom.us"
				if not (exists menu bar item "Meeting" of menu bar 1) then return "no_meeting"
				set labels to name of every menu item of menu 1 of menu bar item "Meeting" of menu bar 1
			end tell
		end tell
		set text item delimiters to linefeed
		set joined to labels as text
		set text item delimiters to ""
		return joined
	else if verb is "zoom-click" then
		tell application "System Events"
			tell application process "zoom.us"
				click menu item (item 2 of argv) of menu 1 of menu bar item "Meeting" of menu bar 1
			end tell
		end tell
		return "ok"
	else if verb is "input-volume" then
		set inputLevel to input volume of (get volume settings)
		if inputLevel is missing value then return "none"
		return inputLevel as text
	else if verb is "set-input" then
		set volume input volume ((item 2 of argv) as integer)
		return "ok"
	else if verb is "teams-key" then
		tell application "System Events"
			set priorApp to bundle identifier of first application process whose frontmost is true
		end tell
		-- Named through a variable, so the script compiles (and Zoom and the volume work) on a Mac without Teams.
		set teamsId to "com.microsoft.teams2"
		tell application id teamsId to activate
		delay 0.25
		tell application "System Events" to keystroke (item 2 of argv) using {command down, shift down}
		delay 0.1
		if priorApp is not teamsId then
			try
				tell application id priorApp to activate
			end try
		end if
		return "ok"
	end if
	error "unknown command " & verb
end run
