import java.util.Properties

plugins {
    id("com.android.application")
}

val ndkVer = "26.3.11579264"
val sdkDir: String = run {
    val props = Properties()
    rootProject.file("local.properties").takeIf { it.exists() }?.reader()?.use { props.load(it) }
    props.getProperty("sdk.dir") ?: System.getenv("ANDROID_HOME") ?: error("sdk.dir is not set")
}
val ndkDir = System.getenv("ANDROID_NDK_HOME") ?: "$sdkDir/ndk/$ndkVer"

// Cloud OAuth client ids/secrets: environment, or android/cloud-keys.properties (not committed).
val cloudKeys: Map<String, String> = run {
    val props = Properties()
    rootProject.file("cloud-keys.properties").takeIf { it.exists() }?.reader()?.use { props.load(it) }
    val names = listOf("DROPBOX", "GOOGLE", "ONEDRIVE", "YANDEX", "BOX").flatMap { listOf("RAXEL_${it}_ID", "RAXEL_${it}_SECRET") }
    names.mapNotNull { k -> (System.getenv(k) ?: props.getProperty(k))?.takeIf { it.isNotBlank() }?.let { k to it } }.toMap()
}

android {
    namespace = "app.raxel"
    compileSdk = 36
    ndkVersion = ndkVer

    defaultConfig {
        applicationId = "app.raxel"
        minSdk = 26
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
        ndk {
            abiFilters += listOf("arm64-v8a", "armeabi-v7a", "x86_64")
        }
        // Google OAuth redirects to the reversed client id scheme.
        val googleId = cloudKeys["RAXEL_GOOGLE_ID"].orEmpty().removeSuffix(".apps.googleusercontent.com")
        manifestPlaceholders["googleScheme"] =
            if (googleId.isEmpty()) "app.raxel.google" else "com.googleusercontent.apps.$googleId"
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.getByName("debug")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    packaging {
        jniLibs.useLegacyPackaging = false
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
    }
}

dependencies {
    implementation("androidx.appcompat:appcompat:1.7.1")
    implementation("androidx.core:core-ktx:1.17.0")
    implementation("androidx.games:games-activity:4.4.0")
    implementation("androidx.media3:media3-exoplayer:1.11.1")
    implementation("androidx.media3:media3-exoplayer-hls:1.11.1")
    implementation("androidx.media3:media3-exoplayer-dash:1.11.1")
    // Wireless debugging client (pairing + ADB over TLS) for Android/data and Android/obb.
    implementation("com.github.MuntashirAkon:libadb-android:3.1.1")
    implementation("org.conscrypt:conscrypt-android:2.5.3")
    implementation("org.bouncycastle:bcpkix-jdk15to18:1.81")
}

// Builds libraxel.so for every ABI with cargo-ndk before the Android build.
val rustRoot = rootProject.projectDir.parentFile
val jniLibsDir = layout.projectDirectory.dir("src/main/jniLibs")

fun registerCargo(name: String, release: Boolean) = tasks.register<Exec>(name) {
    workingDir = rustRoot
    environment("ANDROID_NDK_HOME", ndkDir)
    cloudKeys.forEach { (k, v) -> environment(k, v) }
    val args = mutableListOf(
        "cargo", "ndk",
        "-t", "arm64-v8a", "-t", "armeabi-v7a", "-t", "x86_64",
        "--platform", "26",
        "-o", jniLibsDir.asFile.absolutePath,
        "build", "-p", "raxel-app", "--lib",
    )
    args += listOf("--profile", if (release) "release" else "android-dev")
    commandLine(args)
}

val cargoDebug = registerCargo("cargoBuildDebug", release = false)
val cargoRelease = registerCargo("cargoBuildRelease", release = true)

tasks.configureEach {
    when (name) {
        "mergeDebugJniLibFolders" -> dependsOn(cargoDebug)
        "mergeReleaseJniLibFolders" -> dependsOn(cargoRelease)
    }
}
