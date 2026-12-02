# bugs and goals

In svelte files, writing a tag does not autoclose

Sometimes selecting an element for the first time it doesnt work

Normal keybinds on input doesnt work, copy, paste, cmd + shift + [arrow key], cmd + [arrow key], opt + [arrow + key]

Cant use arrow keys to navigate dom tree

cmd+w doesnt quit inspector

Many elements grow to big pushing other elements

\<box> have issues, causing elements to be really hard to select

There should be a real CSS editor similar to monaco/ace/codemirror
(possibly zed?) We could use this plugins later or something idk

Actual setting view
- light mode setting
- move other settings

~~2 hooks failing~~ (fixed 2026-12-01)
- gpui.text_bounds: hooked twice (view discovery + text bounds); a second hook relocated the first one's patch into a loop (now chains)
- gpui.views: its normal locked state was reported as a failure

The window title stopped displaying properly just says Window 1 and Window 2