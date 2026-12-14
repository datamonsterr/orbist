package com.orbist.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class CardAlertsTest {
    @Test fun relayRequiresAnExplicitHttpsPushEndpoint() {
        assertNull(CardAlerts.relayBase("https://push.orbist.invalid/v1/push"))
        assertNull(CardAlerts.relayBase("http://push.example.org/v1/push"))
        assertNull(CardAlerts.relayBase("https://push.example.org/v1/push?token=x"))
        assertEquals("https://push.example.org/v1/", CardAlerts.relayBase("https://push.example.org/v1/push"))
    }
}
