// SPDX-License-Identifier: GPL-3.0-or-later

package app.raxel

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Build
import io.github.muntashirakon.adb.AbsAdbConnectionManager
import io.github.muntashirakon.adb.AdbStream
import io.github.muntashirakon.adb.android.AdbMdns
import java.io.File
import java.math.BigInteger
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.PrivateKey
import java.security.cert.Certificate
import java.security.cert.CertificateFactory
import java.security.spec.PKCS8EncodedKeySpec
import java.util.Date
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/**
 * Shell access through the device's own Wireless debugging (ADB over TLS).
 * The shell user can read and write Android/data and Android/obb, which
 * Android 11+ hides from every app, including file managers with all-files access.
 */
object AdbShell {
    private const val CHANNEL = "adb"
    private const val NOTIFY_ID = 7301
    const val ACTION_CODE = "app.raxel.ADB_PAIR_CODE"
    const val KEY_CODE = "code"

    @Volatile var lastError: String = ""
        private set
    /** 0 idle, 1 waiting for the pairing code, 2 pairing / connecting. */
    @Volatile var pairingState: Int = 0
        private set

    private var manager: Manager? = null
    private val streams = ConcurrentHashMap<Int, AdbStream>()
    private val nextHandle = AtomicInteger(1)

    private class Manager(ctx: Context) : AbsAdbConnectionManager() {
        private val key: PrivateKey
        private val cert: Certificate

        init {
            setApi(Build.VERSION.SDK_INT)
            setTimeout(15, TimeUnit.SECONDS)
            val keyFile = File(ctx.filesDir, "adb/key.pk8")
            val certFile = File(ctx.filesDir, "adb/cert.der")
            if (keyFile.exists() && certFile.exists()) {
                key = KeyFactory.getInstance("RSA").generatePrivate(PKCS8EncodedKeySpec(keyFile.readBytes()))
                cert = CertificateFactory.getInstance("X.509").generateCertificate(certFile.inputStream())
            } else {
                val gen = KeyPairGenerator.getInstance("RSA")
                gen.initialize(2048)
                val kp = gen.generateKeyPair()
                val name = org.bouncycastle.asn1.x500.X500Name("CN=Raxel")
                val now = System.currentTimeMillis()
                val builder = org.bouncycastle.cert.jcajce.JcaX509v3CertificateBuilder(
                    name, BigInteger.valueOf(now), Date(now - 86_400_000L), Date(now + 30L * 365 * 86_400_000L),
                    name, kp.public,
                )
                val signer = org.bouncycastle.operator.jcajce.JcaContentSignerBuilder("SHA256withRSA").build(kp.private)
                val holder = builder.build(signer)
                key = kp.private
                cert = CertificateFactory.getInstance("X.509").generateCertificate(holder.encoded.inputStream())
                keyFile.parentFile?.mkdirs()
                keyFile.writeBytes(key.encoded)
                certFile.writeBytes(cert.encoded)
            }
        }

        override fun getPrivateKey(): PrivateKey = key
        override fun getCertificate(): Certificate = cert
        override fun getDeviceName(): String = "Raxel@" + Build.MODEL
    }

    @Synchronized
    private fun manager(ctx: Context): Manager = manager ?: Manager(ctx.applicationContext).also { manager = it }

    fun isConnected(): Boolean = try {
        manager?.isConnected == true
    } catch (_: Exception) {
        false
    }

    /** Connects to the already paired Wireless debugging daemon (port found via mDNS). */
    fun connect(ctx: Context): Boolean {
        if (isConnected()) return true
        return try {
            val m = manager(ctx)
            val ok = m.autoConnect(ctx.applicationContext, 10_000)
            if (!ok) lastError = "wireless debugging not found"
            ok
        } catch (e: io.github.muntashirakon.adb.AdbPairingRequiredException) {
            lastError = "pairing required"
            false
        } catch (e: Exception) {
            lastError = e.message ?: e.toString()
            false
        }
    }

    fun disconnect() {
        synchronized(sessionLock) {
            try { session?.close() } catch (_: Exception) {}
            session = null
        }
        streams.values.forEach { try { it.close() } catch (_: Exception) {} }
        streams.clear()
        try { manager?.disconnect() } catch (_: Exception) {}
    }

    // ---- Pairing ------------------------------------------------------------

    /** Shows a notification with a reply field for the code and opens Developer options. */
    fun startPairing(act: MainActivity) {
        val nm = act.getSystemService(NotificationManager::class.java)
        val ru = java.util.Locale.getDefault().language == "ru"
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL, if (ru) "Беспроводная отладка" else "Wireless debugging", NotificationManager.IMPORTANCE_HIGH)
        )
        val input = android.app.RemoteInput.Builder(KEY_CODE)
            .setLabel(if (ru) "Код сопряжения" else "Pairing code")
            .build()
        val flags = PendingIntent.FLAG_UPDATE_CURRENT or (if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0)
        val pi = PendingIntent.getBroadcast(
            act, 1, Intent(act, PairReceiver::class.java).setAction(ACTION_CODE), flags,
        )
        val action = android.app.Notification.Action.Builder(
            android.graphics.drawable.Icon.createWithResource(act, android.R.drawable.ic_menu_edit),
            if (ru) "Ввести код" else "Enter code", pi,
        ).addRemoteInput(input).build()
        val n = android.app.Notification.Builder(act, CHANNEL)
            .setSmallIcon(android.R.drawable.stat_sys_data_bluetooth)
            .setContentTitle(if (ru) "Сопряжение Raxel" else "Raxel pairing")
            .setContentText(
                if (ru) "«Беспроводная отладка» → «Подключить по коду», затем введите код здесь"
                else "Wireless debugging → Pair device with pairing code, then enter the code here"
            )
            .setStyle(android.app.Notification.BigTextStyle())
            .addAction(action)
            .setOngoing(true)
            .build()
        if (Build.VERSION.SDK_INT >= 33 &&
            act.checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS) != android.content.pm.PackageManager.PERMISSION_GRANTED
        ) {
            act.requestPermissions(arrayOf(android.Manifest.permission.POST_NOTIFICATIONS), 3)
        }
        nm.notify(NOTIFY_ID, n)
        pairingState = 1
        lastError = ""
        act.runOnUiThread {
            try {
                act.startActivity(
                    Intent(android.provider.Settings.ACTION_APPLICATION_DEVELOPMENT_SETTINGS)
                        .putExtra(":settings:fragment_args_key", "toggle_adb_wireless")
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                )
            } catch (_: Exception) {
            }
        }
    }

    private fun notifyResult(ctx: Context, text: String, done: Boolean) {
        val nm = ctx.getSystemService(NotificationManager::class.java)
        val n = android.app.Notification.Builder(ctx, CHANNEL)
            .setSmallIcon(android.R.drawable.stat_sys_data_bluetooth)
            .setContentTitle("Raxel")
            .setContentText(text)
            .setTimeoutAfter(if (done) 5_000 else 0)
            .build()
        nm.notify(NOTIFY_ID, n)
    }

    /** Finds the pairing port via mDNS and pairs with `code`, then connects. */
    fun pair(ctx: Context, code: String) {
        val ru = java.util.Locale.getDefault().language == "ru"
        pairingState = 2
        notifyResult(ctx, if (ru) "Сопряжение…" else "Pairing…", false)
        Thread {
            try {
                val port = discover(ctx, AdbMdns.SERVICE_TYPE_TLS_PAIRING)
                    ?: error(if (ru) "окно «Подключить по коду» не открыто" else "pairing dialog is not open")
                val m = manager(ctx)
                if (!m.pair(port, code.trim())) error(if (ru) "неверный код" else "wrong code")
                // The connect service may need a moment to accept the new key.
                var ok = false
                for (i in 0 until 5) {
                    if (connect(ctx)) { ok = true; break }
                    Thread.sleep(1000)
                }
                if (!ok) error(lastError)
                lastError = ""
                notifyResult(ctx, if (ru) "Доступ к Android/data и obb получен" else "Access to Android/data and obb granted", true)
            } catch (e: Throwable) {
                lastError = e.message ?: e.toString()
                notifyResult(ctx, (if (ru) "Ошибка сопряжения: " else "Pairing failed: ") + lastError, true)
            } finally {
                pairingState = 0
            }
        }.start()
    }

    private fun discover(ctx: Context, type: String): Int? {
        val latch = CountDownLatch(1)
        val found = AtomicInteger(-1)
        val mdns = AdbMdns(ctx.applicationContext, type) { host, port ->
            if (host != null && port > 0) {
                found.set(port)
                latch.countDown()
            }
        }
        mdns.start()
        try {
            latch.await(10, TimeUnit.SECONDS)
        } finally {
            mdns.stop()
        }
        return found.get().takeIf { it > 0 }
    }

    // ---- Commands -------------------------------------------------------------

    private fun open(ctx: Context, script: String): AdbStream {
        if (!isConnected() && !connect(ctx)) throw java.io.IOException(lastError.ifEmpty { "adb is not connected" })
        return manager(ctx).openStream("exec:$script")
    }

    /** One long-lived `sh` on the device: saves opening a stream and starting a shell per command. */
    private var session: AdbStream? = null
    private val sessionLock = Any()

    /** Runs `script` (stderr merged); returns its output followed by `\u0001<exit code>`. */
    fun run(ctx: Context, script: String): String {
        synchronized(sessionLock) {
            try {
                return runInSession(ctx, script)
            } catch (e: Exception) {
                android.util.Log.w("raxel", "adb session: $e")
                try { session?.close() } catch (_: Exception) {}
                session = null
            }
        }
        return runOnce(ctx, script)
    }

    private fun runInSession(ctx: Context, script: String): String {
        // adbd may give `exec:` a pty: turn off echo / output processing and keep the
        // shell's own prompts (stderr) out of the output.
        val s = session ?: open(ctx, "sh -c " + quote("stty raw -echo 2>/dev/null; exec sh -s 2>/dev/null"))
            .also { session = it }
        val cmd = "( $script\n) 2>&1 </dev/null; printf '\\001%d\\002\\n' \$?\n"
        val bytes = cmd.toByteArray(Charsets.UTF_8)
        s.write(bytes, 0, bytes.size)
        s.flush()
        val out = java.io.ByteArrayOutputStream()
        val buf = ByteArray(64 * 1024)
        while (true) {
            val n = readOrEof(s, buf, buf.size)
            if (n < 0) throw java.io.IOException("shell session ended")
            out.write(buf, 0, n)
            val a = out.toByteArray()
            // Done once the output ends with "\u0002\n" after an exit code marker.
            if (a.size >= 2 && a[a.size - 1] == '\n'.code.toByte() && a[a.size - 2] == 2.toByte()) {
                return String(a, 0, a.size - 2, Charsets.UTF_8)
            }
        }
    }

    /** Fallback: a fresh `exec:` stream for this command only. */
    private fun runOnce(ctx: Context, script: String): String {
        return try {
            open(ctx, "sh -c " + quote("{ $script\n} 2>&1; printf '\\001%d' \$?")).use { s ->
                val out = java.io.ByteArrayOutputStream()
                val buf = ByteArray(64 * 1024)
                while (true) {
                    val n = readOrEof(s, buf, buf.size)
                    if (n < 0) break
                    out.write(buf, 0, n)
                }
                String(out.toByteArray(), Charsets.UTF_8)
            }
        } catch (e: Exception) {
            lastError = e.message ?: e.toString()
            "${e.message}\u0001255"
        }
    }

    /** Opens a raw stream running `script`; returns a handle or -1. */
    fun openStream(ctx: Context, script: String): Int = try {
        val s = open(ctx, "sh -c " + quote(script))
        val h = nextHandle.getAndIncrement()
        streams[h] = s
        h
    } catch (e: Exception) {
        lastError = e.message ?: e.toString()
        -1
    }

    /** Reads up to `max` bytes; null at end of stream. */
    fun read(handle: Int, max: Int): ByteArray? {
        val s = streams[handle] ?: return null
        val buf = ByteArray(max)
        val n = readOrEof(s, buf, max)
        if (n < 0) return null
        return if (n == max) buf else buf.copyOf(n)
    }

    fun write(handle: Int, data: ByteArray): Boolean {
        val s = streams[handle] ?: return false
        return try {
            s.write(data, 0, data.size)
            true
        } catch (_: Exception) {
            false
        }
    }

    fun close(handle: Int) {
        val s = streams.remove(handle) ?: return
        try { s.flush() } catch (_: Exception) {}
        try { s.close() } catch (_: Exception) {}
    }

    /** libadb throws "Stream closed." once the remote side has finished: treat that as end of stream. */
    private fun readOrEof(s: AdbStream, buf: ByteArray, max: Int): Int = try {
        s.read(buf, 0, max)
    } catch (e: java.io.IOException) {
        if (s.isClosed) -1 else throw e
    }

    private fun quote(s: String) = "'" + s.replace("'", "'\\''") + "'"
}

/** Receives the pairing code typed into the notification. */
class PairReceiver : BroadcastReceiver() {
    override fun onReceive(ctx: Context, intent: Intent) {
        val code = android.app.RemoteInput.getResultsFromIntent(intent)
            ?.getCharSequence(AdbShell.KEY_CODE)?.toString() ?: return
        AdbShell.pair(ctx, code)
    }
}
