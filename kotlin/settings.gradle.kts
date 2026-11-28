rootProject.name = "faveshare-kotlin"

pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositories {
        google()
        mavenCentral()
    }
}

include(":core", ":shared", ":android", ":windows")
// Mac-side real-core peer for the Android cross-device instrumentation test (android agent).
include(":androidpeer")
