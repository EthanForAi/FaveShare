// :shared — what both apps share above the core: FakeCore, state holders (pure Kotlin +
// coroutines, UI-agnostic), FaveTheme design tokens, a few Compose components and the string
// resources exported from the Apple String Catalogs (scripts/l10n_export_kotlin.py).
plugins {
    alias(libs.plugins.kotlin.multiplatform)
    alias(libs.plugins.android.kmp.library)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.compose.multiplatform)
}

kotlin {
    jvmToolchain(21)
    jvm()
    android {
        namespace = "com.localpocket.shared"
        compileSdk = libs.versions.compileSdk.get().toInt()
        minSdk = libs.versions.minSdk.get().toInt()
        androidResources { enable = true }
    }

    sourceSets {
        commonMain.dependencies {
            api(project(":core"))
            api(libs.compose.runtime)
            api(libs.compose.foundation)
            api(libs.compose.ui)
            api(libs.compose.components.resources)
            api(libs.kotlinx.coroutines.core)
        }
        // FakeCore and the state holders need only the JDK subset both targets have (files,
        // clocks, locks): one directory compiled into both JVM-based targets, like :core.
        val jvmShared = "src/jvmShared/kotlin"
        jvmMain { kotlin.srcDir(jvmShared) }
        androidMain { kotlin.srcDir(jvmShared) }
        jvmTest.dependencies {
            implementation(kotlin("test-junit5"))
            implementation(libs.kotlinx.coroutines.test)
            // Skiko natives for this Mac (compose resources read the system theme on desktop).
            implementation(compose.desktop.currentOs)
        }
    }
}

compose.resources {
    publicResClass = true
    packageOfResClass = "com.localpocket.shared.res"
    generateResClass = always
}

tasks.withType<Test>().configureEach {
    useJUnitPlatform()
    testLogging { events("failed"); exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL }
}
