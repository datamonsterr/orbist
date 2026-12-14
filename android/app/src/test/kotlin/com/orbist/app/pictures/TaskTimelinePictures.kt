package com.orbist.app.pictures

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import com.orbist.app.LocalPalette
import com.orbist.app.PhoneLook
import com.orbist.app.PhoneTheme
import com.orbist.app.TimelineContent
import com.orbist.kit.PhoneTaskTime
import com.orbist.kit.StandInComputer
import com.orbist.kit.get
import com.orbist.kit.list
import com.orbist.kit.text

/** A working task's Timeline tab, from the desktop's own recorded read (`PhoneTaskRecord.generated.json`). */
@Composable
fun TaskTimelinePicture() = PhoneLook {
    val row = StandInComputer.recorded("PhoneTaskRecord.generated.json")["cases"].list
        .single { it["name"].text == "working, its time read" }["row"]
    Box(Modifier.fillMaxSize().background(LocalPalette.current.background).padding(PhoneTheme.space4)) {
        TimelineContent(PhoneTaskTime.read(row["time"])!!)
    }
}
