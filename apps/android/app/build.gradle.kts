plugins {
    id("com.android.application") version "9.5.3"
    id("org.jetbrains.kotlin.plugin.compose") version "2.5.0"
}

dependencyLocking {
    lockAllConfigurations()
}

val repository = rootDir.resolve("../..")
val nativeOutput = layout.buildDirectory.dir("generated/cinlum")
val noticeOutput = layout.buildDirectory.dir("generated/notices")
val abis = providers.gradleProperty("cinlumAbis").orElse("arm64-v8a,x86_64").get()

android {
    val releaseStore = System.getenv("CINLUM_ANDROID_KEYSTORE")
    if (!releaseStore.isNullOrBlank()) {
        val password = System.getenv("CINLUM_ANDROID_STORE_PASSWORD")
        val alias = System.getenv("CINLUM_ANDROID_KEY_ALIAS")
        val keyPassword = System.getenv("CINLUM_ANDROID_KEY_PASSWORD")
        if (password.isNullOrBlank() || alias.isNullOrBlank() || keyPassword.isNullOrBlank()) {
            // AGP may skip signing entirely for an incomplete config. Fail before
            // packaging either artifact, without blocking sync, lint or debug.
            val validateReleaseCredentials = tasks.register("validateReleaseCredentials") {
                doLast {
                    throw GradleException(
                        "CINLUM_ANDROID_KEYSTORE requires nonblank CINLUM_ANDROID_STORE_PASSWORD, " +
                            "CINLUM_ANDROID_KEY_ALIAS and CINLUM_ANDROID_KEY_PASSWORD."
                    )
                }
            }
            tasks.configureEach {
                if (name == "packageRelease" || name == "packageReleaseBundle") {
                    dependsOn(validateReleaseCredentials)
                }
            }
        } else {
            buildTypes.getByName("release") {
                signingConfig = signingConfigs.create("release") {
                    storeFile = file(releaseStore)
                    storePassword = password
                    this.keyAlias = alias
                    this.keyPassword = keyPassword
                }
            }
        }
    }
    namespace = "com.cinlum.android"
    compileSdk {
        version = release(37) {
            minorApiLevel = 1
        }
    }
    ndkVersion = "28.2.13676358"
    defaultConfig {
        applicationId = "com.cinlum.android"
        minSdk = 33
        targetSdk = 37
        versionCode = 1
        versionName = "1.0.0"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        ndk.abiFilters += abis.split(",")
    }
    buildFeatures { compose = true }
    sourceSets["main"].apply {
        kotlin.directories.add(nativeOutput.get().dir("kotlin").asFile.absolutePath)
        jniLibs.directories.add(nativeOutput.get().dir("jniLibs").asFile.absolutePath)
        res.directories.add(repository.resolve("assets/typography/res").absolutePath)
        assets.directories.add(repository.resolve("assets/typography/licenses").absolutePath)
        assets.directories.add(noticeOutput.get().asFile.absolutePath)
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

// Finder-launched Android Studio does not inherit the login shell's rustup PATH.
fun Exec.includeRustup() {
    val home = System.getenv("CARGO_HOME") ?: "${System.getProperty("user.home")}/.cargo"
    environment("PATH", "${System.getenv("PATH")}${File.pathSeparator}$home/bin")
}

val buildCore = tasks.register<Exec>("buildCore") {
    includeRustup()
    val script = repository.resolve("scripts/android-core.sh")
    inputs.files(script, repository.resolve("Cargo.lock"), repository.resolve("Cargo.toml"))
    inputs.file(repository.resolve("rust-toolchain.toml"))
    inputs.property("rustToolchain", providers.environmentVariable("RUSTUP_TOOLCHAIN").orElse(""))
    inputs.dir(repository.resolve("crates/cinlum-core"))
    inputs.dir(repository.resolve("crates/uniffi-bindgen"))
    inputs.property("abis", abis)
    inputs.property("ndk", android.ndkVersion!!)
    outputs.dir(nativeOutput)
    val sdk = androidComponents.sdkComponents.sdkDirectory
    commandLine("bash", script, nativeOutput.get().asFile, sdk.get().asFile, android.ndkVersion, abis)
}
tasks.named("preBuild") { dependsOn(buildCore) }

val prepareNotices = tasks.register<Sync>("prepareNotices") {
    from(repository) {
        include("LICENSE", "COPYRIGHT", "CREDITS.md", "THIRD_PARTY_NOTICES.md", "TRADEMARKS.md", "licenses/**")
    }
    from(repository.resolve("assets")) {
        include("shaders/anime4k/*.glsl", "shaders/artcnn/ArtCNN_C4F16.glsl", "shaders/nvscaler/NVScaler.glsl")
    }
    into(noticeOutput)
}
tasks.named("preBuild") { dependsOn(prepareNotices) }

val verifierVersion = repository.resolve("Cargo.lock").readText()
    .substringAfter("name = \"rustls-platform-verifier-android\"\nversion = \"").substringBefore('"')

dependencies {
    implementation("org.rustls:rustls-platform-verifier:$verifierVersion")
    implementation("net.java.dev.jna:jna:5.19.1@aar")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.11.0")
    implementation("androidx.activity:activity-compose:1.13.1")
    implementation("androidx.lifecycle:lifecycle-viewmodel-ktx:2.11.1")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.11.1")
    implementation(platform("androidx.compose:compose-bom:2026.12.00"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-core")
    implementation("io.coil-kt.coil3:coil-compose:3.7.0")
    implementation("io.coil-kt.coil3:coil-network-okhttp:3.7.0")
    implementation("com.google.zxing:core:3.6.0")
    implementation("androidx.media3:media3-exoplayer:1.11.2")
    implementation("androidx.media3:media3-exoplayer-hls:1.11.2")
    implementation("androidx.media3:media3-datasource-okhttp:1.11.2")
    implementation("com.squareup.okhttp3:okhttp:5.5.1")
    implementation("androidx.media3:media3-ui:1.11.2")
    implementation("androidx.media3:media3-session:1.11.2")
    implementation("androidx.media3:media3-effect:1.11.2")
    constraints {
        implementation("com.google.guava:guava:33.8.0-android") {
            because("Fix GHSA-xxph-c9ww-hj94 in Media3's transitive Guava dependency")
        }
    }
    testImplementation("junit:junit:4.13.2")
    testRuntimeOnly("net.java.dev.jna:jna:5.19.1@jar")
    androidTestImplementation(platform("androidx.compose:compose-bom:2026.12.00"))
    androidTestImplementation("androidx.compose.ui:ui-test-junit4")
    androidTestImplementation("androidx.test.ext:junit:1.3.0")
    androidTestImplementation("androidx.test:runner:1.7.0")
}

// Exercise the generated bindings and real SQLite/profile logic on the host JVM.
val hostCore = tasks.register<Exec>("hostCore") {
    includeRustup()
    workingDir(repository)
    commandLine("cargo", "build", "--locked", "--profile", "ci", "-p", "cinlum-core")
}
tasks.withType<Test>().configureEach {
    dependsOn(hostCore)
    jvmArgs("--enable-native-access=ALL-UNNAMED")
    val target = repository.resolve(System.getenv("CARGO_TARGET_DIR") ?: "target").absolutePath
    inputs.file("$target/ci/${System.mapLibraryName("cinlum_core")}").withPropertyName("hostCoreLibrary")
    systemProperty("jna.library.path", "$target/ci")
}
