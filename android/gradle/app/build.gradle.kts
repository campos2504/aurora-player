// Spike: empacota a libaurora.so (cargo-ndk → src/main/jniLibs) com a NativeActivity do gpui-mobile.
// As classes do Aurora (src/main/java: Activity, serviço de mídia, ponte JNI) entram normalmente;
// as classes Java do gpui-mobile são compiladas a partir do checkout do crate (o `build.sh`
// descobre o caminho via `cargo metadata` e passa `-PgpuiMobileSrc=<crate>/src`).

plugins {
    id("com.android.application")
}

val gpuiMobileSrc: String = (project.findProperty("gpuiMobileSrc") as String?)
    ?: error("defina -PgpuiMobileSrc=<checkout do gpui-mobile>/src (use android/build.sh)")

android {
    namespace = "dev.aurora.player"
    // A media3 exige compilar contra o SDK 36; o comportamento segue o targetSdk.
    compileSdk = 36

    defaultConfig {
        applicationId = "dev.aurora.player"
        minSdk = 26
        targetSdk = 34
        versionCode = 1
        versionName = "0.1.0-spike"
        ndk {
            abiFilters += listOf("arm64-v8a")
        }
        manifestPlaceholders["nativeLibraryName"] = "aurora"
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            // Spike: assina com a chave de debug para instalar direto.
            signingConfig = signingConfigs.getByName("debug")
        }
        debug {
            isDebuggable = true
            isJniDebuggable = true
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }

    sourceSets {
        getByName("main") {
            jniLibs.srcDirs("src/main/jniLibs")
            val crateSrc = file(gpuiMobileSrc)
            java.srcDir(File(crateSrc, "android/java"))
            File(crateSrc, "packages")
                .listFiles { dir -> File(dir, "java").isDirectory }
                ?.sortedBy { it.name }
                ?.forEach { java.srcDir(File(it, "java")) }
        }
    }

    lint {
        abortOnError = false
        checkReleaseBuilds = false
    }
}

dependencies {
    // Exigidas pelas classes Java do gpui-mobile (notificações, splash, biometria, MediaSession).
    implementation("androidx.core:core:1.12.0")
    implementation("androidx.core:core-splashscreen:1.0.1")
    implementation("androidx.biometric:biometric:1.1.0")
    implementation("androidx.media:media:1.7.1")
    // MediaSession do Aurora (serviço em primeiro plano, notificação, tela de bloqueio).
    implementation("androidx.media3:media3-session:1.11.1")
}
