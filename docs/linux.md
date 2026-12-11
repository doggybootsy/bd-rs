# Inspecting Phoenix controls on Linux

`scripts/inspect-linux-controls.py` reads the AT-SPI accessibility tree that the running native client publishes. It reports the number of nodes of each role, how many have positive screen bounds, and how many have the selected state. It can check whether Phoenix exposes a particular stylesheet ID as an accessibility ID. It reads no labels, messages, or field values and sends no input to Phoenix.

Run the probe from the same graphical login session as Phoenix, with desktop accessibility enabled. It requires Python 3, PyGObject, and the AT-SPI 2 typelib (on Ubuntu, `python3-gi` and `gir1.2-atspi-2.0`). Pass the PID of the native `discord-phoenix` executable.

```sh
python3 scripts/inspect-linux-controls.py "$phoenix_pid" --match-id sidebar-nav --match-id channels
```

A match establishes that Phoenix published that ID in the sampled accessibility tree. A count of zero applies only to that tree and screen. Styling the pixels of a control requires a separate renderer integration.

## Live verification

On 2026-12-11 the probe ran against the official Linux x64 Phoenix 2.0.101321 client on Xvfb with Mesa software rendering. In the signed-out client it found one email field, one password field, two headings, and eight buttons, all with positive screen bounds. The probe selected Phoenix by its process ID while a separate browser was also running. The login screen returned zero exact matches for `sidebar-nav`, `channels`, and `chat-messages`.
