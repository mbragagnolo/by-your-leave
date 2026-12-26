// The phone app (D-123, #139): one Android app that shows the network
// dashboard's pages, with native notifications and a native approval screen.
pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
    }
}

rootProject.name = "byleave-phone"
include(":app")
