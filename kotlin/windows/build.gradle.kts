// :windows — skeleton Windows desktop app (Compose for Desktop). Starts the real core in
// %LOCALAPPDATA%\LocalPocket on Windows (a scratch folder elsewhere) and shows the favorites count.
// Screens and Windows services (DPAPI secrets, DNS-SD, clipboard watcher, tray, quick panel,
// hotkey, installer) are the Windows agent's work: see Main.kt and design §4.
import org.jetbrains.compose.desktop.application.dsl.TargetFormat

plugins {
    alias(libs.plugins.kotlin.jvm)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.compose.multiplatform)
}

kotlin { jvmToolchain(21) }

dependencies {
    implementation(project(":shared"))
    implementation(compose.desktop.currentOs)
    implementation(libs.kotlinx.coroutines.swing)
    testImplementation(kotlin("test-junit5"))
}

compose.desktop {
    application {
        mainClass = "com.localpocket.windows.MainKt"
        nativeDistributions {
            targetFormats(TargetFormat.Msi)
            packageName = "FaveShare"
            packageVersion = "0.1.0"
            windows {
                upgradeUuid = "6f0d3c1e-4a0b-4d6e-9b2a-7c5e1f3a9d42"
                menuGroup = "FaveShare"
            }
        }
    }
}

tasks.withType<Test>().configureEach { useJUnitPlatform() }
