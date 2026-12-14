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
