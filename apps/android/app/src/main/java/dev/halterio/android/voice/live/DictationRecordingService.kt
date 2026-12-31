// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
package dev.halterio.android.voice.live

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.util.Log
import dev.halterio.android.R

/**
 * Keeps a recording's microphone alive while the app is away. Android silences a background app's
 * microphone unless a microphone foreground service runs, so [LiveCapture] starts this one with
 * every recording (the app is on screen then: a press started it) and stops it with the recorder.
 * Android defers its notification by ten seconds, so a short dictation shows nothing.
 */
class DictationRecordingService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == STOP) {
            leave()
            return START_NOT_STICKY
        }
        // A microphone service may only start with RECORD_AUDIO granted; the recording
        // itself reports the denial.
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            stopSelf()
            return START_NOT_STICKY
        }
        try {
            if (Build.VERSION.SDK_INT >= 30) {
                startForeground(NOTIFICATION_ID, notification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE)
            } else {
                startForeground(NOTIFICATION_ID, notification())
            }
        } catch (failure: Exception) {
            // Started too late (the app already left): the recording goes on until
            // Android silences it, which ends it like an interruption.
            Log.w(TAG, "The recording service didn’t start (${failure.javaClass.simpleName})")
            stopSelf()
        }
        // Never resurrect a microphone after process death.
        return START_NOT_STICKY
    }

    private fun notification(): Notification {
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL, "Dictation", NotificationManager.IMPORTANCE_LOW).apply {
                description = "Shown while Halterio records what you dictate."
                setShowBadge(false)
            },
        )
        val builder = Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_notification)
            .setCategory(Notification.CATEGORY_STATUS)
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .setOnlyAlertOnce(true)
            .setOngoing(true)
            .setContentTitle("Halterio")
            .setContentText("Recording your dictation")
        if (Build.VERSION.SDK_INT >= 31) builder.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_DEFERRED)
        packageManager.getLaunchIntentForPackage(packageName)?.let { launch ->
            builder.setContentIntent(PendingIntent.getActivity(this, 0, launch, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT))
        }
        return builder.build()
    }

    override fun onTaskRemoved(rootIntent: Intent?) = leave()

    private fun leave() {
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    companion object {
        private const val TAG = "Dictation"
        private const val NOTIFICATION_ID = 4102
        private const val CHANNEL = "dictation"
        private const val STOP = "dev.halterio.android.dictation.STOP"

        private val lock = Any()
        private var isRunning = false

        /** A recording's microphone went live. Call while the app is on screen. */
        fun start(context: Context) {
            synchronized(lock) {
                if (isRunning) return
                try {
                    context.startForegroundService(Intent(context, DictationRecordingService::class.java))
                    isRunning = true
                } catch (failure: Exception) {
                    Log.w(TAG, "The recording service didn’t start (${failure.javaClass.simpleName})")
                }
            }
        }

        /** The recording's microphone stopped. In order after [start], so it always follows its `startForeground`. */
        fun stop(context: Context) {
            synchronized(lock) {
                if (!isRunning) return
                isRunning = false
                try {
                    context.startService(Intent(context, DictationRecordingService::class.java).setAction(STOP))
                } catch (_: Exception) {
                    // Not allowed to start from the background: the foreground service is gone already.
                    context.stopService(Intent(context, DictationRecordingService::class.java))
                }
            }
        }
    }
}
