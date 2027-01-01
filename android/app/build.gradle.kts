import javax.inject.Inject

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "net.byyourleave.app"
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }

    defaultConfig {
        applicationId = "net.byyourleave.app"
        minSdk = 30
        targetSdk = 36
        versionCode = 1
        versionName = "0.19.0"
        // #141's functional tests drive the app on an emulator (not in CI).
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        // The approval view is built for these two only (#143): the
        // phone's and the emulator's.
        ndk { abiFilters += listOf("arm64-v8a", "x86_64") }
    }

    buildFeatures {
        compose = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    testOptions {
        unitTests.isReturnDefaultValues = false
    }
}

// The approval view in Rust (#143): `by-your-leave-approval`, through the
// JNI crate `by-your-leave-approval-android`, built with cargo-ndk for the
// phone (arm64-v8a) and the emulator (x86_64). It needs Rust, those two
// targets and cargo-ndk; the NDK is the SDK's.
abstract class CargoNdk : DefaultTask() {
    @get:OutputDirectory abstract val outputDir: DirectoryProperty

    @get:InputFiles abstract val sources: ConfigurableFileCollection

    @get:Internal abstract val repo: DirectoryProperty

    @get:Input abstract val sdk: Property<String>

    @get:Inject abstract val exec: ExecOperations

    @TaskAction
    fun build() {
        exec.exec {
            workingDir = repo.get().asFile
            environment("ANDROID_HOME", sdk.get())
            commandLine(
                "cargo", "ndk", "-t", "arm64-v8a", "-t", "x86_64",
                "-o", outputDir.get().asFile.absolutePath,
                "build", "--release", "--locked", "-p", "by-your-leave-approval-android",
            )
        }
    }
}

val repoDir: File = rootDir.parentFile
val buildRustJniLibs = tasks.register<CargoNdk>("buildRustJniLibs") {
    repo.set(repoDir)
    sdk.set(androidComponents.sdkComponents.sdkDirectory.map { it.asFile.absolutePath })
    sources.from(
        repoDir.resolve("crates/by-your-leave-approval/src"),
        repoDir.resolve("crates/by-your-leave-approval-android/src"),
        repoDir.resolve("crates/by-your-leave-protocol/src"),
        repoDir.resolve("Cargo.lock"),
    )
}
androidComponents {
    onVariants { variant -> variant.sources.jniLibs?.addGeneratedSourceDirectory(buildRustJniLibs, CargoNdk::outputDir) }
}

dependencies {
    val composeBom = platform("androidx.compose:compose-bom:2026.12.00")
    implementation(composeBom)
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.activity:activity-compose:1.13.1")
    implementation("androidx.core:core-ktx:1.20.0")
    implementation("androidx.webkit:webkit:1.18.0")
    // QR codes without Google (no ML Kit): ZXing, Apache-2.0.
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")

    testImplementation("junit:junit:4.13.2")
    // Android's org.json is a stub on the JVM; the real one for unit tests.
    testImplementation("org.json:json:20261213")

    // #141's functional tests, run on an emulator on request, not in CI:
    // the instrumentation runner and JUnit 4, nothing else.
    androidTestImplementation("androidx.test:runner:1.7.0")
    androidTestImplementation("junit:junit:4.13.2")
}
