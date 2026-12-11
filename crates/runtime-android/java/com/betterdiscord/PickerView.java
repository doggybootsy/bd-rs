package com.betterdiscord;

import android.content.Context;
import android.view.MotionEvent;
import android.view.View;

/**
 * The inspector's picker: a see-through view over a whole window while
 * picking is on. Touches stop here (Phoenix doesn't get them) and go to
 * BetterDiscord's runtime, which outlines the view under the finger and
 * picks the one under it when the finger lifts.
 *
 * Loaded by the runtime itself (InMemoryDexClassLoader); `touch` is
 * registered from Rust (RegisterNatives).
 */
public final class PickerView extends View {
	public PickerView(Context c) {
		super(c);
	}

	@Override
	public boolean onTouchEvent(MotionEvent e) {
		int[] at = new int[2];
		getLocationInWindow(at);
		touch(e.getActionMasked(), e.getX() + at[0], e.getY() + at[1]);
		return true;
	}

	/** action: MotionEvent's masked action; x, y: px in the window */
	private static native void touch(int action, float x, float y);
}
