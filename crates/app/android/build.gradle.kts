// Android library bundled into the app by `dx build --android`: the
// `#[manganis::ffi("/android")]` block in `src/android.rs` points here.
// Plugin versions come from the project dx generates (dx strips any here).
plugins {
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "com.larder.reminders"
    compileSdk = 34
    defaultConfig {
        minSdk = 24
    }
    kotlinOptions {
        jvmTarget = "17"
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    sourceSets {
        getByName("main") {
            java.srcDirs("src/main/kotlin")
        }
    }
}

dependencies {
    // 2.9.x is the last line that builds against compileSdk 34, which dx uses.
    implementation("androidx.work:work-runtime:2.9.1")
    implementation("androidx.core:core:1.13.1")
}
