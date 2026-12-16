package com.orbist.app

import android.app.Application
import androidx.test.core.app.ApplicationProvider
import com.orbist.kit.JoinedMac
import com.orbist.kit.PhoneWords
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLooper
import java.io.File
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [35])
class PhoneHomeOutboxPinTest {
    private val context: Application = ApplicationProvider.getApplicationContext()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)

    @Before fun setup() {
        PhoneWords.source = ResourceWords(context.resources, context.packageName)
        File(context.noBackupFilesDir, "outbox").deleteRecursively()
        File(context.noBackupFilesDir, "joined.json").delete()
    }

    @After fun teardown() {
        scope.cancel()
        File(context.noBackupFilesDir, "outbox").deleteRecursively()
        File(context.noBackupFilesDir, "joined.json").delete()
    }

    private fun drainMain(until: (() -> Boolean)? = null) {
        val deadline = System.currentTimeMillis() + 2_000L
        do {
            Thread.sleep(20)
            ShadowLooper.idleMainLooper(50, TimeUnit.MILLISECONDS)
        } while (until != null && !until() && System.currentTimeMillis() < deadline)
    }

    @Test fun joinAndSampleNeverDerivePhonePinOrWriteOutbox() {
        val calls = AtomicInteger(0)
        val home = PhoneHome(context, scope, "1.0.0") {
            calls.incrementAndGet()
            "p".repeat(43)
        }
        drainMain()
        assertEquals(0, calls.get())
        assertFalse(File(context.noBackupFilesDir, "outbox").exists())

        home.openSample()
        drainMain()
        val sampleSession = (home.screen.value as PhoneHome.Screen.Joined).session
        assertTrue(sampleSession.isSample)
        assertNull(home.outbox(sampleSession))
        assertEquals(0, calls.get())
        assertFalse(File(context.noBackupFilesDir, "outbox").exists())
    }

    @Test fun transientKeystoreErrorDoesNotStickyNullForPairedHome() {
        val calls = AtomicInteger(0)
        val home = PhoneHome(context, scope, "1.0.0") {
            if (calls.incrementAndGet() == 1) error("transient keystore failure")
            "p".repeat(43)
        }
        val mac = JoinedMac(listOf("127.0.0.1:47623"), "h".repeat(43), "phone-1", "Studio")
        // First paired open hits transient error -> outbox not created, but null is not sticky.
        home.openPairedForTest(mac)
        drainMain()
        val session = (home.screen.value as PhoneHome.Screen.Joined).session
        assertNull(home.outbox(session))

        // Retrying paired open derives pin again and succeeds.
        home.openPairedForTest(mac)
        drainMain { home.outbox(session) != null }
        assertNotNull(home.outbox(session))
        assertEquals(2, calls.get())
    }

    @Test fun delayedPhonePinDerivationDoesNotRestoreOutboxAfterForget() {
        val started = java.util.concurrent.CountDownLatch(1)
        val release = java.util.concurrent.CountDownLatch(1)
        val home = PhoneHome(context, scope, "1.0.0") {
            started.countDown()
            release.await(5, TimeUnit.SECONDS)
            "p".repeat(43)
        }
        val mac = JoinedMac(listOf("127.0.0.1:47623"), "h".repeat(43), "phone-1", "Studio")
        home.openPairedForTest(mac)
        drainMain()
        assertTrue(started.await(2, TimeUnit.SECONDS))
        val oldSession = (home.screen.value as PhoneHome.Screen.Joined).session

        home.forget(mac.pin)
        drainMain()
        release.countDown()
        drainMain()

        assertNull(home.outbox(oldSession))
        assertEquals(PhoneHome.Screen.Join, home.screen.value)
    }

    @Test fun delayedOldSessionRemovalDoesNotEvictNewSessionOnSamePin() {
        val home = PhoneHome(context, scope, "1.0.0") { "p".repeat(43) }
        val mac = JoinedMac(listOf("127.0.0.1:47623"), "h".repeat(43), "phone-1", "Studio")
        home.openPairedForTest(mac)
        drainMain()
        val oldSession = (home.screen.value as PhoneHome.Screen.Joined).session
        drainMain { home.outbox(oldSession) != null }

        home.forget(mac.pin)
        drainMain()
        home.openPairedForTest(mac)
        drainMain()
        val newSession = (home.screen.value as PhoneHome.Screen.Joined).session
        drainMain { home.outbox(newSession) != null }

        // Delayed removal callback from the superseded session must be ignored.
        oldSession.onRemoved?.invoke()
        drainMain()

        assertTrue(home.screen.value is PhoneHome.Screen.Joined)
        assertEquals(newSession, (home.screen.value as PhoneHome.Screen.Joined).session)
        assertNotNull(home.outbox(newSession))
    }
}
