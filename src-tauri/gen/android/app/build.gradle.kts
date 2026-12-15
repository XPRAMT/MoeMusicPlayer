import java.util.Properties
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("rust")
}

val tauriProperties = Properties().apply {
    val propFile = file("tauri.properties")
    if (propFile.exists()) {
        propFile.inputStream().use { load(it) }
    }
}

android {
    compileSdk = 37
    namespace = "com.moemusicplayer.app"
    defaultConfig {
        manifestPlaceholders["usesCleartextTraffic"] = "false"
        applicationId = "com.moemusicplayer.app"
        minSdk = 24
        targetSdk = 37
        versionCode = tauriProperties.getProperty("tauri.android.versionCode", "1").toInt()
        versionName = tauriProperties.getProperty("tauri.android.versionName", "1.0")
        // WebView remote debugging (Chrome DevTools Protocol). scripts/build-android-release.ps1 sets
        // MOE_ANDROID_WEBVIEW_DEBUGGING=1 for -Fast and -Debuggable and 0 for the full release build (another app on the
        // phone could otherwise inspect the WebView). Absent or anything but "1" means off. MainActivity reads it.
        val webViewDebugging = providers.environmentVariable("MOE_ANDROID_WEBVIEW_DEBUGGING").orNull == "1"
        buildConfigField("boolean", "WEBVIEW_DEBUGGING", webViewDebugging.toString())
    }
    // The release key comes from the environment (scripts/build-android-release.ps1 sets it); nothing secret is stored in
    // the repository. Without it the release build falls back to the debug key, so anyone can still build.
    signingConfigs {
        val releaseKeystore = System.getenv("MOE_ANDROID_KEYSTORE")
        if (!releaseKeystore.isNullOrBlank()) {
            create("moeRelease") {
                storeFile = file(releaseKeystore)
                storePassword = System.getenv("MOE_ANDROID_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("MOE_ANDROID_KEY_ALIAS")
                keyPassword = System.getenv("MOE_ANDROID_KEY_PASSWORD") ?: System.getenv("MOE_ANDROID_KEYSTORE_PASSWORD")
            }
        }
    }
    buildTypes {
        getByName("debug") {
            // The same key as the release builds when the environment provides one, the debug key otherwise.
            signingConfig = signingConfigs.findByName("moeRelease") ?: signingConfigs.getByName("debug")
            manifestPlaceholders["usesCleartextTraffic"] = "true"
            isDebuggable = true
            isJniDebuggable = true
            isMinifyEnabled = false
            packaging {
                jniLibs.keepDebugSymbols.add("*/arm64-v8a/*.so")
                jniLibs.keepDebugSymbols.add("*/armeabi-v7a/*.so")
                jniLibs.keepDebugSymbols.add("*/x86/*.so")
                jniLibs.keepDebugSymbols.add("*/x86_64/*.so")
            }
        }
        getByName("release") {
            // The release key when the environment provides one (ADR 0023), the debug key otherwise.
            signingConfig = signingConfigs.findByName("moeRelease") ?: signingConfigs.getByName("debug")
            optimization {
               enable = true
            }
            proguardFiles(
                *fileTree(".") {
                  include("**/*.pro")
                  exclude("build/**")
                }.files.toTypedArray()
            )
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }
    buildFeatures {
        buildConfig = true
    }
}

kotlin {
    compilerOptions {
        jvmTarget = JvmTarget.JVM_1_8
    }
}

rust {
    rootDirRel = "../../../"
}

dependencies {
    implementation("androidx.webkit:webkit:1.14.0")
    implementation("androidx.appcompat:appcompat:1.7.1")
    implementation("androidx.activity:activity-ktx:1.10.1")
    implementation("com.google.android.material:material:1.12.0")
    implementation("androidx.lifecycle:lifecycle-process:2.10.0")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.1.4")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.5.0")
}

apply(from = file("tauri.build.gradle.kts"))
