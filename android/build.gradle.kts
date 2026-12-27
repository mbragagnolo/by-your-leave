plugins {
    id("com.android.application") version "9.5.3" apply false
    id("org.jetbrains.kotlin.plugin.compose") version "2.5.0" apply false
}

// No Google Play services and no Firebase (FR-NTF-2, NFR-CHAT-2): the app
// must work on a phone profile with no Google components. A dependency from
// either group fails the build when it is declared, naming the group; one
// that arrives through another library fails when it is resolved.
val forbiddenGroups = listOf("com.google.android.gms", "com.google.firebase")

fun refuse(group: String?, what: String) {
    val banned = forbiddenGroups.firstOrNull { group == it || group?.startsWith("$it.") == true }
    if (banned != null) {
        throw GradleException(
            "$what is from $banned, which the phone app may not use: it must work " +
                "with no Google components (FR-NTF-2, NFR-CHAT-2)."
        )
    }
}

subprojects {
    configurations.configureEach {
        val configuration = name
        dependencies.configureEach {
            refuse(group, "The dependency $group:$name:$version of $configuration")
        }
        resolutionStrategy.eachDependency {
            refuse(requested.group, "The dependency ${requested.group}:${requested.name}, pulled in by another,")
        }
    }
}
