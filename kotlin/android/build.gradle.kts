// :android — skeleton Android app (com.localpocket.android). Starts the real core in
// noBackupFilesDir/LocalPocket and shows the favorites count. Screens and platform services
// (Keystore secrets, NSD discovery, network monitor, Play Billing, share target) are the
// Android agent's work: see the TODOs in MainActivity and docs/architecture-android-windows.md §4.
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
        versionCode = 1
        versionName = "0.1.0"
        // The core is built for these two ABIs only (build-core-kotlin.sh).
        ndk { abiFilters += listOf("arm64-v8a", "x86_64") }
    }

    buildFeatures { compose = true }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_21
        targetCompatibility = JavaVersion.VERSION_21
    }

    packaging {
        // The debug core is large; keep it uncompressed so it loads straight from the APK.
        jniLibs { useLegacyPackaging = false }
    }
}

dependencies {
    implementation(project(":shared"))
    implementation(libs.androidx.activity.compose)
    implementation(libs.kotlinx.coroutines.android)
}
