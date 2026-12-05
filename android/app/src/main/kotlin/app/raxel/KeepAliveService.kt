// SPDX-License-Identifier: GPL-3.0-or-later

package app.raxel

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.media.MediaMetadata
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager

/**
 * Foreground service that keeps the process alive while Rust does background
 * work (FTP server, long file operations, music). In music mode it also owns
 * the MediaSession, so the notification, lock screen and headset buttons can
 * control playback; commands are forwarded to Rust.
 */
class KeepAliveService : Service() {
    private var wake: PowerManager.WakeLock? = null
    private var wifi: WifiManager.WifiLock? = null
    private var session: MediaSession? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // Taps on notification buttons arrive here.
        intent?.getIntExtra("media_action", -1)?.takeIf { it >= 0 }?.let {
            nativeMediaAction(it)
            return START_NOT_STICKY
        }
        val title = intent?.getStringExtra("title") ?: "Raxel"
        val text = intent?.getStringExtra("text") ?: ""
        val media = intent?.getBooleanExtra("media", false) == true
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel(CHANNEL, "Raxel", NotificationManager.IMPORTANCE_LOW))
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val b = Notification.Builder(this, CHANNEL)
            .setContentTitle(title)
            .setContentText(text)
            .setSmallIcon(R.drawable.ic_launcher_fg)
            .setContentIntent(open)
            .setOngoing(true)
        var type = ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC
        if (media) {
            val playing = intent!!.getBooleanExtra("playing", false)
            val s = session ?: MediaSession(this, "raxel").also { ms ->
                ms.setCallback(object : MediaSession.Callback() {
                    override fun onPlay() = nativeMediaAction(ACTION_PLAY)
                    override fun onPause() = nativeMediaAction(ACTION_PAUSE)
                    override fun onSkipToNext() = nativeMediaAction(ACTION_NEXT)
                    override fun onSkipToPrevious() = nativeMediaAction(ACTION_PREV)
                    override fun onStop() = nativeMediaAction(ACTION_STOP)
                    override fun onSeekTo(pos: Long) = nativeMediaSeek(pos)
                })
                ms.isActive = true
                session = ms
            }
            s.setMetadata(
                MediaMetadata.Builder()
                    .putString(MediaMetadata.METADATA_KEY_TITLE, title)
                    .putString(MediaMetadata.METADATA_KEY_ARTIST, text)
                    .putLong(MediaMetadata.METADATA_KEY_DURATION, intent.getLongExtra("duration", 0))
                    .build(),
            )
            s.setPlaybackState(
                PlaybackState.Builder()
                    .setActions(
                        PlaybackState.ACTION_PLAY or PlaybackState.ACTION_PAUSE or PlaybackState.ACTION_PLAY_PAUSE or
                            PlaybackState.ACTION_SKIP_TO_NEXT or PlaybackState.ACTION_SKIP_TO_PREVIOUS or
                            PlaybackState.ACTION_STOP or PlaybackState.ACTION_SEEK_TO,
                    )
                    .setState(
                        if (playing) PlaybackState.STATE_PLAYING else PlaybackState.STATE_PAUSED,
                        intent.getLongExtra("position", 0),
                        if (playing) 1f else 0f,
                    )
                    .build(),
            )
            fun action(icon: Int, label: String, code: Int) = Notification.Action.Builder(
                android.graphics.drawable.Icon.createWithResource(this, icon),
                label,
                PendingIntent.getService(
                    this, code + 1,
                    Intent(this, KeepAliveService::class.java).putExtra("media_action", code),
                    PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
                ),
            ).build()
            b.addAction(action(android.R.drawable.ic_media_previous, "Prev", ACTION_PREV))
            b.addAction(
                if (playing) action(android.R.drawable.ic_media_pause, "Pause", ACTION_PAUSE)
                else action(android.R.drawable.ic_media_play, "Play", ACTION_PLAY),
            )
            b.addAction(action(android.R.drawable.ic_media_next, "Next", ACTION_NEXT))
            b.setStyle(Notification.MediaStyle().setMediaSession(s.sessionToken).setShowActionsInCompactView(0, 1, 2))
            b.setOngoing(playing)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) type = ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
        } else {
            session?.release()
            session = null
        }
        val n = b.build()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) startForeground(ID, n, type) else startForeground(ID, n)
        if (wake == null) {
            wake = getSystemService(PowerManager::class.java)
                .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "raxel:keepalive").apply { acquire(6 * 60 * 60 * 1000L) }
        }
        if (wifi == null && intent?.getBooleanExtra("wifi", false) == true) {
            @Suppress("DEPRECATION")
            wifi = applicationContext.getSystemService(WifiManager::class.java)
                .createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "raxel:ftp").apply { acquire() }
        }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        session?.release()
        session = null
        wake?.let { if (it.isHeld) it.release() }
        wifi?.let { if (it.isHeld) it.release() }
        super.onDestroy()
    }

    companion object {
        private const val CHANNEL = "raxel-work"
        private const val ID = 1
        const val ACTION_PLAY = 0
        const val ACTION_PAUSE = 1
        const val ACTION_NEXT = 2
        const val ACTION_PREV = 3
        const val ACTION_STOP = 4

        /** Implemented in Rust: queues a playback command. */
        @JvmStatic external fun nativeMediaAction(action: Int)

        /** Implemented in Rust: seek to `ms`. */
        @JvmStatic external fun nativeMediaSeek(ms: Long)
    }
}
