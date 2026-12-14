package com.orbist.app

import android.app.Application
import android.app.Notification
import android.app.NotificationManager
import androidx.test.core.app.ApplicationProvider
import com.orbist.kit.PhoneMessages
import com.orbist.kit.PhoneWords
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [35])
class LiveCardAlertsTest {
    @Test fun liveOptInIsPerComputerAndIndependentOfSystemPermission() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        PhoneWords.source = ResourceWords(app.resources, app.packageName)
        val manager = app.getSystemService(NotificationManager::class.java)
        val alerts = CardAlerts(app)
        assertFalse(alerts.liveCard("studio", "one"))
        alerts.setLive("studio", true)
        assertFalse(alerts.liveCard("office", "one"))
        shadowOf(manager).setNotificationsEnabled(false)
        assertTrue(alerts.liveCard("studio", "two"))
        assertTrue(manager.activeNotifications.isEmpty())
        shadowOf(manager).setNotificationsEnabled(true)
        assertTrue(alerts.liveCard("studio", "three"))
        val note = manager.activeNotifications.single().notification
        assertEquals(PhoneMessages.`phonePushCardReady`(), note.extras.getString(Notification.EXTRA_TITLE))
        assertNull(note.extras.getString(Notification.EXTRA_TEXT))
        val tap = shadowOf(note.contentIntent).savedIntent
        assertEquals(CardAlerts.OPEN, tap.action)
        assertEquals("studio", tap.getStringExtra(CardAlerts.COMPUTER))
        assertEquals("three", tap.getStringExtra(CardAlerts.CARD))
        alerts.setLive("studio", false)
        assertTrue(manager.activeNotifications.isEmpty())
        assertFalse(alerts.liveCard("studio", "four"))
    }
}
