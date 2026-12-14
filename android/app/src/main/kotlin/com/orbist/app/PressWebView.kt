package com.orbist.app

import android.annotation.SuppressLint
import android.content.Context
import android.view.MotionEvent
import android.webkit.WebView
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.setValue

/**
 * A WebView whose page counts the captain's own tap: a card's body and a panel's page let a press leave the page (a
 * link, a draft, a task opened, a file shown) only while the page holds focus. A WebView left to itself takes focus only
 * as the tap's click reaches the page, so a first tap while focus is elsewhere, such as the message field, can lose that
 * race and do nothing. Taking focus as the finger lifts, before the lift reaches the page, has the focus arrive first. A
 * scroll ends in a cancel, not a lift, so it leaves focus where it is. WebView performs its own clicks and accessibility
 * actions.
 */
open class PressWebView(context: Context) : WebView(context) {
    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (event.actionMasked == MotionEvent.ACTION_UP && !isFocused) requestFocus()
        return super.onTouchEvent(event)
    }
}

/**
 * The one renderer process every WebView of the app shares. When Android ends it, every page in it is gone at once, and
 * any WebView whose client does not claim the loss ends the app; so every client claims it, and each host keys its view
 * on [generation] to draw it afresh in the renderer Android starts next. A panel's page draws itself afresh on its own.
 */
object WebRenderer {
    var generation by mutableIntStateOf(0)
        private set

    /** Called on the main thread once a client heard the renderer go. */
    fun gone() { generation += 1 }
}
