package dev.halterio.android.app

import android.Manifest
import dev.halterio.android.model.FavoriteModel
import dev.halterio.android.model.ModelPicker
import android.content.Context
import android.content.pm.PackageManager
import android.content.Intent
import android.content.pm.ActivityInfo
import android.content.res.Configuration
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.util.DisplayMetrics
import android.view.KeyEvent
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.fragment.app.FragmentActivity
import dev.halterio.android.BuildConfig
import dev.halterio.android.account.AccountModel
import dev.halterio.android.account.AccountStore
import dev.halterio.android.account.HalterioEdge
import dev.halterio.android.design.Fonts
import dev.halterio.android.design.HalterioTheme
import dev.halterio.android.design.LocalWallpaper
import dev.halterio.android.link.LinkIdentity
import dev.halterio.android.link.LiveBackend
import dev.halterio.android.link.PairedHostStore
import dev.halterio.android.link.ffi.PairingDevice
import dev.halterio.android.link.ffi.SavedSessions
import dev.halterio.android.link.refreshAccount
import dev.halterio.android.lock.AppLock
import dev.halterio.android.lock.LockScreen
import dev.halterio.android.model.DemoBackend
import dev.halterio.android.model.DemoData
import dev.halterio.android.notifications.NotificationSettings
import dev.halterio.android.screens.RootView
import dev.halterio.android.voice.AndroidVoicePlatform
import dev.halterio.android.voice.DemoTranscriber
import dev.halterio.android.voice.LiveTranscriber
import dev.halterio.android.voice.VoiceModel
import dev.halterio.android.voice.VoicePreferences
import dev.halterio.android.voice.VoiceSettings
import dev.halterio.android.wallpaper.WallpaperStore
import kotlinx.coroutines.launch
import java.io.File

/** A FragmentActivity (a ComponentActivity) because androidx.biometric's prompt needs one. */
class MainActivity : FragmentActivity() {
    private var app by mutableStateOf<AppModel?>(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge(
            statusBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
            navigationBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
        )
        super.onCreate(savedInstanceState)
        holdPortraitOnPhones()
        Fonts.load(assets)
        val options = LaunchOptions.from(intent)
        app = held?.takeIf { savedInstanceState != null || it.options == options } ?: makeApp(this, options)
        intent?.data?.let { app?.handle(it) }
        askForSampleNotifications(options)
        setContent {
            val app = app ?: return@setContent
            HalterioTheme {
                CompositionLocalProvider(LocalApp provides app, LocalWallpaper provides app.wallpaper) {
                    LockedContent(app.lock) { RootView() }
                }
            }
        }
    }

    override fun onStart() {
        super.onStart()
        app?.lock?.started()
    }

    /**
     * Rotation, resizing, split screen and folding don't recreate the activity (the manifest's
     * `configChanges`): Compose lays the same state out again, drafts and scroll included. A fold
     * can turn a phone into a tablet, so the orientation rule is asked again.
     */
    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        holdPortraitOnPhones()
    }

    /** Phones stay portrait, as before; tablets and unfolded phones turn (docs/design/mobile-app.md §3). */
    private fun holdPortraitOnPhones() {
        val wanted = if (Adaptive.locksPortrait(smallestDisplayWidthDp())) {
            ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
        } else {
            ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        }
        if (requestedOrientation != wanted) requestedOrientation = wanted
    }

    /** The display's short side, not this window's: a tablet in split screen is still a tablet. */
    private fun smallestDisplayWidthDp(): Int {
        val (width, height) = if (Build.VERSION.SDK_INT >= 30) {
            windowManager.maximumWindowMetrics.bounds.let { it.width() to it.height() }
        } else {
            val metrics = DisplayMetrics()
            @Suppress("DEPRECATION")
            windowManager.defaultDisplay.getRealMetrics(metrics)
            metrics.widthPixels to metrics.heightPixels
        }
        return (minOf(width, height) / resources.displayMetrics.density).toInt()
    }

    /** Ctrl+N: New session, from anywhere (hardware keyboards on tablets and Chromebooks). */
    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        val app = app
        if (app != null && !app.lock.isLocked && event.keyCode == KeyEvent.KEYCODE_N && event.isCtrlPressed &&
            !event.isAltPressed && !event.isShiftPressed
        ) {
            if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0 && app.newThread == null && app.pairing == null) {
                app.newThread = AppModel.NewThreadRequest()
            }
            return true
        }
        return super.dispatchKeyEvent(event)
    }

    override fun onStop() {
        super.onStop()
        // A theme or font change recreates the activity; that isn't leaving the app.
        if (!isChangingConfigurations) app?.lock?.stopped()
    }

    /**
     * Locked, the app isn't composed at all (its dialogs and sheets are windows of their own, which a
     * cover drawn over it wouldn't hide); its saveable state, drafts included, waits for the unlock.
     * With the lock on, the cover is also drawn while paused: recent apps shows the live app while
     * it's open, before any snapshot. The recents screenshot is off too (Android 13+). Not
     * FLAG_SECURE, so the person's screenshots, screen recordings and debug captures keep working.
     */
    @Composable
    private fun LockedContent(lock: AppLock, content: @Composable () -> Unit) {
        if (Build.VERSION.SDK_INT >= 33) LaunchedEffect(lock.isEnabled) { setRecentsScreenshotEnabled(!lock.isEnabled) }
        val holder = rememberSaveableStateHolder()
        Box {
            if (lock.isLocked) {
                LockScreen(lock)
            } else {
                holder.SaveableStateProvider("app") { content() }
                if (lock.showsCover) LockScreen(lock)
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        val data = intent.data
        if (BuildConfig.DEBUG && data?.scheme == "halterio" && data.host == "demo") {
            // A new demo screen: start over, like relaunching with `-screen`.
            val options = LaunchOptions.from(data)
            app = makeApp(this, options)
            askForSampleNotifications(options)
        } else if (data != null) {
            app?.handle(data)
        }
    }

    override fun onResume() {
        super.onResume()
        HalterioApplication.notifier(this).foregroundChanged(true)
        val app = app ?: return
        app.lock.resumed(true)
        // A sign-in the person came back from without finishing is over.
        app.account.resumed()
        // Foregrounding retries at once instead of waiting out the backoff.
        app.live?.let { live ->
            live.reconnectNow()
            live.scope.launch { live.refreshAccount() }
        }
    }

    override fun onPause() {
        super.onPause()
        app?.lock?.resumed(false)
        HalterioApplication.notifier(this).foregroundChanged(false)
    }

    /** `notificationSample` needs Android's real yes: ask at once (debug demo only), the samples follow it. */
    private fun askForSampleNotifications(options: LaunchOptions) {
        if (options.screen != "notificationSample" || Build.VERSION.SDK_INT < 33) return
        if (checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED) return
        requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
    }

    companion object {
        /** The app outlives the activity (rotation and resizing don't recreate it, but theme or font changes do). */
        private var held: AppModel? = null

        fun makeApp(context: Context, options: LaunchOptions): AppModel {
            held?.live?.shutdown()
            held?.account?.shutdown()
            held?.voice?.shutdown()
            val wallpaper = WallpaperStore(context.applicationContext, WallpaperStore.directory(context))
            val app = if (options.isDemo) {
                val assets = context.assets
                val workspace = DemoBackend.makeWorkspace(
                    speed = options.demoSpeed,
                    resource = { name -> runCatching { assets.open("demo/$name").bufferedReader().readText() }.getOrNull() },
                    signedIn = options.demoSignedIn,
                    reachesCloud = !options.demoCloudRelayed,
                    wslDistro = options.demoWslDistro,
                    providers = options.demoProviders,
                    use = options.demoUse,
                )
                val account = if (options.demoSignedIn) AccountModel.demo(DemoData.account) else AccountModel.demo(null)
                // Debug: a WAV feed makes the demo's dictation real (the phone's recognizer, the file as its microphone).
                val voice = options.voiceInputFile?.let {
                    VoiceModel(VoiceSettings(VoicePreferences.Memory()), workspace, DemoTranscriber(), AndroidVoicePlatform(context, it))
                } ?: VoiceModel.demo(workspace)
                AppModel(workspace, wallpaper, options = options, account = account, voice = voice, lock = AppLock.demo(options.screen))
            } else {
                val workspace = dev.halterio.android.model.Workspace(isDemo = false)
                val live = LiveBackend(
                    PairedHostStore(File(context.filesDir, "Link")),
                    LinkIdentity(context.noBackupFilesDir),
                    PairingDevice(deviceName(context), "android", BuildConfig.VERSION_NAME),
                    SavedSessions(File(context.noBackupFilesDir, "Saved").path),
                )
                live.attach(workspace)
                live.network = dev.halterio.android.link.NetworkWatch(context.applicationContext) { live.scope.launch { live.networkDidChange() } }
                val edge = HalterioEdge.resolve(options.edgeUrl, options.devAccount, BuildConfig.DEBUG)
                val account = AccountModel.live(live, AccountStore(context.noBackupFilesDir), edge)
                val voice = VoiceModel(
                    VoiceSettings(VoicePreferences.Shared(context)), workspace, LiveTranscriber(live),
                    AndroidVoicePlatform(context, options.voiceInputFile),
                )
                AppModel(workspace, wallpaper, live, options, account, voice, AppLock.live(context))
            }
            restoreFavorites(context, app, options.isDemo)
            app.applyLaunchOptions()
            held = app
            val notifier = HalterioApplication.notifier(context)
            notifier.attach(app, if (options.isDemo) demoNotificationSettings(context, options) else NotificationSettings.live(context))
            if (options.isDemo) notifier.applyDemo(options.screen)
            return app
        }

        /** The model picker's stars: this phone's (SharedPreferences, the web's key and shape); the demo's own, never kept. */
        private fun restoreFavorites(context: Context, app: AppModel, demo: Boolean) {
            val workspace = app.workspace
            if (demo) {
                workspace.favorites = listOf(
                    FavoriteModel("claude-code", "claude-opus-5-5"), FavoriteModel("claude-code", "claude-fable-5-2"), FavoriteModel("codex", "gpt-5.5"),
                )
                return
            }
            val prefs = context.getSharedPreferences("halterio", Context.MODE_PRIVATE)
            workspace.favorites = ModelPicker.decodeFavorites(prefs.getString(ModelPicker.FAVORITES_KEY, null))
            workspace.onFavoritesChange = { prefs.edit().putString(ModelPicker.FAVORITES_KEY, ModelPicker.encodeFavorites(it)).apply() }
        }

        /** The demo's switches, apart from the real ones; Android's answer fixed unless the samples need the real one. */
        private fun demoNotificationSettings(context: Context, options: LaunchOptions): NotificationSettings {
            val denied = options.notificationPermission == "denied" || options.screen == "notificationsDenied"
            val permission = when {
                options.screen == "notificationSample" -> null
                denied -> NotificationSettings.Permission.Denied
                else -> NotificationSettings.Permission.Allowed
            }
            return NotificationSettings.demo(context, permission)
        }

        private fun deviceName(context: Context): String =
            Settings.Global.getString(context.contentResolver, Settings.Global.DEVICE_NAME)?.takeIf { it.isNotBlank() }
                ?: listOf(Build.MANUFACTURER.replaceFirstChar { it.uppercase() }, Build.MODEL).distinct().joinToString(" ")
    }
}
