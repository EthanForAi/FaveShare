// :core — the Rust core for Kotlin: UniFFI-generated bindings (JNA), the FaveCore interface and
// models (commonMain, pure Kotlin), and RustFaveCore (jvmMain + androidMain share one source dir).
// Bindings and native libraries come from scripts/build-core-kotlin.sh (run automatically).
plugins {
    alias(libs.plugins.kotlin.multiplatform)
    alias(libs.plugins.android.kmp.library)
}

val generated = layout.buildDirectory.dir("generated")
val repoRoot = rootDir.parentFile

// Builds the core for the host (and the bindings) when a core source changed. Other targets:
// scripts/build-core-kotlin.sh --targets "..." (the Android and Windows apps call it themselves).
val buildCoreHost by tasks.registering(Exec::class) {
    group = "build"
    description = "Builds the Rust core for this Mac and generates the Kotlin bindings (if needed)."
    workingDir = repoRoot
    commandLine("bash", "scripts/build-core-kotlin.sh", "debug", "--if-needed", "--targets", "aarch64-apple-darwin")
}

kotlin {
    jvmToolchain(21)
    jvm()
    android {
        namespace = "com.localpocket.core"
        compileSdk = libs.versions.compileSdk.get().toInt()
        minSdk = libs.versions.minSdk.get().toInt()
    }

    sourceSets {
        commonMain.dependencies {
            api(libs.kotlinx.coroutines.core)
        }
        commonTest.dependencies {
            implementation(kotlin("test"))
            implementation(libs.kotlinx.coroutines.test)
        }
        // The generated bindings and RustFaveCore need the JDK and JNA: compiled for both
        // JVM-based targets from one directory.
        val jnaShared = "src/jnaShared/kotlin"
        val bindings = generated.map { it.dir("uniffi") }
        jvmMain {
            kotlin.srcDir(jnaShared)
            kotlin.srcDir(bindings)
            resources.srcDir(generated.map { it.dir("jna") })
            dependencies { api(libs.jna) }
        }
        androidMain {
            kotlin.srcDir(jnaShared)
            kotlin.srcDir(bindings)
            dependencies { api("net.java.dev.jna:jna:${libs.versions.jna.get()}@aar") }
        }
        jvmTest.dependencies {
            implementation(kotlin("test-junit5"))
        }
    }
}

tasks.matching { it.name.startsWith("compile") && it.name.contains("Kotlin") }.configureEach {
    dependsOn(buildCoreHost)
}
tasks.matching { it.name == "jvmProcessResources" }.configureEach { dependsOn(buildCoreHost) }

tasks.withType<Test>().configureEach {
    useJUnitPlatform()
    // Integration tests start real cores; give them room and keep them off the user's data.
    systemProperty("jna.nosys", "true")
    testLogging { events("failed"); exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL }
}
