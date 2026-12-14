package com.orbist.app.pictures

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import com.orbist.app.AddressSheetBody
import com.orbist.app.LocalPalette
import com.orbist.app.PhoneLook
import com.orbist.app.SshComputer
import com.orbist.app.SshNearby
import com.orbist.kit.AddressJoin
import com.orbist.kit.SshAddress
import com.orbist.kit.SshHostKey

/** A computer's real ed25519 key, as `ssh-keygen` writes one. */
private val studioKey = SshHostKey("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAICY67UpjblWRp9haGIrPcZbjo8/UTSnxCzpq/MGHszS1")
private const val PHONE_KEY = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBLJKd9a7B7qmIo6adUgikjKnGCxsmv6b66yvrJeM6UC96GlRGj2sHs43U/WiqHD8QZGH2wiuMzcwEWVw8NPPXV0= orbist-phone"
private val studio = SshAddress.parse("kun@studio.local")

@Composable
private fun Sheet(join: AddressJoin?, computers: List<SshComputer> = emptyList(), sweep: SshNearby.Sweep = SshNearby.Sweep.Idle, account: String = "") = PhoneLook {
    Box(Modifier.fillMaxSize().background(LocalPalette.current.panel)) {
        AddressSheetBody(
            join = join, computers = computers, refused = false, sweep = sweep, keyLine = PHONE_KEY, copied = false, problem = null,
            onSubmit = { _, _ -> }, onTrust = {}, onNotThisOne = {}, onPassword = {}, onTryAgain = {}, onAskSweep = {}, onCopy = {},
            account = account,
        )
    }
}

/** Typing the address, with an announced computer and one the sweep found. */
@Composable
fun AddressTypingPicture() = Sheet(
    null,
    listOf(SshComputer("Studio", "192.168.1.20", 22), SshComputer("192.168.1.31", "192.168.1.31", 22, swept = true)),
    SshNearby.Sweep.Done,
    account = "kun",
)

/** First sight of the computer's key: its fingerprint asked once. */
@Composable
fun AddressTrustPicture() = Sheet(AddressJoin(studio, AddressJoin.Step.Trust(studioKey), attempt = 1))

/** The computer did not let the phone's key in and takes a password, after a wrong one. */
@Composable
fun AddressPasswordPicture() = Sheet(
    AddressJoin(studio, AddressJoin.Step.KeyRefused(password = true), problem = "studio.local did not take that password. Nothing was kept.", attempt = 1),
)
