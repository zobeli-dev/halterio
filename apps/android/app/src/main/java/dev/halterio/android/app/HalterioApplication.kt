package dev.halterio.android.app

import android.app.Application
import android.content.Context
import dev.halterio.android.notifications.Notifier

/** Holds what outlives an activity: the [Notifier], which a notification's Allow or Deny reaches without one. */
class HalterioApplication : Application() {
    lateinit var notifier: Notifier
        private set

    override fun onCreate() {
        super.onCreate()
        notifier = Notifier(this)
        notifier.createChannels()
    }

    companion object {
        fun notifier(context: Context): Notifier = (context.applicationContext as HalterioApplication).notifier
    }
}
