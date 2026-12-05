-- Reads and drives meetings for the Meeting Mute plugin. Run as: osascript meeting.applescript <command> [<argument>]
-- zoom-menu [<n>]   Zoom's meeting menu, found by its shortcuts in any language: "menu<TAB><index>", then one line
--                   per item, "<index><TAB><key><TAB><modifiers><TAB><name>"; or "no_meeting" (Zoom is running:
--                   the plugin checks with pgrep first, so this never starts it). <n>: the index found last time
-- zoom-click <m> <i> clicks item <i> of menu bar item <m> of Zoom
-- input-volume      the Mac's input volume, 0 to 100, or "none" when the input device has no volume
-- set-input <n>     sets the Mac's input volume
-- teams-key <key>   brings Microsoft Teams to the front, sends Command-Shift-<key>, and gives the front back
-- Menus and keys need the Accessibility permission (System Events), the volume nothing.
on run argv
	set verb to item 1 of argv
	if verb is "zoom-menu" then
		-- The meeting menu is found by its shortcuts (Command-Shift-A for audio, Command-Shift-V for video), so it
		-- is found whatever language Zoom is in. A known index (argument 2) is tried first, then "Meeting".
		tell application "System Events"
			tell application process "zoom.us"
				set found to 0
				set barCount to count of menu bar items of menu bar 1
				if (count of argv) > 1 then
					set hint to (item 2 of argv) as integer
					if hint > 1 and hint is not greater than barCount then
						if my isMeetingMenu(menu 1 of menu bar item hint of menu bar 1) then set found to hint
					end if
				end if
				if found is 0 and (exists menu bar item "Meeting" of menu bar 1) then
					repeat with n from 2 to barCount
						if name of menu bar item n of menu bar 1 is "Meeting" then
							set found to n
							exit repeat
						end if
					end repeat
				end if
				if found is 0 then
					repeat with n from 2 to barCount
						if my isMeetingMenu(menu 1 of menu bar item n of menu bar 1) then
							set found to n
							exit repeat
						end if
					end repeat
				end if
				if found is 0 then return "no_meeting"
				set theMenu to menu 1 of menu bar item found of menu bar 1
				set labels to name of every menu item of theMenu
				set chars to value of attribute "AXMenuItemCmdChar" of every menu item of theMenu
				set mods to value of attribute "AXMenuItemCmdModifiers" of every menu item of theMenu
			end tell
		end tell
		-- One line per item: index, shortcut key, shortcut modifiers, name (tab separated).
		set outLines to {"menu" & tab & found}
		repeat with n from 1 to count of labels
			set itemLine to (n as text) & tab & my asLine(item n of chars) & tab & my asLine(item n of mods) & tab & my asLine(item n of labels)
			set end of outLines to itemLine
		end repeat
		set text item delimiters to linefeed
		set joined to outLines as text
		set text item delimiters to ""
		return joined
	else if verb is "zoom-click" then
		tell application "System Events"
			tell application process "zoom.us"
				click menu item ((item 3 of argv) as integer) of menu 1 of menu bar item ((item 2 of argv) as integer) of menu bar 1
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

-- Whether a menu has Zoom's Command-Shift-A (audio) item.
on isMeetingMenu(theMenu)
	tell application "System Events"
		try
			set chars to value of attribute "AXMenuItemCmdChar" of every menu item of theMenu
			set mods to value of attribute "AXMenuItemCmdModifiers" of every menu item of theMenu
		on error
			return false
		end try
	end tell
	repeat with n from 1 to count of chars
		if my asLine(item n of chars) is "A" and my asLine(item n of mods) is "1" then return true
	end repeat
	return false
end isMeetingMenu

-- A value as one line of text: missing value (a separator, an item with no shortcut) is empty.
on asLine(theValue)
	if theValue is missing value then return ""
	try
		set text item delimiters to {tab, linefeed, return}
		set parts to text items of (theValue as text)
		set text item delimiters to " "
		set joined to parts as text
		set text item delimiters to ""
		return joined
	on error
		set text item delimiters to ""
		return ""
	end try
end asLine
