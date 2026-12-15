package com.moemusicplayer.mediaindex

/**
 * Hands the queue order announcement of Rust (`queue_order_changed`, ADR 0060) from the playback service to the
 * Activity that owns the WebView. The service outlives the Activity, so it only talks to a listener that may be absent:
 * with no Activity the announcement is dropped (the front end catches up from the playback snapshot, which carries the
 * same generation). Only the numbers travel, never user data.
 */
object QueueOrderBridge {
    fun interface Listener {
        fun onQueueOrderChanged(orderGeneration: Long, total: Long)
    }

    @Volatile private var listener: Listener? = null

    /** The generation of the last announcement, whether or not an Activity was there to receive it. */
    @Volatile var lastOrderGeneration: Long = 0L
        private set

    fun setListener(value: Listener) {
        listener = value
    }

    /** Only the listener that was set clears itself, so a new Activity is not unhooked by the old one's teardown. */
    fun clearListener(value: Listener) {
        if (listener === value) listener = null
    }

    fun publish(orderGeneration: Long, total: Long) {
        lastOrderGeneration = orderGeneration
        listener?.onQueueOrderChanged(orderGeneration, total)
    }

    /** The script that raises the WebView event; the same name and detail the Windows event carries. */
    fun script(orderGeneration: Long, total: Long): String =
        "window.dispatchEvent(new CustomEvent('moe:playback-queue-changed'," +
            "{detail:{orderGeneration:$orderGeneration,total:$total}}));"
}
