import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

// Версию передаёт сборка релиза: -PversionName=0.2.0 -PversionCode=12.
// Иначе берём её из Cargo.toml в корне репозитория с пометкой «-dev».
val cargoVersion = rootDir.parentFile.resolve("Cargo.toml").takeIf { it.exists() }?.readText()
    ?.let { Regex("""\[workspace\.package\][^\[]*?version\s*=\s*"([^"]+)"""").find(it)?.groupValues?.get(1) }
    ?: "0.0.0"
val appVersionName = (project.findProperty("versionName") as String?) ?: "$cargoVersion-dev"
val appVersionCode = (project.findProperty("versionCode") as String?)?.toIntOrNull() ?: 1
// Постоянный ключ подписи (из секретов GitHub); без него — отладочный.
val releaseKeystore = System.getenv("ANDROID_KEYSTORE_FILE")

android {
    namespace = "com.jview.app"
    compileSdk = 35

    defaultConfig {
        applicationId = "com.jview.app"
        minSdk = 21
        targetSdk = 35
        versionCode = appVersionCode
        versionName = appVersionName
    }

    signingConfigs {
        if (releaseKeystore != null) {
            create("release") {
                storeFile = file(releaseKeystore)
                storePassword = System.getenv("ANDROID_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("ANDROID_KEY_ALIAS")
                keyPassword = System.getenv("ANDROID_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.getByName(if (releaseKeystore != null) "release" else "debug")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions {
        jvmTarget = "17"
    }

    packaging {
        // Сжимаем .so внутри APK — так APK меньше.
        jniLibs.useLegacyPackaging = true
    }

    lint {
        checkReleaseBuilds = false
        abortOnError = false
    }
}

// ---------------------------------------------------------------------------
// Ядро на Rust (libjview_jni.so) собирается автоматически перед каждой сборкой
// APK (cargo-ndk). В CI оно собирается отдельно, там передаётся -PskipRust.
// ---------------------------------------------------------------------------
val rustAbis = listOf("arm64-v8a", "armeabi-v7a", "x86_64")

fun findNdk(): String? {
    System.getenv("ANDROID_NDK_HOME")?.takeIf { File(it).isDirectory }?.let { return it }
    val props = Properties()
    rootDir.resolve("local.properties").takeIf { it.exists() }?.inputStream()?.use { props.load(it) }
    val sdk = props.getProperty("sdk.dir") ?: System.getenv("ANDROID_HOME") ?: System.getenv("ANDROID_SDK_ROOT") ?: return null
    val versions = File(sdk, "ndk").listFiles()?.filter { it.isDirectory } ?: return null
    fun key(f: File) = f.name.split('.').map { it.toIntOrNull() ?: 0 }
    return versions.maxWithOrNull { a, b ->
        val ka = key(a)
        val kb = key(b)
        (0 until maxOf(ka.size, kb.size)).map { (ka.getOrElse(it) { 0 }).compareTo(kb.getOrElse(it) { 0 }) }.firstOrNull { it != 0 } ?: 0
    }?.absolutePath
}

val buildRust = tasks.register<Exec>("buildRust") {
    group = "build"
    description = "Собирает ядро на Rust (libjview_jni.so) через cargo-ndk"
    onlyIf { !project.hasProperty("skipRust") }
    workingDir = rootDir.parentFile
    val args = mutableListOf("cargo", "ndk")
    rustAbis.forEach { args += listOf("-t", it) }
    args += listOf("-o", "android/app/src/main/jniLibs", "build", "--release", "-p", "jview-android")
    commandLine(args)
    doFirst {
        val ndk = findNdk() ?: throw GradleException(
            "Не найден Android NDK. Android Studio → Settings → Languages & Frameworks → Android SDK → " +
                "SDK Tools → отметить «NDK (Side by side)» → OK."
        )
        environment("ANDROID_NDK_HOME", ndk)
        val ok = try {
            ProcessBuilder("cargo", "ndk", "--version").redirectErrorStream(true).start().waitFor() == 0
        } catch (e: Exception) {
            false
        }
        if (!ok) throw GradleException(
            "Не найден cargo-ndk (или сам Rust). Один раз запустите android\\build-native.cmd " +
                "(или: cargo install cargo-ndk и rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android), " +
                "затем перезапустите Android Studio."
        )
        logger.lifecycle("Сборка ядра Rust для ${rustAbis.joinToString()} (NDK: $ndk)")
    }
}

tasks.named("preBuild") { dependsOn(buildRust) }
