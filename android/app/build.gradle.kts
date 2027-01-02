import java.util.Properties

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.compose)
}

// FCM needs the Firebase project's google-services.json (a repository secret in CI, your own
// project's file locally). Without it the app builds all the same, with only UnifiedPush (ntfy).
val hasGoogleServices = file("google-services.json").exists()
if (hasGoogleServices) apply(plugin = libs.plugins.google.services.get().pluginId)

// The app's own version: `cedar.version` in android/gradle.properties (or `-Pcedar.version=1.2.3`).
// It shares major.minor with the desktop app and counts its own patches, so a release that changes
// nothing here doesn't ship a new APK (scripts/lib-versions.sh).
val cedarVersion: String = (findProperty("cedar.version") as String?) ?: "0.0.0"

/** major·1 000 000 + minor·1 000 + patch: higher for every release, so installed apps update. */
fun versionCodeOf(version: String): Int {
    val (major, minor, patch) = version.substringBefore('-').split('.').map { it.toIntOrNull() ?: 0 }.plus(listOf(0, 0, 0)).take(3)
    require(minor < 1000 && patch < 1000) { "version $version doesn't fit the versionCode scheme" }
    return major * 1_000_000 + minor * 1_000 + patch
}

// Release signing: a keystore named by CEDAR_KEYSTORE (or android/keystore.properties). Without one,
// the release APK is left unsigned and build-apk.sh says so.
val keystoreProps = Properties().apply {
    rootDir.resolve("keystore.properties").takeIf { it.exists() }?.inputStream()?.use { load(it) }
}
fun signingValue(env: String, prop: String): String? = System.getenv(env)?.takeIf { it.isNotEmpty() } ?: keystoreProps.getProperty(prop)
val keystorePath = signingValue("CEDAR_KEYSTORE", "storeFile")

android {
    namespace = "dev.cedar.cedar"
    compileSdk = 35

    defaultConfig {
        applicationId = "dev.cedar.cedar"
        minSdk = 26
        targetSdk = 35
        versionName = cedarVersion
        versionCode = versionCodeOf(cedarVersion)
        buildConfigField("boolean", "HAS_FIREBASE", hasGoogleServices.toString())
    }

    signingConfigs {
        if (keystorePath != null) {
            create("release") {
                storeFile = file(keystorePath)
                storePassword = signingValue("CEDAR_KEYSTORE_PASSWORD", "storePassword")
                keyAlias = signingValue("CEDAR_KEY_ALIAS", "keyAlias")
                keyPassword = signingValue("CEDAR_KEY_PASSWORD", "keyPassword")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.findByName("release")
        }
        debug {
            // Same application id as the release, so one google-services.json covers both.
            versionNameSuffix = "-debug"
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    lint {
        abortOnError = true
        checkReleaseBuilds = false
        // Dependency updates are a decision, not a lint failure.
        disable += setOf("GradleDependency", "NewerVersionAvailable", "AndroidGradlePluginVersion", "OldTargetApi")
    }

    packaging {
        // Conscrypt's native library (see the dependencies) is most of the APK: compressed in it,
        // and left out for 32-bit x86, which only old emulators run (values aren't sealed there).
        jniLibs.useLegacyPackaging = true
        jniLibs.excludes += "lib/x86/libconscrypt_jni.so"
        resources.excludes += setOf("/META-INF/{AL2.0,LGPL2.1}", "META-INF/versions/9/OSGI-INF/MANIFEST.MF")
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
    }
}

dependencies {
    implementation(project(":core"))

    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    // Per-app language: AppCompatDelegate.setApplicationLocales, stored by AppCompat before Android 13.
    implementation(libs.androidx.appcompat)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.lifecycle.viewmodel.compose)
    implementation(libs.androidx.lifecycle.process)
    // The QR scanner brings an old Fragment; the ActivityResult APIs need 1.3 or newer.
    implementation(libs.androidx.fragment)
    // Unlocking a locked Cedar with a fingerprint or a face (storage/DeviceUnlock.kt).
    implementation(libs.androidx.biometric)
    // ML-KEM, to seal credentials to the server's key before they are sent (core's Sealing.kt).
    implementation(libs.conscrypt.android)
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.foundation)
    implementation(libs.compose.material3)
    implementation(libs.compose.material.icons)
    implementation(libs.compose.ui.tooling.preview)
    implementation(libs.kotlinx.coroutines.android)

    implementation(libs.coil.compose)
    implementation(libs.osmdroid)
    implementation(libs.zxing.embedded)
    implementation(libs.unifiedpush.connector)
    implementation(platform(libs.firebase.bom))
    implementation(libs.firebase.messaging)
    implementation(libs.play.services.base)
}
