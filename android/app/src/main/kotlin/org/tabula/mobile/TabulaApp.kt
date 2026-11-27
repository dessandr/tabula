package org.tabula.mobile

import android.app.Application
import android.content.Context

class TabulaApp : Application() {
  /** 처음 쓸 때 libtabula_mobile.so를 로드하고 코어를 만듦. */
  val link: Link by lazy { Link(this) }
}

val Context.link: Link
  get() = (applicationContext as TabulaApp).link
