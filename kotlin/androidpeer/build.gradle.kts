// :androidpeer — a headless real core on the Mac (temp data dir, test mode) that the Android
// emulator's cross-device instrumentation test drives over a localhost control socket
// (adb reverse). Never touches the user's FaveShare data. See docs/agents/android-app.md.
plugins {
    alias(libs.plugins.kotlin.jvm)
    application
}

kotlin { jvmToolchain(21) }

dependencies {
    implementation(project(":core"))
    implementation(libs.kotlinx.coroutines.core)
}

application { mainClass = "com.localpocket.androidpeer.MainKt" }
