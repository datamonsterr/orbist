pluginManagement {
    repositories {
        google()
        // A manual check can start without a shared Gradle cache. Central still serves a mirror miss.
        if (System.getenv("ORBIST_ANDROID_REQUEST_MIRROR") == "true") {
            maven("https://maven-central.storage-download.googleapis.com/maven2/")
        }
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        if (System.getenv("ORBIST_ANDROID_REQUEST_MIRROR") == "true") {
            maven("https://maven-central.storage-download.googleapis.com/maven2/")
        }
        mavenCentral()
    }
}

rootProject.name = "orbist-android"
include(":kit", ":app", ":benchmark")
