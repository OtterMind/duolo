plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.compose)
}

// 推送通知（FCM）的配置：带项目信息，不提交。按顺序找 app/google-services.json（从 Firebase 控制台下载）、
// 环境变量 FIREBASE_APP_ID / FIREBASE_API_KEY / FIREBASE_PROJECT_ID / FIREBASE_SENDER_ID。都没有时照常打包，只是收不到推送。
// 不用 google-services 插件，免得没有这个文件时构建失败。
val firebase: Map<String, String> = run {
    val file = file("google-services.json")
    if (file.exists()) {
        @Suppress("UNCHECKED_CAST")
        val json = groovy.json.JsonSlurper().parse(file) as Map<String, Any?>
        val project = json["project_info"] as Map<String, Any?>
        val clients = json["client"] as List<Map<String, Any?>>
        val client = clients.firstOrNull {
            val info = it["client_info"] as Map<String, Any?>
            (info["android_client_info"] as Map<String, Any?>)["package_name"] == "io.duolo.app"
        }
        if (client != null) {
            val keys = client["api_key"] as List<Map<String, Any?>>
            return@run mapOf(
                "APP_ID" to ((client["client_info"] as Map<String, Any?>)["mobilesdk_app_id"] as String),
                "API_KEY" to (keys.firstOrNull()?.get("current_key") as String? ?: ""),
                "PROJECT_ID" to (project["project_id"] as String),
                "SENDER_ID" to (project["project_number"] as String),
            )
        }
    }
    listOf("APP_ID", "API_KEY", "PROJECT_ID", "SENDER_ID").associateWith { System.getenv("FIREBASE_$it").orEmpty() }
}

// 上架签名：发布流程用环境变量传入上传密钥（见 docs/release.md），没有时照常打不签名的包。
val uploadKeystore = System.getenv("DUOLO_UPLOAD_KEYSTORE")?.let(::file)?.takeIf { it.exists() }

android {
    namespace = "io.duolo.app"
    compileSdk = 36
    buildToolsVersion = "36.0.0"

    defaultConfig {
        applicationId = "io.duolo.app"
        minSdk = 26
        targetSdk = 36
        // 发布流程传入：每次上传的 versionCode 要比上次大，versionName 取版本标签。
        versionCode = System.getenv("DUOLO_VERSION_CODE")?.toIntOrNull() ?: 1
        versionName = System.getenv("DUOLO_VERSION_NAME") ?: "0.1.1"
        val publicUrl = providers.fileContents(rootProject.layout.projectDirectory.file("../../config/public-url.txt")).asText.get().trim()
        buildConfigField("String", "PUBLIC_URL", groovy.json.JsonOutput.toJson(publicUrl))
        for ((key, value) in firebase) buildConfigField("String", "FIREBASE_$key", "\"$value\"")
    }

    signingConfigs {
        if (uploadKeystore != null) {
            create("upload") {
                storeFile = uploadKeystore
                storePassword = System.getenv("DUOLO_UPLOAD_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("DUOLO_UPLOAD_KEY_ALIAS")
                keyPassword = System.getenv("DUOLO_UPLOAD_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfigs.findByName("upload")?.let { signingConfig = it }
        }
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    // Shared with the desktop and iOS: the texts (see phoneLocales), the terminal page and the licenses.
    sourceSets["main"].assets.srcDir(layout.buildDirectory.dir("sharedAssets"))
    sourceSets["main"].res.srcDir(layout.buildDirectory.dir("sharedRes"))

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    packaging {
        resources.excludes += listOf("META-INF/versions/**", "META-INF/*.kotlin_module")
        // Tables of Bouncy Castle's post-quantum signatures, 1.2 MB packed: the app only uses X25519, HKDF and ChaCha20.
        resources.excludes += "org/bouncycastle/pqc/**"
    }
}

kotlin { jvmToolchain(17) }

// locales/ is the one copy of every text Duolo shows: the app gets those it uses (mobile/scripts/phone-locales.mjs).
val phoneLocales by tasks.registering {
    val root = rootDir
    val locales = root.resolve("../../locales")
    val out = layout.buildDirectory.dir("phoneLocales")
    inputs.files(locales, root.resolve("app/src/main/kotlin"), root.resolve("core/src/main/kotlin"), root.resolve("../scripts/phone-locales.mjs"))
    outputs.dir(out)
    doLast {
        val windows = System.getProperty("os.name").startsWith("Windows")
        val run = if (windows) listOf("node", "phone-locales.mjs") else listOf("sh", "phone-locales.sh")
        val done = ProcessBuilder(run + listOf("android", out.get().asFile.path))
            .directory(root.resolve("../scripts")).redirectErrorStream(true).start()
        val said = done.inputStream.bufferedReader().readText().trim()
        if (done.waitFor() != 0) throw GradleException(said)
        logger.lifecycle(said)
    }
}
val sharedAssets by tasks.registering(Sync::class) {
    into(layout.buildDirectory.dir("sharedAssets"))
    from(phoneLocales) { into("locales") }
    // The terminal page (xterm.js), shared with iOS.
    from(rootDir.resolve("../terminal")) { into("terminal") }
    from(rootDir.resolve("../LICENSES.md"), rootDir.resolve("../fonts/OFL.txt"))
}
val sharedRes by tasks.registering(Sync::class) {
    into(layout.buildDirectory.dir("sharedRes"))
    from(rootDir.resolve("../fonts/MonaSans.ttf")) {
        into("font")
        rename { "mona_sans.ttf" }
    }
}
tasks.named("preBuild") { dependsOn(sharedAssets, sharedRes) }

dependencies {
    implementation(project(":core"))
    implementation(libs.coroutines.android)
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.foundation)
    implementation(libs.compose.material3)
    implementation(libs.activity.compose)
    implementation(libs.lifecycle.runtime)
    implementation(libs.lifecycle.process)
    implementation(libs.navigation.compose)
    implementation(libs.androidx.core)
    implementation(libs.zxing)
    implementation(libs.firebase.messaging)
    implementation(libs.fragment)
}
