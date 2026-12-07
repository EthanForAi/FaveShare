package com.localpocket.windows.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.PhoneIphone
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.localpocket.core.ActivityLog
import com.localpocket.shared.GetApp
import com.localpocket.shared.theme.Fave
import com.localpocket.shared.theme.FaveShape
import com.localpocket.windows.AppEnv
import com.localpocket.windows.t

/**
 * The QR code of [GetApp.URL]. The address never changes, so its modules are written out here
 * instead of shipping an encoder; GetAppWindowsTest decodes them and compares with the address.
 */
object GetAppQr {
    val rows: List<String> = listOf(
        "#######...#....##.###.#######",
        "#.....#...##........#.#.....#",
        "#.###.#.#...#.#.#...#.#.###.#",
        "#.###.#.#.#......#....#.###.#",
        "#.###.#.#.######.####.#.###.#",
        "#.....#.#....###.#..#.#.....#",
        "#######.#.#.#.#.#.#.#.#######",
        "........#.#.##.##.##.........",
        "#.#####..###..####..#.#####..",
        ".###.#.##...#...#.###.###...#",
        "..#..###.......###..##.##....",
        "#.#.#....##...###.....####.#.",
        "#..##.##..#....#.#.#.....##..",
        ".#..##.#.....##.#.#######...#",
        "#####.#...##.####.#.###..##..",
        "..#....#.#..##..#..###.##..#.",
        ".#.########...##.#..#..#.##..",
        "####.#..#.###...#.#######.#.#",
        "#...#######....###...#.##.#..",
        "#.##.#...#....#.#..##...#..#.",
        "#....########....#.######.###",
        "........#######...#.#...#####",
        "#######..##.#####..##.#.###..",
        "#.....#.##.###.#....#...#...#",
        "#.###.#.###...#..##.#####.##.",
        "#.###.#.#..##...####.....####",
        "#.###.#.#.#..#.###.#..######.",
        "#.....#...#.####..#.##...#.#.",
        "#######.##.#####.#.#.####.#..",
    )
    /** White modules around the code that scanners need. */
    const val QUIET = 4
}

@Composable
private fun QrCode(modifier: Modifier = Modifier) {
    val label = t("QR code")
    // Dark on white in both themes: scanners expect it.
    Canvas(modifier.semantics { contentDescription = label }) {
        val n = GetAppQr.rows.size + 2 * GetAppQr.QUIET
        // Whole pixels per module, centred: no hairlines between modules.
        val m = kotlin.math.floor(size.minDimension / n)
        val o = kotlin.math.floor((size.minDimension - m * n) / 2) + m * GetAppQr.QUIET
        drawRect(Color.White)
        GetAppQr.rows.forEachIndexed { y, row -> row.forEachIndexed { x, c -> if (c == '#') drawRect(Color.Black, Offset(o + x * m, o + y * m), Size(m, m)) } }
    }
}

/** The QR code for the phone, and the address for another computer. */
@Composable
fun GetAppLink(env: AppEnv, onCopy: () -> Unit = {}) {
    val c = Fave.colors
    val shape = RoundedCornerShape(FaveShape.radiusM)
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(18.dp)) {
        QrCode(Modifier.size(148.dp).clip(shape).border(1.dp, c.line, shape).testTag("getApp.qr"))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Ic(Icons.Outlined.PhoneIphone, c.ink, 16.dp)
                Txt(t("Scan with your phone's camera."), 14f, FontWeight.SemiBold)
            }
            Txt(t("Install FaveShare and open it on the same Wi-Fi."), 13f, color = c.muted)
            Spacer(Modifier.height(4.dp))
            Txt(t("Another computer? Open:"), 13f, color = c.muted)
            SelectionContainer { Txt(GetApp.ADDRESS, 13f, FontWeight.SemiBold, family = Mono, modifier = Modifier.testTag("getApp.address")) }
            Pill(t("Copy link"), tag = "getApp.copy") { env.history.copyAppLink(); onCopy() }
        }
    }
}

/** Right after "Create group": FaveShare on the other device, until Skip / Done or a device is linked. */
@Composable
fun GetOtherDeviceCard(env: AppEnv) {
    val c = Fave.colors
    var copied by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) { ActivityLog.screen("Get FaveShare on your other device") }
    Card(padding = 20.dp, modifier = Modifier.widthIn(max = 560.dp).testTag("getOther")) {
        Txt(t("Get FaveShare on your other device"), 22f, FontWeight.Bold)
        Txt(t("Save it on one, find it on the other."), 14f, color = c.muted)
        Box(Modifier.padding(vertical = 10.dp)) { GetAppLink(env) { copied = true } }
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Txt(t("Then add it here: Devices › Add my device."), 13f, color = c.muted, modifier = Modifier.weight(1f))
            Pill(if (copied) t("Done") else t("Skip"), tag = "getApp.close") { env.devices.closeGetOther() }
        }
    }
}

/** Under "Add my device" when nothing is nearby. Opens in place; the device's own Add row replaces it once it is found. */
@Composable
fun GetAppHelp(env: AppEnv) {
    var open by remember { mutableStateOf(false) }
    if (open) GetAppLink(env)
    else Pill(t("Don't have FaveShare there yet? Get it"), PillKind.TEXT, tag = "getApp.help", modifier = Modifier.offset(x = (-6).dp)) { open = true }   // less the button's own inset: in line with the text above
}
