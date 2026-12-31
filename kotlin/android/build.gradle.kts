// :android — the FaveShare Android app (com.localpocket.android). Mirrors the iPhone app over the
// same Rust core. Design: docs/architecture-android-windows.md; progress: docs/agents/android-app.md.
plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
}

val repoRoot = rootDir.parentFile

// Builds liblp_ffi.so for both Android ABIs into src/main/jniLibs (when a core source changed).
val buildCoreAndroid by tasks.registering(Exec::class) {
    group = "build"
    description = "Builds the Rust core for Android (arm64-v8a, x86_64) if needed."
    workingDir = repoRoot
    commandLine("bash", "scripts/build-core-kotlin.sh", "debug", "--if-needed", "--targets", "aarch64-apple-darwin aarch64-linux-android x86_64-linux-android")
}
tasks.named("preBuild") { dependsOn(buildCoreAndroid) }

android {
    namespace = "com.localpocket.android"
    compileSdk = libs.versions.compileSdk.get().toInt()

    defaultConfig {
        applicationId = "com.localpocket.android"
        minSdk = libs.versions.minSdk.get().toInt()
        targetSdk = libs.versions.compileSdk.get().toInt()
        versionCode = 28   // 1.2.6 (28): pictures shared from WeChat are pictures (also old ones from other devices), a file saved again keeps its thumbnail, Move to in a favorite's menu, addresses for Send to that still work on another network. 1.2.5 (27): Get FaveShare on your other device (setup step, help under Add my device). 1.2.4 (26): each device names itself; Add my device links any number of devices. 1.2.3 (25): Google Play build of main (desktop multi-select lives in shared code; no Android change); 24: phone copies land on the computer clipboard; Share out of History/Favorites; 23 = all of clipboard-all (batch clipboard, auto-download, 1-day History + "Keep History for", History → Favorites collections, device logs); 22 = a copy on my computer lands on this phone's clipboard while FaveShare is open (test APK); 21 = activity log (Settings › Activity log, share), keys stored per device; 20 = pasted pictures stay pictures, first Send to tap goes through; 19 = nearby lists without the endless spinner; 18 = "Send to …"; 17 = free 1.1.0; 16 was a sideload APK
        versionName = "1.2.6"
        ndk { abiFilters += listOf("arm64-v8a", "x86_64") }
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        // Mac-side peer for the cross-device instrumentation test (adb reverse), passed by the runner script.
        (project.findProperty("lpPeerPort") as String?)?.let { testInstrumentationRunnerArguments["lpPeerPort"] = it }
        (project.findProperty("lpPeerPassword") as String?)?.let { testInstrumentationRunnerArguments["lpPeerPassword"] = it }
    }

    // Play upload key (outside the repo). Path and password come from the environment or
    // ~/.gradle/gradle.properties; scripts/build-android-release.sh reads the password from the
    // macOS Keychain. Without them the release build is unsigned.
    fun setting(name: String): String? = System.getenv(name) ?: (project.findProperty(name) as String?)
    val uploadStore = setting("LP_UPLOAD_STORE_FILE")
    val uploadPassword = setting("LP_UPLOAD_STORE_PASSWORD")
    signingConfigs {
        if (uploadStore != null && uploadPassword != null) create("upload") {
            storeFile = file(uploadStore)
            storePassword = uploadPassword
            keyAlias = setting("LP_UPLOAD_KEY_ALIAS") ?: "faveshare-upload"
            keyPassword = setting("LP_UPLOAD_KEY_PASSWORD") ?: uploadPassword
        }
    }

    buildTypes {
        // Android is free (design D12): every build is unlocked, no Play Billing, no BILLING permission.
        release {
            // No R8 for the first Play release: JNA/UniFFI need keep rules that are not written yet.
            isMinifyEnabled = false
            signingConfigs.findByName("upload")?.let { signingConfig = it }
        }
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_21
        targetCompatibility = JavaVersion.VERSION_21
    }

    packaging { jniLibs { useLegacyPackaging = false } }

    testOptions {
        unitTests { isIncludeAndroidResources = true; isReturnDefaultValues = true }
        animationsDisabled = true
    }
}

// The Android that the unit tests run on. Left alone, robolectric downloads it in the middle of the tests and fails
// when Maven Central is busy (HTTP 429). Gradle fetches it beforehand instead, tries again and keeps it.
val testAndroid: Configuration by configurations.creating { isTransitive = false }
val testAndroidDir = layout.buildDirectory.dir("test-android")
val fetchTestAndroid by tasks.registering(Sync::class) {
    from(testAndroid)
    into(testAndroidDir)
}
tasks.withType<Test>().configureEach {
    dependsOn(fetchTestAndroid)
    systemProperty("robolectric.offline", "true")
    systemProperty("robolectric.dependency.dir", testAndroidDir.get().asFile.path)
}

dependencies {
    implementation(project(":shared"))
    implementation(libs.androidx.activity.compose)
    implementation(libs.kotlinx.coroutines.android)
    implementation(libs.androidx.material3)
    implementation(libs.androidx.material.icons)
    implementation(libs.androidx.lifecycle.process)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.work)
    implementation(libs.androidx.fragment)

    testImplementation(libs.junit4)
    testImplementation(libs.kotlinx.coroutines.test)
    testImplementation(libs.robolectric)
    testAndroid(libs.robolectric.android)
    testImplementation(libs.androidx.test.core)
    testImplementation(libs.androidx.compose.ui.test.junit4)
    testImplementation(libs.androidx.work.testing)
    debugImplementation(libs.androidx.compose.ui.test.manifest)

    androidTestImplementation(libs.androidx.test.runner)
    androidTestImplementation(libs.androidx.test.junit)
    androidTestImplementation(libs.androidx.test.core)
    androidTestImplementation(libs.kotlinx.coroutines.test)
    androidTestImplementation(libs.androidx.compose.ui.test.junit4)
    androidTestImplementation(libs.androidx.work.testing)
}
