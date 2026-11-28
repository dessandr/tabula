import javax.inject.Inject
import org.gradle.process.ExecOperations

plugins {
  alias(libs.plugins.android.application)
  alias(libs.plugins.compose.compiler)
}

android {
  namespace = "org.tabula.mobile"
  // Compose 1.13이 37.1 이상을 요구함 (SDK 패키지: platforms/android-37.2)
  compileSdk { version = release(37) { minorApiLevel = 2 } }
  defaultConfig {
    applicationId = "org.tabula.mobile"
    minSdk = 30 // scripts/build-android-core.sh의 MIN_SDK와 맞춤
    targetSdk = 37
    versionCode = 1
    versionName = "0.1.0"
    ndk { abiFilters += "arm64-v8a" } // build-android-core.sh의 ABIS와 맞춤
  }
  buildTypes { release { isMinifyEnabled = false } }
  compileOptions {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
  }
  buildFeatures {
    compose = true
    buildConfig = true
  }
  packaging { resources { excludes += "/META-INF/{AL2.0,LGPL2.1}" } }
}

kotlin { jvmToolchain(17) }

// ───── Rust 코어(tabula-mobile): .so와 Kotlin 바인딩을 변형마다 만들어서 소스로 붙임 ─────

/** scripts/build-android-core.sh를 부름. cargo가 증분 빌드라 두 번째부턴 금방 끝남. */
abstract class RustCoreTask : DefaultTask() {
  @get:InputFile @get:PathSensitive(PathSensitivity.RELATIVE) abstract val script: RegularFileProperty

  @get:InputFiles @get:PathSensitive(PathSensitivity.RELATIVE)
  abstract val rustSources: ConfigurableFileCollection

  @get:OutputDirectory abstract val jniLibs: DirectoryProperty

  @get:OutputDirectory abstract val kotlinOut: DirectoryProperty

  @get:Inject abstract val exec: ExecOperations

  @TaskAction
  fun build() {
    exec.exec {
      commandLine(
        script.get().asFile.absolutePath,
        jniLibs.get().asFile.absolutePath,
        kotlinOut.get().asFile.absolutePath,
      )
    }
  }
}

val repoRoot: File = rootDir.parentFile

androidComponents {
  onVariants { variant ->
    val task =
      tasks.register<RustCoreTask>("buildRustCore${variant.name.replaceFirstChar { it.uppercase() }}") {
        description = "tabula-mobile 크로스컴파일 + uniffi Kotlin 바인딩 생성"
        script.set(repoRoot.resolve("scripts/build-android-core.sh"))
        rustSources.from(
          fileTree(repoRoot.resolve("crates")) { include("**/*.rs", "**/Cargo.toml", "**/uniffi.toml") },
          repoRoot.resolve("Cargo.toml"),
          repoRoot.resolve("Cargo.lock"),
        )
      }
    variant.sources.jniLibs?.addGeneratedSourceDirectory(task, RustCoreTask::jniLibs)
    variant.sources.kotlin?.addGeneratedSourceDirectory(task, RustCoreTask::kotlinOut)
  }
}

dependencies {
  // shell 권한 입력 주입기. 같은 APK에 들어가야 app_process로 띄울 수 있음
  implementation(project(":privileged"))
  implementation(platform(libs.compose.bom))
  implementation(libs.androidx.core.ktx)
  implementation(libs.androidx.activity.compose)
  implementation(libs.androidx.fragment)
  implementation(libs.androidx.lifecycle.runtime.compose)
  implementation(libs.compose.ui)
  implementation(libs.compose.ui.tooling.preview)
  implementation(libs.compose.material3)
  debugImplementation(libs.compose.ui.tooling)

  // uniffi 바인딩은 JNA로 .so를 부름. 안드에선 aar(네이티브 libjnidispatch 포함)를 써야 함
  implementation(variantOf(libs.jna) { artifactType("aar") })
  // Shizuku로 shell 권한 주입기를 띄움 (노트북 adb 없이)
  implementation(libs.shizuku.api)
  implementation(libs.shizuku.provider)
  // QR 스캔 (Google Play 서비스 스캐너 UI라 카메라 권한이 필요 없음)
  implementation(libs.play.services.code.scanner)
}
