#!/usr/bin/env python3
"""Inspect a running Phoenix accessibility tree without reading account content."""

import argparse
import collections
from pathlib import Path
import sys
import time

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib


def find_application(pid, deadline):
    desktop = Atspi.get_desktop(0)
    if desktop is None:
        raise RuntimeError("the accessibility bus did not provide a desktop")
    while time.monotonic() < deadline:
        for index in range(desktop.get_child_count()):
            try:
                app = desktop.get_child_at_index(index)
                if app and app.get_process_id() == pid:
                    return app
            except GLib.Error:
                continue  # An application may have closed during enumeration.
        time.sleep(0.2)
    raise RuntimeError("Phoenix did not register on this session's accessibility bus")


def inspect(app, wanted_ids):
    counts = collections.defaultdict(lambda: [0, 0, 0])
    matches = []
    pending = [app]
    seen = set()
    stale = 0
    deadline = time.monotonic() + 30
    while pending:
        if len(seen) >= 10000 or time.monotonic() >= deadline:
            raise RuntimeError("tree traversal exceeded its limit; the snapshot is incomplete")
        node = pending.pop()
        if node in seen:
            continue
        seen.add(node)
        try:
            role = node.get_role_name()
            bounds = None
            if "Component" in node.get_interfaces():
                rect = node.get_extents(Atspi.CoordType.SCREEN)
                if rect and rect.width > 0 and rect.height > 0:
                    bounds = (rect.x, rect.y, rect.width, rect.height)
            selected = node.get_state_set().contains(Atspi.StateType.SELECTED)
            count = counts[role]
            count[0] += 1
            count[1] += bounds is not None
            count[2] += selected
            if wanted_ids:
                control_id = node.get_accessible_id()
                if control_id in wanted_ids:
                    matches.append((control_id, role, bounds))
            children = node.get_child_count()
            if len(seen) + len(pending) + children > 10000:
                raise RuntimeError("tree traversal exceeded 10000 nodes; the snapshot is incomplete")
            for index in reversed(range(children)):
                if time.monotonic() >= deadline:
                    raise RuntimeError("tree traversal timed out; the snapshot is incomplete")
                child = node.get_child_at_index(index)
                if child:
                    pending.append(child)
        except GLib.Error:
            # A control can disappear between two calls as Phoenix draws.
            stale += 1
    return counts, matches, stale


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pid", type=int, help="PID of the discord-phoenix executable")
    parser.add_argument("--match-id", action="append", default=[], metavar="ID",
                        help="report bounds for this exact accessibility ID if exposed (repeatable)")
    args = parser.parse_args()
    exe = Path(f"/proc/{args.pid}/exe").resolve(strict=True)
    if exe.name != "discord-phoenix":
        parser.error("the selected PID is not discord-phoenix")
    Atspi.set_timeout(1500, 5000)
    if Atspi.init() != 0:
        raise RuntimeError("could not connect to the session's accessibility bus")
    try:
        app = find_application(args.pid, time.monotonic() + 10)
        counts, matches, stale = inspect(app, set(args.match_id))
        print("Role\tNodes\tWith bounds\tSelected")
        for role, totals in sorted(counts.items()):
            print(role, *totals, sep="\t")
        for control_id, role, bounds in matches:
            print(f"Matched #{control_id} ({role}), screen bounds {bounds}")
        if args.match_id:
            print(f"Exact ID matches: {len(matches)}")
        if stale:
            print(f"Snapshot incomplete: {stale} stale or unavailable nodes", file=sys.stderr)
            return 1
        return 0
    finally:
        Atspi.exit()


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, GLib.Error, RuntimeError) as error:
        sys.exit(str(error))
