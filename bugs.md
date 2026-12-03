# bugs and goals

~~In svelte files, writing a tag does not autoclose~~ (fixed 2026-12-02: typing the `>` of an opening tag inserts its closing tag; markup syntax errors now show as squiggles too)

~~Sometimes selecting an element for the first time it doesnt work~~ (fixed 2026-12-02: rows select on mouse-down; the 1 s refresh could move the row between press and release)

~~Normal keybinds on input doesnt work, copy, paste, cmd + shift + [arrow key], cmd + [arrow key], opt + [arrow + key]~~ (checked 2026-12-02 with real key events in Find by text: cmd+←/→, opt+←, typing all work)

~~Cant use arrow keys to navigate dom tree~~ (fixed 2026-12-02: ↑/↓ move, ← collapses or goes to the parent, → expands or goes to the first child)

~~cmd+w doesnt quit inspector~~ (fixed 2026-12-02: the close ran while GPUI had the window out of storage; now deferred)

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

~~The window title stopped displaying properly just says Window 1 and Window 2~~ (fixed 2026-12-02: `gpui.tree` sends each window's title; untitled ones keep "Window N")

TODO: the Styles pane says "No rule in the stylesheet applies" when Phoenix's own style couldn't be shown, which reads as "no styles" (seen on div.side-pane-layer, 2026-12-02)
- show what happened: "Phoenix's own style: reading…" (first `gpui.style` reply is pending) or "can't be read for this element" (runtime answers that the layout box can't be identified)
- make more elements readable: wrappers with no ids/text/entity get layout signature 0; key them by element address (like text keys) instead
