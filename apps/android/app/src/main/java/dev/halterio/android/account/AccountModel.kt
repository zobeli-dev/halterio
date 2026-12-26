package dev.halterio.android.account

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.browser.customtabs.CustomTabsClient
import androidx.browser.customtabs.CustomTabsIntent
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import dev.halterio.android.link.LiveBackend
import dev.halterio.android.link.describe
import dev.halterio.android.link.ffi.Account
import dev.halterio.android.link.ffi.AccountOrg
import dev.halterio.android.link.ffi.AccountTokens
import dev.halterio.android.link.ffi.LinkException
import dev.halterio.android.link.ffi.SignInRequest
import dev.halterio.android.link.ffi.SignedIn
import dev.halterio.android.link.ffi.beginSignIn
import dev.halterio.android.link.ffi.createWorkspace
import dev.halterio.android.link.ffi.finishSignIn
import dev.halterio.android.link.ffi.signInCode
import dev.halterio.android.link.setAccount
import dev.halterio.android.model.AccountInfo
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * The Halterio account on this phone: signing in and out and the workspace
 * (docs/design/mobile-app.md §4.10). Signed in, it hands the live backend the
 * account, which lists its computers and Cloud computers. Pairing works
 * with or without it. Main thread. Port of the iOS `AccountModel`.
 */
class AccountModel private constructor(
    private val live: LiveBackend?,
    private val store: AccountStore?,
    private val edge: HalterioEdge,
    /** False in the demo, where there is nothing to sign in to. */
    val canSignIn: Boolean,
) {
    enum class Phase {
        SignedOut,

        /** The browser tab is up, or the code is being exchanged. */
        SigningIn,

        /** Signed in to WorkOS; which workspace, or a first one to make. */
        ChoosingWorkspace,
        SignedIn,
    }

    var phase by mutableStateOf(Phase.SignedOut)
        private set
    var info by mutableStateOf<AccountInfo?>(null)
        private set

    /** What went wrong with the last sign-in step, to show under it. */
    var error by mutableStateOf<String?>(null)

    /** The workspaces to choose from while [Phase.ChoosingWorkspace]. */
    var workspaces by mutableStateOf(listOf<AccountOrg>())
        private set

    val isSignedIn: Boolean get() = phase == Phase.SignedIn

    /** Account lock (one-connection-model.md §6), as last read; null until then. */
    var lock by mutableStateOf<AccountLockState?>(null)

    /** A recovery code just made, until the person says they saved it. */
    var recoveryCode by mutableStateOf<String?>(null)

    /** What went wrong with the last account lock action. */
    var lockError by mutableStateOf<String?>(null)
        private set

    /** A device asks to join: a local notification ([dev.halterio.android.notifications.Notifier]). */
    var onJoinRequest: ((JoinRequest) -> Unit)? = null
    private val joinAlerts = JoinAlerts()
    private var lockPoll: Job? = null
    private var lockTurnedOn = false

    /** The app is in front: the lock poll reads only then. */
    var inForeground = true

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var account: Account? = null
    private var pending: SignedIn? = null

    /** The sign-in the browser was opened for, until its callback comes back. */
    private var request: SignInRequest? = null

    /** A callback's code is being exchanged: coming back to the app isn't giving up. */
    private var exchanging = false

    companion object {
        /** The live app: restores the stored sign-in, if any. */
        fun live(live: LiveBackend, store: AccountStore, edge: HalterioEdge): AccountModel {
            val model = AccountModel(live, store, edge, canSignIn = true)
            val dev = edge.devAccount
            if (dev != null) {
                // The test rig's account: nothing to restore or store.
                model.info = AccountInfo(dev.user, "${dev.user}@${dev.org}", null, dev.org, dev.org)
                model.use(Account.dev(edge.url, dev.user, dev.org))
            } else {
                store.load()?.let { stored ->
                    model.info = stored.info
                    model.use(model.makeAccount(stored.info.workspaceId, stored.accessToken, stored.refreshToken))
                }
            }
            return model
        }

        /** The demo: a scripted account, or none. */
        fun demo(info: AccountInfo?): AccountModel {
            val model = AccountModel(null, null, HalterioEdge(HalterioEdge.PRODUCTION), canSignIn = false)
            model.info = info
            model.phase = if (info == null) Phase.SignedOut else Phase.SignedIn
            return model
        }
    }

    private fun makeAccount(orgId: String, accessToken: String, refreshToken: String): Account {
        val store = checkNotNull(store)
        lateinit var made: Account
        // Called on a link thread.
        val keeper = AccountTokenKeeper(store) { scope.launch { sessionEnded(made) } }
        made = Account(edge.url, orgId, AccountTokens(accessToken, refreshToken), keeper)
        return made
    }

    private fun use(account: Account) {
        this.account = account
        phase = Phase.SignedIn
        live?.setAccount(account)
        watchLock()
    }

    // Account lock (one-connection-model.md §6, P5)

    private fun watchLock() {
        lockPoll?.cancel()
        lockPoll = scope.launch {
            while (true) {
                if (inForeground) refreshLock()
                delay(15_000)
            }
        }
    }

    suspend fun refreshLock() {
        val account = account ?: return
        val identity = live?.identity ?: return
        val read = try {
            account.accountLock(identity.privateKey())
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            return
        }
        if (this.account !== account) return
        apply(read)
        // A new account: its first device turns the lock on and shows the code once.
        if (lock?.turnsOnByItself == true && !lockTurnedOn) {
            lockTurnedOn = true
            enableLock()
        }
    }

    private fun apply(read: dev.halterio.android.link.ffi.AccountLock) {
        val state = AccountLockState(
            available = read.available, enabled = read.enabled, approved = read.approved, joinCode = read.joinCode,
            pending = read.pending.map { JoinRequest(it.deviceId, it.name, it.kind, it.platform, it.joinCode) },
            offer = read.offer, hasRecoveryCode = read.hasRecoveryCode, devices = read.devices.toInt(),
            members = read.deviceList.map(::accountMember),
            approvers = read.approvers.map(::accountMember),
            confirm = read.confirm?.let { LockConfirmCard(it.sig, it.title, it.body) },
        )
        for (request in joinAlerts.take(state)) onJoinRequest?.invoke(request)
        if (lock != state) lock = state
    }

    private suspend fun lockAction(work: suspend (Account, ByteArray, ByteArray) -> dev.halterio.android.link.ffi.AccountLock?) {
        val account = account ?: return
        val identity = live?.identity ?: return
        try {
            lockError = null
            val read = work(account, identity.privateKey(), identity.signingSeed())
            if (read != null) apply(read) else refreshLock()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            lockError = if (failure is LinkException) describe(failure) else failure.message
        }
    }

    suspend fun approveJoin(request: JoinRequest) = lockAction { account, key, seed -> account.approveJoin(request.id, request.code, key, seed) }

    suspend fun denyJoin(request: JoinRequest) = lockAction { account, key, seed -> account.denyJoin(request.id, key, seed) }

    suspend fun recoverLock(code: String) = lockAction { account, key, _ -> account.recoverAccountLock(code, key) }

    suspend fun enableLock() = lockAction { account, key, seed ->
        recoveryCode = account.enableAccountLock(key, seed)
        null
    }

    suspend fun declineLock() = lockAction { account, key, seed ->
        account.declineAccountLock(key, seed)
        null
    }

    /** Accept a lock this phone held back (F3-4). */
    suspend fun confirmLock(card: LockConfirmCard) = lockAction { account, key, _ -> account.confirmAccountLock(card.sig, key) }

    // Sign in

    /**
     * Open Halterio's sign-in page in a browser tab. The sign-in comes back
     * to the app as `halterio://auth/callback?…` ([handleCallback]).
     */
    fun signIn(context: Context) {
        if (!canSignIn || phase != Phase.SignedOut) return
        error = null
        val request = beginSignIn(edge.url)
        val opened = runCatching {
            val uri = Uri.parse(request.url)
            if (CustomTabsClient.getPackageName(context, null) != null) {
                CustomTabsIntent.Builder().setShowTitle(false).build().launchUrl(context, uri)
            } else {
                // No browser with Custom Tabs: whatever opens links.
                context.startActivity(Intent(Intent.ACTION_VIEW, uri))
            }
        }.isSuccess
        if (!opened) {
            error = "Sign-in couldn’t start."
            return
        }
        this.request = request
        phase = Phase.SigningIn
    }

    /** Whether `uri` is a sign-in coming back (`halterio://auth/…`). */
    fun isCallback(uri: Uri): Boolean = uri.scheme == "halterio" && uri.host == "auth"

    /**
     * The sign-in came back: check it is the one this app started, exchange
     * its code, then the workspace.
     */
    fun handleCallback(uri: Uri) {
        val request = request ?: return
        val code = try {
            signInCode(uri.toString(), request.state)
        } catch (failure: LinkException) {
            // Any app can send this link. One that doesn't carry this
            // sign-in's state isn't its answer: keep waiting for the real one.
            if (uri.getQueryParameter("state") != request.state) return
            this.request = null
            error = describe(failure)
            phase = Phase.SignedOut
            return
        }
        this.request = null
        exchanging = true
        phase = Phase.SigningIn
        error = null
        scope.launch {
            try {
                val signedIn = finishSignIn(edge.url, code, request.verifier)
                pending = signedIn
                workspaces = signedIn.orgs
                if (signedIn.orgs.size == 1) {
                    use(signedIn.orgs[0])
                } else {
                    // Several to pick from, or none yet: the sheet asks.
                    phase = Phase.ChoosingWorkspace
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                error = explain(failure)
                phase = Phase.SignedOut
            } finally {
                exchanging = false
            }
        }
    }

    /**
     * The app is on screen again. With the browser tab closed and no
     * callback, the person gave up: not an error. The request is kept, so a
     * sign-in finished later in a browser left open still lands.
     */
    fun resumed() {
        if (phase == Phase.SigningIn && !exchanging) phase = Phase.SignedOut
    }

    /** A workspace is being checked or made (the sheet's buttons wait). */
    var working by mutableStateOf(false)
        private set

    /** Use workspace `org` for the sign-in that just finished. */
    fun choose(org: AccountOrg) = work { use(org) }

    /** Make the person's first workspace, then use it. */
    fun createWorkspace(name: String) = work {
        val pending = pending ?: return@work
        error = null
        try {
            use(createWorkspace(edge.url, pending.tokens.accessToken, name))
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            error = explain(failure)
        }
    }

    /** In the model's own scope: closing the sheet doesn't stop a check half way. */
    private fun work(step: suspend () -> Unit) {
        if (working) return
        working = true
        scope.launch {
            try {
                step()
            } finally {
                working = false
            }
        }
    }

    private suspend fun use(org: AccountOrg) {
        val pending = pending ?: return
        val store = store ?: return
        error = null
        val account = makeAccount(org.id, pending.tokens.accessToken, pending.tokens.refreshToken)
        val info = AccountInfo(pending.user.id, pending.user.email, pending.user.name, org.id, org.name)
        // Stored before the first refresh, so the rotated pair it reports has
        // an account to go with.
        store.save(StoredAccount(info, pending.tokens.accessToken, pending.tokens.refreshToken))
        try {
            account.check()
        } catch (cancelled: CancellationException) {
            account.close()
            throw cancelled
        } catch (failure: Exception) {
            account.close()
            store.clear()
            error = explain(failure)
            if (phase != Phase.ChoosingWorkspace) phase = Phase.SignedOut
            return
        }
        this.pending = null
        workspaces = emptyList()
        this.info = info
        use(account)
    }

    /** Back out of choosing a workspace: nothing was stored yet. */
    fun cancelSignIn() {
        pending = null
        workspaces = emptyList()
        error = null
        if (phase != Phase.SignedIn) phase = Phase.SignedOut
    }

    // Sign out

    fun signOut() {
        val account = account
        val identity = live?.identity
        forget()
        if (account == null) return
        scope.launch {
            try {
                // Take this phone off the account first, signed, while the
                // sign-in still works: every computer drops its key at once.
                if (identity != null) {
                    try {
                        account.signOutDevice(identity.privateKey(), identity.signingSeed())
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (_: Exception) {
                    }
                }
                // The next sign-in reads the account's lock afresh (F3-4).
                account.forgetAccountLockPin()
                account.signOut()
            } finally {
                account.close()
            }
        }
    }

    /** Halterio ended the sign-in (revoked, or signed out elsewhere). */
    private fun sessionEnded(ended: Account) {
        if (phase != Phase.SignedIn || account !== ended) return
        forget()
        ended.close()
        error = "You were signed out of Halterio. Sign in again to see your account’s computers."
    }

    private fun forget() {
        store?.clear()
        lockPoll?.cancel()
        lockPoll = null
        lock = null
        recoveryCode = null
        account = null
        info = null
        phase = Phase.SignedOut
        live?.setAccount(null)
    }

    /** The app is being replaced (a debug relaunch into the demo): let go of the account, keep the sign-in. */
    fun shutdown() {
        scope.coroutineContext[Job]?.cancel()
        account?.close()
        account = null
    }

    private fun explain(failure: Exception): String =
        if (failure is LinkException) describe(failure) else failure.message ?: "Sign-in didn’t finish. Try again."
}

private fun accountMember(device: dev.halterio.android.link.ffi.DirectoryDevice) = AccountMember(
    id = device.deviceId, name = device.name, kind = device.kind, platform = device.platform,
    isThisDevice = device.thisDevice,
    status = when (device.status) {
        "approved" -> AccountMember.Status.Approved
        "waiting" -> AccountMember.Status.Waiting
        else -> AccountMember.Status.Open
    },
)
