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
        versionCode = 15   // 1.1.0 (15): feature parity with the iPhone app, History pictures
        versionName = "1.1.0"
        ndk { abiFilters += listOf("arm64-v8a", "x86_64") }
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        // Mac-side peer for the cross-device instrumentation test (adb reverse), passed by the runner script.
        (project.findProperty("lpPeerPort") as String?)?.let { testInstrumentationRunnerArguments["lpPeerPort"] = it }
        (project.findProperty("lpPeerPassword") as String?)?.let { testInstrumentationRunnerArguments["lpPeerPassword"] = it }
        // Play reviewer code (Play reviewers can't buy or start trials): unlocks the paid features
        // until the end of LP_REVIEW_UNTIL (UTC). From ~/.gradle/gradle.properties or -P, never
        // committed; scripts/build-android-release.sh reads the code from the Keychain. Either
        // missing = off (the "Have a review code?" button is hidden).
        fun quoted(v: String?) = if (v.isNullOrBlank()) "null" else "\"" + v.trim().replace("\\", "").replace("\"", "") + "\""
        buildConfigField("String", "LP_REVIEW_CODE", quoted(project.findProperty("lpReviewCode") as String?))
        buildConfigField("String", "LP_REVIEW_UNTIL", quoted(project.findProperty("lpReviewUntil") as String?))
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
        // LP_UNLOCKED (design D12): debug and sideload builds are unlocked; Play builds ask Play Billing.
        debug { buildConfigField("boolean", "LP_UNLOCKED", (project.findProperty("lpUnlocked") ?: "true").toString()) }
        release {
            buildConfigField("boolean", "LP_UNLOCKED", (project.findProperty("lpUnlocked") ?: "false").toString())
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

dependencies {
    implementation(project(":shared"))
    implementation(libs.androidx.activity.compose)
    implementation(libs.kotlinx.coroutines.android)
    implementation(libs.androidx.material3)
    implementation(libs.androidx.material.icons)
    implementation(libs.androidx.lifecycle.process)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.work)
    implementation(libs.billing)
    implementation(libs.androidx.fragment)

    testImplementation(libs.junit4)
    testImplementation(libs.kotlinx.coroutines.test)
    testImplementation(libs.robolectric)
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
