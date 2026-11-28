package org.tabula.mobile

import android.app.Application
import android.content.Context

class TabulaApp : Application() {
  /** 처음 쓸 때 libtabula_mobile.so를 로드하고 코어를 만듦. */
  val link: Link by lazy { Link(this) }

  override fun onCreate() {
    super.onCreate()
    // Shizuku가 켜져 있으면 shell 권한 주입기를 띄워서 코어에 넘김 (노트북 adb 없이 UC)
    ShizukuBridge.init(link)
  }
}

val Context.link: Link
  get() = (applicationContext as TabulaApp).link
