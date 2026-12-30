plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

val repoRoot = rootDir.resolve("../..").canonicalFile
// crates/mobile-link, built by scripts/android/build-link.sh (not committed).
val rustOut = layout.buildDirectory.dir("rust")

android {
    namespace = "dev.halterio.android"
    compileSdk = 36

    defaultConfig {
        // The Play Console listing's package; the Kotlin code stays in `dev.halterio.android`.
        applicationId = "com.halterio"
        minSdk = 26
        targetSdk = 36
        // Play needs a higher code for every upload: `-PversionCode=N`.
        versionCode = (findProperty("versionCode") as String?)?.toInt() ?: 1
        versionName = (findProperty("versionName") as String?) ?: "0.1.0"
        ndk { abiFilters += (System.getenv("HALTERIO_ANDROID_ABIS") ?: "arm64-v8a").split(" ") }
    }

    // The Play upload key, kept outside the repo (scripts/android/bundle-release.sh
    // reads its password from the macOS Keychain). Play re-signs for devices.
    val uploadKeystore = System.getenv("HALTERIO_UPLOAD_KEYSTORE")?.let(::file)
    signingConfigs {
        if (uploadKeystore != null) {
            create("upload") {
                storeFile = uploadKeystore
                storePassword = System.getenv("HALTERIO_UPLOAD_PASSWORD")
                keyAlias = System.getenv("HALTERIO_UPLOAD_ALIAS") ?: "upload"
                keyPassword = System.getenv("HALTERIO_UPLOAD_PASSWORD")
            }
        }
    }

    buildTypes {
        debug {
            // A development build installs beside the Play beta.
            applicationIdSuffix = ".debug"
        }
        release {
            isMinifyEnabled = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            // Symbols for the Rust library, so Play can symbolicate native crashes.
            ndk { debugSymbolLevel = "SYMBOL_TABLE" }
            // Unsigned unless HALTERIO_UPLOAD_KEYSTORE is set.
            if (uploadKeystore != null) signingConfig = signingConfigs.getByName("upload")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    sourceSets {
        getByName("main") {
            java.srcDir(rustOut.map { it.dir("kotlin") })
            jniLibs.srcDir(rustOut.map { it.dir("jniLibs") })
            // The desktop's bundled faces and the iOS app's demo pull requests,
            // used in place rather than copied.
            assets.srcDir(layout.buildDirectory.dir("generated/halterioAssets"))
        }
        getByName("test") {
            // Stream items recorded from a real engine, shared with the iOS tests.
            resources.srcDir(repoRoot.resolve("apps/ios/HalterioTests/Fixtures"))
        }
    }

    testOptions {
        unitTests.isReturnDefaultValues = true
        // Robolectric draws the screens under test (`NavigationTests`).
        unitTests.isIncludeAndroidResources = true
    }
    packaging { resources.excludes += "/META-INF/{AL2.0,LGPL2.1}" }
}

val copyHalterioAssets by tasks.registering(Copy::class) {
    into(layout.buildDirectory.dir("generated/halterioAssets"))
    from(repoRoot.resolve("crates/ui/assets/fonts")) {
        include(
            "HankenGrotesk-Regular.ttf", "HankenGrotesk-Italic.ttf", "HankenGrotesk-Medium.ttf", "HankenGrotesk-SemiBold.ttf",
            "HankenGrotesk-Bold.ttf", "JetBrainsMonoNL-Regular.ttf", "JetBrainsMonoNL-Medium.ttf",
        )
        into("fonts")
    }
    from(repoRoot.resolve("apps/ios/Halterio/Resources/Demo")) { into("demo") }
}

val buildRustLink by tasks.registering(Exec::class) {
    description = "Builds crates/mobile-link for Android and generates its Kotlin bindings."
    workingDir = repoRoot
    commandLine(repoRoot.resolve("scripts/android/build-link.sh").path)
    // cargo decides what's stale; skip with -PskipRust when only Kotlin changed.
    onlyIf { !project.hasProperty("skipRust") }
}

tasks.named("preBuild") {
    dependsOn(copyHalterioAssets, buildRustLink)
}

// JVM tests call the same Rust rules (side chats) through a host build of
// crates/mobile-link, loaded by JNA from target/debug.
val buildHostLink by tasks.registering(Exec::class) {
    description = "Builds crates/mobile-link for this computer, for the JVM unit tests."
    workingDir = repoRoot
    commandLine("cargo", "build", "-q", "-p", "halterio-mobile-link", "--lib")
    onlyIf { !project.hasProperty("skipRust") }
}

tasks.withType<Test>().configureEach {
    dependsOn(buildHostLink)
    systemProperty("jna.library.path", repoRoot.resolve("target/debug").path)
}

dependencies {
    val composeBom = platform("androidx.compose:compose-bom:2024.12.01")
    implementation(composeBom)
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-extended")
    implementation("androidx.compose.ui:ui-tooling-preview")
    debugImplementation("androidx.compose.ui:ui-tooling")

    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.activity:activity-compose:1.9.3")
    // The Halterio sign-in page opens in a Chrome Custom Tab.
    implementation("androidx.browser:browser:1.8.0")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.8.7")
    implementation("androidx.lifecycle:lifecycle-process:2.8.7")
    // Settings → Security: the app lock's prompt (BiometricPrompt needs a FragmentActivity).
    implementation("androidx.biometric:biometric:1.1.0")
    implementation("androidx.fragment:fragment-ktx:1.8.5")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.9.0")
    implementation("org.jetbrains.kotlinx:kotlinx-serialization-json:1.6.3")

    // UniFFI's Kotlin bindings call the Rust library through JNA.
    implementation("net.java.dev.jna:jna:5.17.0@aar")

    // QR scanning: CameraX frames decoded with ZXing (no Play services).
    val camerax = "1.4.1"
    implementation("androidx.camera:camera-camera2:$camerax")
    implementation("androidx.camera:camera-lifecycle:$camerax")
    implementation("androidx.camera:camera-view:$camerax")
    implementation("com.google.zxing:core:3.5.3")

    testImplementation("junit:junit:4.13.2")
    // JNA's desktop natives, for the host build of mobile-link in JVM tests.
    testImplementation("net.java.dev.jna:jna:5.17.0")
    testImplementation("org.jetbrains.kotlinx:kotlinx-coroutines-test:1.9.0")
    // Screens on the JVM: navigation, saved state and what recomposes together.
    testImplementation("org.robolectric:robolectric:4.14.1")
    testImplementation(composeBom)
    testImplementation("androidx.compose.ui:ui-test-junit4")
    debugImplementation("androidx.compose.ui:ui-test-manifest")
}
