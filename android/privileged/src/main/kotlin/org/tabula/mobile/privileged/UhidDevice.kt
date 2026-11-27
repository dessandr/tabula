package org.tabula.mobile.privileged

import android.system.Os
import android.system.OsConstants
import java.io.Closeable
import java.io.FileDescriptor
import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * `/dev/uhid` 가상 HID 장치 하나. shell 권한이 있어야 열림.
 *
 * 커널 구조체(`linux/uhid.h`, packed, 리틀엔디언)를 직접 씀. 장치는 fd 하나당 하나이고
 * fd를 닫으면 커널이 장치를 지움.
 */
class UhidDevice(name: String, descriptor: ByteArray) : Closeable {
  private val fd: FileDescriptor = Os.open("/dev/uhid", OsConstants.O_RDWR or OsConstants.O_CLOEXEC, 0)

  init {
    require(descriptor.size <= HID_MAX_DESCRIPTOR_SIZE) { "descriptor too large" }
    val b = event(UHID_CREATE2, CREATE2_SIZE)
    b.put(name.toByteArray().copyOf(127).copyOf(128)) // name[128], NUL로 끝남
    b.put(ByteArray(64)) // phys
    b.put(ByteArray(64)) // uniq
    b.putShort(descriptor.size.toShort()) // rd_size
    // USB 버스로 만들어야 안드가 "외부(실물) 키보드·마우스"로 다룸
    b.putShort(BUS_USB.toShort())
    b.putInt(0) // vendor
    b.putInt(0) // product
    b.putInt(0) // version
    b.putInt(0) // country
    b.put(descriptor)
    write(b)
  }

  /** 입력 리포트 하나를 보냄. */
  fun input(report: ByteArray) {
    require(report.size <= UHID_DATA_MAX) { "report too large" }
    val b = event(UHID_INPUT2, 2 + report.size)
    b.putShort(report.size.toShort())
    b.put(report)
    write(b)
  }

  override fun close() {
    runCatching { write(event(UHID_DESTROY, 0)) }
    runCatching { Os.close(fd) }
  }

  private fun event(type: Int, payload: Int): ByteBuffer =
    ByteBuffer.allocate(4 + payload).order(ByteOrder.LITTLE_ENDIAN).apply { putInt(type) }

  private fun write(b: ByteBuffer) {
    val bytes = b.array()
    var off = 0
    while (off < bytes.size) off += Os.write(fd, bytes, off, bytes.size - off)
  }

  private companion object {
    const val UHID_DESTROY = 1
    const val UHID_CREATE2 = 11
    const val UHID_INPUT2 = 12
    const val BUS_USB = 0x03
    const val HID_MAX_DESCRIPTOR_SIZE = 4096
    const val UHID_DATA_MAX = 4096
    // name 128 + phys 64 + uniq 64 + rd_size 2 + bus 2 + vendor/product/version/country 4×4 + rd_data 4096
    const val CREATE2_SIZE = 128 + 64 + 64 + 2 + 2 + 16 + HID_MAX_DESCRIPTOR_SIZE
  }
}
