package com.moemusicplayer.mediaindex

import org.junit.Assert.assertEquals
import org.junit.Test

class QueueOrderBridgeTest {
    @Test fun scriptRaisesTheSameEventNameAndDetailAsWindows() {
        assertEquals(
            "window.dispatchEvent(new CustomEvent('moe:playback-queue-changed'," +
                "{detail:{orderGeneration:42,total:7}}));",
            QueueOrderBridge.script(42L, 7L),
        )
    }

    @Test fun anAnnouncementWithoutAnActivityIsRememberedButNotDelivered() {
        val received = mutableListOf<Pair<Long, Long>>()
        val listener = QueueOrderBridge.Listener { generation, total -> received += generation to total }
        QueueOrderBridge.publish(5L, 2L)
        assertEquals(5L, QueueOrderBridge.lastOrderGeneration)
        QueueOrderBridge.setListener(listener)
        QueueOrderBridge.publish(6L, 3L)
        assertEquals(listOf(6L to 3L), received)
    }

    @Test fun anOldActivityDoesNotUnhookTheNewOne() {
        val received = mutableListOf<Long>()
        val old = QueueOrderBridge.Listener { _, _ -> }
        val current = QueueOrderBridge.Listener { generation, _ -> received += generation }
        QueueOrderBridge.setListener(old)
        QueueOrderBridge.setListener(current)
        QueueOrderBridge.clearListener(old)
        QueueOrderBridge.publish(9L, 1L)
        assertEquals(listOf(9L), received)
        QueueOrderBridge.clearListener(current)
    }
}
