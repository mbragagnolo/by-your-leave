plugins {
    id("com.android.application") version "9.5.3"
}

android {
    namespace = "net.byyourleave.spike141"
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }

    defaultConfig {
        applicationId = "net.byyourleave.spike141"
        minSdk = 30
        // The real app's target: the foreground-service rules of Android 15+ apply.
        targetSdk = 36
        versionCode = 1
        versionName = "spike"
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}
