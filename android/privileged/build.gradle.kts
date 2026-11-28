// shell 권한으로 도는 코드 (설계 결정 1). 노트북이 adb로 띄우든 Shizuku로 띄우든 같은 코드를 씀.
plugins { alias(libs.plugins.android.library) }

android {
  namespace = "org.tabula.mobile.privileged"
  compileSdk { version = release(37) { minorApiLevel = 2 } }
  defaultConfig { minSdk = 30 }
  // Shizuku 서비스와 앱이 주고받는 IInjectorService
  buildFeatures { aidl = true }
  compileOptions {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
  }
}

kotlin { jvmToolchain(17) }
