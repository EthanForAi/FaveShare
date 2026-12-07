package com.localpocket.android.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Share
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import com.localpocket.android.l10n.t
import com.localpocket.shared.GetApp
import com.localpocket.shared.theme.Fave

/** "On your computer, open:" and the short address. */
@Composable
fun GetAppAddress() = Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
    Txt(t("On your computer, open:"), Ty.sub, Fave.colors.muted)
    SelectionContainer { Txt(GetApp.ADDRESS, Ty.headline.copy(fontFamily = FontFamily.Monospace), modifier = Modifier.testTag("getApp.address")) }
}

/**
 * Under "Add my device" when nothing is nearby: FaveShare may not be on the other device yet.
 * Opens in place, not as a sheet, so an invitation from that device can still come up, and the
 * device's own Add row replaces it once it is found.
 */
@Composable
fun GetAppHelp() {
    val platform = LocalPlatform.current
    var open by remember { mutableStateOf(false) }
    if (open) Card {
        GetAppAddress()
        Txt(t("Install FaveShare and open it on the same Wi-Fi."), Ty.sub, Fave.colors.muted)
        PillButton(t("Send link"), { platform.shareText(GetApp.URL) }, prominent = true, icon = Icons.Filled.Share, tag = "getApp.send")
    } else LinkButton(t("Don't have FaveShare there yet? Get it"), { open = true }, tag = "getApp.help", align = Alignment.CenterStart)
}
