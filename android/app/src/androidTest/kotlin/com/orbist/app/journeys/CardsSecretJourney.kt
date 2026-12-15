package com.orbist.app.journeys

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.uiautomator.By
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/**
 * The `cards-secret` part (scripts/android-test-plan.ts), what the iPhone's `testSecretAskKeptFromPhone` checks: a
 * task's ask to keep a secret reaches the phone as Orbist's own card with one masked field; the value typed there is
 * kept in Secrets under the asked name and place, and the card goes. A Keep that cannot finish because what the card
 * replaces changed on the computer leaves the card up with new passes, and the phone says why. The card takes a reply
 * for the crewmate that asked only once Chat is pressed, never in a plain field beside the masked one.
 *
 * Data: the real Secrets controller over disposable custody (`secrets-ready`), its kept calendar sign-in and an invented
 * key. Completion: the computer's Secrets lists the replaced sign-in at version 3 and the asked secret at version 1, and
 * no ask card is left.
 */
@RunWith(AndroidJUnit4::class)
class CardsSecretJourney : SecretsJourney() {
    @Test fun secretAskKeptFromPhone() {
        launchFresh()
        join()
        cardTitle("Your phone is reading your Mac")
        home("secrets-ready")

        // A Keep that cannot finish: the card comes back with new passes, and its reason stays on the phone.
        val replace = home("secrets-ask-replace")
        assertEquals("waiting", replace.getString("state"))
        val replaceTitle = replace.getString("title")
        val stale = replace.getString("stale")
        type(replaceTitle, "secret-ask-s1", "ya29.invented_phone_replacement")
        revealText(stale, timeout = 20_000)
        picture("0-secret-ask-stale")
        reveal(By.res("card-title").text(replaceTitle), "the card titled $replaceTitle, still up")
        type(replaceTitle, "secret-ask-s1", "ya29.invented_phone_replacement")
        cardGone(replaceTitle)

        val asked = home("secrets-ask-keep")
        assertEquals("waiting", asked.getString("state"))
        val title = asked.getString("title")
        val field = onCard(title, "secret-ask-s1", "the masked field").visibleBounds
        assertFalse("A plain field sits beside the masked one\n${dump()}", exists(By.res("card-reply")))
        // The field is read once, by its secret's name with its place beside it: Compose names the field's own node.
        val place = asked.getString("place")
        val named = CardNodes.read(instrumentation).filter { it.bounds == field }.map { it.description }
        assertTrue("$named", named.any { it.startsWith("Stripe test key") && it.contains(place) })
        reveal("card-chat", "Chat").click()
        requireVisible(By.res("card-reply"), "the thread's field")
        eventually("Chat left the thread's field without the caret") { device.findObject(By.res("card-reply"))?.isFocused == true }
        val question = "Which Stripe account should this key come from?"
        device.findObject(By.res("card-reply")).text = question
        eventually("The thread's field never held the reply") { device.findObject(By.res("card-reply"))?.text == question }
        // Send takes a press only once the card's draft holds the words, a recomposition after the field shows them.
        waitUntilEnabled(By.res("card-send"), "Send")
        reveal("card-send", "Send").click()
        // The reply goes to the crewmate that asked, as a reply on this card, never into the masked field.
        eventually("The reply never reached the computer as this card's reply", 20_000) {
            home("card-state", method = "GET").list("calls").any { call ->
                val args = call.optJSONArray("args")
                call.optString("channel") == "inf:cards:reply" && args?.optString(0)?.startsWith("card-secrets-ask-") == true &&
                    args.optJSONObject(1)?.optString("text") == question
            }
        }
        // Save secret stays beside its field, and the thread's own field carries no choice of the card.
        reveal("card-action-${asked.getString("save")}", "Save secret")
        reveal("card-action-${asked.getString("dontSave")}", "Don't save")
        picture("1-secret-ask-thread")

        type(title, "secret-ask-s1", "sk_test_invented_phone_value", enter = false)
        picture("2-secret-ask-typed")
        // A return in the only field saves, as the Save secret button does.
        device.pressEnter()
        cardGone(title)
        val kept = home("secrets-kept", method = "GET")
        val entries = kept.list("entries")
        assertTrue("$entries", entries.any { it.optString("label") == "Stripe test key" && it.optString("environment") == "Test" && it.optInt("version") == 1 })
        assertTrue("$entries", entries.any { it.optString("label") == "Planning calendar" && it.optInt("version") == 3 })
        assertEquals(0, kept.getInt("asks"))
        picture("3-secret-ask-kept")
    }

    /**
     * Fills the masked field, its caret placed by a press, and returns to save unless told not to. The words go in whole,
     * as the join screen's link does, since a password keyboard can repeat what `input text` types.
     */
    private fun type(card: String, tag: String, words: String, enter: Boolean = true) {
        onCard(card, tag, "the masked field $tag").click()
        eventually("The masked field never took the caret") { device.findObject(By.res(tag))?.isFocused == true }
        device.findObject(By.res(tag)).text = words
        eventually("The masked field never held the typed words") { device.findObject(By.res(tag))?.text?.length == words.length }
        if (enter) device.pressEnter()
    }
}
