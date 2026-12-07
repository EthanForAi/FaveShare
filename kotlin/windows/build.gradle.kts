// :windows — FaveShare for Windows (Compose for Desktop, design D8). Mirrors the Mac app:
// sidebar · list · detail, History, Recently deleted, Devices, Settings window, quick panel with a
// global hotkey, tray menu, start at login. Windows-only services (DPAPI, DNS-SD, clipboard,
// RegisterHotKey, HKCU Run, Shell thumbnails) sit behind interfaces with macOS/dev
// implementations, so the app and its tests run on the Mac too. Progress: docs/agents/windows-app.md.
import org.jetbrains.compose.desktop.application.dsl.TargetFormat

plugins {
    alias(libs.plugins.kotlin.jvm)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.compose.multiplatform)
}

kotlin { jvmToolchain(21) }

val repoRoot = rootDir.parentFile

dependencies {
    implementation(project(":shared"))
    implementation(compose.desktop.currentOs)
    // The Windows installer needs the Windows Skiko natives whatever OS builds it.
    implementation(compose.desktop.windows_x64)
    implementation(compose.material3)
    implementation(compose.materialIconsExtended)
    implementation(libs.kotlinx.coroutines.swing)
    implementation("net.java.dev.jna:jna-platform:${libs.versions.jna.get()}")
    implementation("org.jmdns:jmdns:3.6.1")
    testImplementation(kotlin("test-junit5"))
    testImplementation(libs.kotlinx.coroutines.test)
    // Reads the Get FaveShare QR code back (tests only).
    testImplementation("com.google.zxing:core:3.5.3")
    @OptIn(org.jetbrains.compose.ExperimentalComposeLibrary::class)
    testImplementation(compose.uiTest)
}

// The Windows DLL (x86_64-pc-windows-gnu) for the installer, cross-built on the Mac or built
// natively on the windows-latest CI runner (which passes -PlpSkipCoreBuild=true after its own build).
val buildCoreWindows by tasks.registering(Exec::class) {
    group = "build"
    description = "Builds lp_ffi.dll for the Windows installer (if needed)."
    workingDir = repoRoot
    onlyIf { !project.hasProperty("lpSkipCoreBuild") }
    commandLine("bash", "scripts/build-core-kotlin.sh", "debug", "--if-needed", "--targets", "x86_64-pc-windows-gnu")
}

compose.desktop {
    application {
        mainClass = "com.localpocket.windows.MainKt"
        jvmArgs += listOf("-Dfile.encoding=UTF-8", "-Dsun.java2d.d3d=true")
        nativeDistributions {
            targetFormats(TargetFormat.Msi, TargetFormat.Exe)
            packageName = "FaveShare"
            packageVersion = "1.2.4"
            description = "Save and share favorites across your family's devices"
            vendor = "WiseEngage"
            copyright = "© 2026 WiseEngage"
            modules("java.naming", "jdk.crypto.ec", "java.net.http")
            windows {
                upgradeUuid = "6f0d3c1e-4a0b-4d6e-9b2a-7c5e1f3a9d42"
                menuGroup = "FaveShare"
                menu = true
                shortcut = true
                perUserInstall = true
                dirChooser = false
                iconFile.set(project.file("packaging/FaveShare.ico"))
            }
        }
    }
}

tasks.matching { it.name.startsWith("package") || it.name.startsWith("createDistributable") }.configureEach {
    dependsOn(buildCoreWindows)
}

tasks.withType<Test>().configureEach {
    useJUnitPlatform()
    // Never the user's data: every test uses temp dirs; headless where possible.
    systemProperty("jna.nosys", "true")
    systemProperty("lp.test", "true")
    systemProperty("lp.repoRoot", repoRoot.path)
    maxHeapSize = "2g"
    testLogging { events("failed"); exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL }
}

// Renders the main screens into kotlin/windows/screenshots (like the Mac's -LPSnapshotDir).
tasks.register<JavaExec>("snapshots") {
    group = "verification"
    description = "Renders the main screens against FakeCore into screenshots/."
    classpath = sourceSets["test"].runtimeClasspath
    mainClass.set("com.localpocket.windows.SnapshotsKt")
    args(project.file("screenshots").path)
    systemProperty("lp.test", "true")
}

// Regenerates packaging/FaveShare.ico from the app's pocket mark (Main.kt appIcon).
tasks.register<JavaExec>("appIcon") {
    group = "build"
    classpath = sourceSets["test"].runtimeClasspath
    mainClass.set("com.localpocket.windows.IconExport")
    args(project.file("packaging/FaveShare.ico").path)
}

// Cross-platform test (scripts/xp/run.sh): writes the classpath of XpDesktopAgent (test source set:
// the Windows app's AppEnv with fake services and the real core) so the script can start and stop
// it as a plain `java` process.
tasks.register("xpClasspath") {
    group = "verification"
    description = "Writes build/xp-classpath.txt for scripts/xp/run.sh."
    dependsOn("testClasses")
    val out = layout.buildDirectory.file("xp-classpath.txt")
    val cp = sourceSets["test"].runtimeClasspath
    outputs.file(out)
    doLast { out.get().asFile.writeText(cp.files.joinToString(File.pathSeparator)) }
}

// Runs the hidden smoke-test mode (SmokeTest.kt) from the build on this machine; CI runs it on the
// installed FaveShare.exe instead. -PsmokeOut=<dir> -PsmokeLp=<lp binary>.
tasks.register<JavaExec>("smokeRun") {
    group = "verification"
    classpath = sourceSets["main"].runtimeClasspath
    mainClass.set("com.localpocket.windows.MainKt")
    val out = providers.gradleProperty("smokeOut").orElse(layout.buildDirectory.dir("smoke").get().asFile.path)
    val lp = providers.gradleProperty("smokeLp").orElse(File(repoRoot, "core/target/debug/lp").path)
    args("--smoke-test", out.get(), "--smoke-lp", lp.get())
}
