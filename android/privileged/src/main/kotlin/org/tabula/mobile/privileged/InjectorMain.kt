package org.tabula.mobile.privileged

import android.content.Context
import java.io.DataInputStream
import java.io.EOFException
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.security.MessageDigest
import java.security.SecureRandom
import kotlin.system.exitProcess

/**
 * shell 권한 입력 주입기. 받은 HID 리포트를 가상 마우스·키보드(`/dev/uhid`)에 씀.
 *
 * 127.0.0.1의 빈 포트에서 기다리고, 태블릿 앱(Rust 코어)이 접속해서 토큰부터 보냄.
 * 토큰을 모르는 다른 앱은 못 씀. 한 번에 한 접속만 받고, 접속이 끊기면 만든 장치를 다 지움.
 * 띄우는 길은 둘이고 코드는 같음 (설계 결정 1):
 * - Shizuku(메인): 앱이 [InjectorUserService]를 띄우고 포트·토큰을 받아 코어에 넘김
 * - 노트북 adb(백업): [InjectorMain]이 포트·토큰을 표준출력에 찍고, 노트북이 QUIC으로 알려줌
 *
 * 프레임: `[종류 u8][길이 u16 BE][내용]`
 * - 1 CREATE  `[id u8][이름 길이 u8][이름 UTF-8][HID 디스크립터]`
 * - 2 INPUT   `[id u8][HID 리포트]`
 * - 3 DESTROY `[id u8]`
 */
class InjectorServer {
  val token: String = ByteArray(16).also { SecureRandom().nextBytes(it) }.joinToString("") { "%02x".format(it) }
  // getLoopbackAddress()는 안드에서 IPv6 ::1을 줘서, 127.0.0.1로 붙는 앱이 거부당함. IPv4로 못박음
  private val server = ServerSocket(0, 1, InetAddress.getByAddress(byteArrayOf(127, 0, 0, 1)))
  val port: Int
    get() = server.localPort

  /** 접속을 계속 받음 (돌아오지 않음). */
  fun serveForever() {
    log("listening on 127.0.0.1:$port")
    while (true) {
      val sock = server.accept()
      log("client connected")
      try {
        serve(sock)
      } catch (e: EOFException) {
        log("client closed")
      } catch (e: Exception) {
        log("client error: $e")
      } finally {
        runCatching { sock.close() }
      }
    }
  }

  fun startInBackground(): InjectorServer = apply {
    Thread(::serveForever, "tabula-injector").apply { isDaemon = true }.start()
  }

  private fun serve(sock: Socket) {
    sock.tcpNoDelay = true
    val input = DataInputStream(sock.getInputStream().buffered())
    if (!MessageDigest.isEqual(readLine(input).toByteArray(), token.toByteArray())) {
      log("bad token, dropping client")
      return
    }
    val devices = HashMap<Int, UhidDevice>()
    try {
      while (true) {
        val kind = input.readUnsignedByte()
        val body = ByteArray(input.readUnsignedShort()).also { input.readFully(it) }
        if (body.isEmpty()) continue
        val id = body[0].toInt() and 0xff
        when (kind) {
          CREATE -> {
            val nameLen = body[1].toInt() and 0xff
            val name = String(body, 2, nameLen)
            val descriptor = body.copyOfRange(2 + nameLen, body.size)
            devices.remove(id)?.close()
            devices[id] = UhidDevice(name, descriptor)
            log("created #$id '$name' (${descriptor.size}B descriptor)")
          }
          INPUT -> devices[id]?.input(body.copyOfRange(1, body.size))
          DESTROY -> devices.remove(id)?.close()
          else -> log("unknown frame $kind")
        }
      }
    } finally {
      devices.values.forEach { it.close() }
      if (devices.isNotEmpty()) log("removed ${devices.size} device(s)")
    }
  }

  /** 토큰 한 줄 (최대 64자) */
  private fun readLine(input: DataInputStream): String {
    val sb = StringBuilder()
    while (sb.length < 64) {
      val c = input.readUnsignedByte()
      if (c == '\n'.code) break
      sb.append(c.toChar())
    }
    return sb.toString()
  }

  private companion object {
    const val CREATE = 1
    const val INPUT = 2
    const val DESTROY = 3
  }
}

/**
 * 노트북이 adb로 띄우는 진입점 (백업 경로):
 * ```text
 * adb shell CLASSPATH=$(pm path org.tabula.mobile | cut -d: -f2) \
 *   app_process / org.tabula.mobile.privileged.InjectorMain
 * ```
 * 표준출력 첫 줄에 `TABULA_INJECTOR <포트> <토큰>`을 찍음.
 */
object InjectorMain {
  @JvmStatic
  fun main(args: Array<String>) {
    val server = InjectorServer()
    println("TABULA_INJECTOR ${server.port} ${server.token}")
    System.out.flush()
    // 띄운 쪽(노트북의 adb)이 사라지면 표준입력이 닫힘 → 같이 끝냄 (고아로 남지 않게)
    Thread {
        runCatching { while (System.`in`.read() >= 0) Unit }
        log("stdin closed, exiting")
        exitProcess(0)
      }
      .apply { isDaemon = true }
      .start()
    server.serveForever()
  }
}

/**
 * Shizuku가 shell 권한 프로세스에서 띄우는 서비스 (메인 경로). 앱이 `start()`로 포트·토큰을 받음.
 * 앱이 사라지면 Shizuku가 `destroy()`를 불러서 프로세스째 끝냄 (만든 장치도 사라짐).
 */
class InjectorUserService() : IInjectorService.Stub() {
  /** Shizuku 13은 Context를 받는 생성자를 먼저 찾음 */
  @Suppress("UNUSED_PARAMETER")
  constructor(context: Context) : this()

  private val server by lazy { InjectorServer().startInBackground() }

  override fun start(): String = "${server.port} ${server.token}"

  override fun destroy() {
    log("destroyed by Shizuku")
    exitProcess(0)
  }
}

internal fun log(msg: String) {
  System.err.println("tabula-injector: $msg")
}
