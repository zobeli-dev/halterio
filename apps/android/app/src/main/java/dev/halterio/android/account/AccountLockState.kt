package dev.halterio.android.account

/** A device waiting to join the Halterio account (docs/design/one-connection-model.md §6). */
data class JoinRequest(
    val id: String,
    val name: String,
    /** `computer`, `phone`, `browser` or `cloud`. */
    val kind: String,
    val platform: String,
    /** The code the device shows on its own screen. */
    val code: String,
) {
    /** The name, or "A device" when it has none. */
    val displayName: String get() = name.trim().ifEmpty { "A device" }

    /** "Pixel 9 wants to join your account" (the notification's title). */
    val title: String get() = "$displayName wants to join your account"

    /** "Phone", "Computer", "Browser", "Cloud computer". */
    val kindLabel: String get() = deviceKindLabel(kind)

    /** "Computer · macOS". */
    val detail: String get() = listOf(kindLabel, platformLabel(platform)).filter { it.isNotEmpty() }.joinToString(" · ")
}

/**
 * A device signed in to the account (the account directory), for Settings →
 * Account → Devices and the waiting card's "approve it on …".
 */
data class AccountMember(
    val id: String,
    val name: String,
    val kind: String,
    val platform: String,
    val isThisDevice: Boolean = false,
    val status: Status = Status.Open,
    /** A computer known not to be connected to the account now: it can't show a join request. */
    val offline: Boolean = false,
) {
    enum class Status {
        /** The lock approves it. */
        Approved,

        /** The lock is on and it isn't approved yet. */
        Waiting,

        /** The lock is off: any signed-in device joins. */
        Open,
    }

    val displayName: String
        get() = name.trim().ifEmpty {
            when (kind) {
                "phone" -> "A phone"
                "browser" -> "A browser"
                "cloud" -> "A Cloud computer"
                else -> "A computer"
            }
        }

    /** "Computer · macOS". */
    val detail: String get() = listOf(deviceKindLabel(kind), platformLabel(platform)).filter { it.isNotEmpty() }.joinToString(" · ")
}

/** "Phone", "Computer", "Browser", "Cloud computer". */
fun deviceKindLabel(kind: String): String = when (kind) {
    "phone" -> "Phone"
    "browser" -> "Browser"
    "cloud" -> "Cloud computer"
    else -> "Computer"
}

/** "macos" → "macOS"; unknown names keep their own spelling. */
fun platformLabel(platform: String): String = when (platform.lowercase()) {
    "" -> ""
    "macos", "darwin" -> "macOS"
    "ios" -> "iOS"
    "android" -> "Android"
    "windows" -> "Windows"
    "linux" -> "Linux"
    "web" -> "Web"
    else -> platform
}

/**
 * "4821-0937-5512-6630" → ["4821", "0937", "5512", "6630"], for showing a
 * join code in groups; any other shape stays one group.
 */
fun joinCodeGroups(code: String): List<String> {
    val groups = code.split("-").filter { it.isNotEmpty() }
    return if (groups.size > 1) groups else listOf(code)
}

/**
 * Where a waiting device can be approved: "MacBook Pro", "MacBook Pro or
 * Pixel 9", "MacBook Pro, Pixel 9 or Chrome"; at most three, then "or another
 * of your devices". Null with none (the recovery code is the way in).
 */
fun approverNames(approvers: List<AccountMember>): String? {
    val names = approvers.map { it.displayName }.distinct()
    return when (names.size) {
        0 -> null
        1 -> names[0]
        2, 3 -> names.dropLast(1).joinToString(", ") + " or " + names.last()
        else -> names.take(3).joinToString(", ") + " or another of your devices"
    }
}

/**
 * What the waiting card says: where to approve this phone; with only computers that aren't
 * connected, that they have to be first; with no device left that can, the recovery code.
 * Whether a connected device shows the request can't be known here, so it says what to do
 * when it doesn't. The desktop says the same (`waiting_copy`).
 */
fun waitingCopy(approvers: List<AccountMember>): String {
    val (offline, ready) = approvers.partition { it.offline }
    approverNames(ready)?.let {
        return "Open Halterio on $it and approve this phone under Account lock. Check that it shows this code. " +
            "If nothing is waiting there, restart Halterio on it. If you’d rather not approve new devices, turn account lock off there instead."
    }
    approverNames(offline)?.let {
        return "$it can approve this phone, but Halterio isn’t connected there now. Open it there, or restart it if it’s already open, " +
            "then approve this phone under Account lock. Check that it shows this code."
    }
    return "None of your devices that could approve this phone is signed in. Use your recovery code."
}

/** The account lock as this phone sees it (`AccountLock` from mobile-link). Port of the iOS `AccountLockState`. */
data class AccountLockState(
    val available: Boolean = false,
    val enabled: Boolean = false,
    val approved: Boolean = false,
    val joinCode: String? = null,
    val pending: List<JoinRequest> = emptyList(),
    val hasRecoveryCode: Boolean = false,
    val devices: Int = 0,
    /** Every device listed now: this phone first, then approved, then waiting. */
    val members: List<AccountMember> = emptyList(),
    /** While on: the other approved devices that can approve one. */
    val approvers: List<AccountMember> = emptyList(),
    /** A lock turned on by a device this phone didn't know (F3-4). */
    val confirm: LockConfirmCard? = null,
) {
    /** What Settings shows. */
    sealed interface Card {
        data object Hidden : Card
        /** Off until the person turns it on: signing in is enough to join. */
        data object Off : Card
        /** On, and this phone waits for an approval. */
        data class Waiting(val code: String) : Card
        /** On and approved: the devices that wait (maybe none). */
        data class On(val requests: List<JoinRequest>) : Card
        /** The account lists a lock this phone holds back until the person accepts it (F3-4). */
        data class Confirm(val lock: LockConfirmCard) : Card
    }

    val card: Card
        get() = when {
            !available -> Card.Hidden
            !enabled && confirm != null -> Card.Confirm(confirm)
            !enabled -> Card.Off
            !approved -> Card.Waiting(joinCode ?: "")
            else -> Card.On(pending)
        }

    /**
     * What needs the person now, for the Settings tab's badge: devices waiting
     * for this phone's approval, or this phone's own wait.
     */
    val attentionCount: Int
        get() = when (val card = card) {
            is Card.On -> card.requests.size
            is Card.Waiting, is Card.Confirm -> 1
            Card.Hidden, Card.Off -> 0
        }

    /** How many devices the badge counts. */
    val deviceCount: Int get() = if (members.isEmpty()) devices else members.size
}

/** Which join requests have had a notification, so each gets one. */
class JoinAlerts {
    private val seen = mutableSetOf<String>()

    /** The requests in [state] not announced yet, now marked. Only an approved phone announces. */
    fun take(state: AccountLockState): List<JoinRequest> {
        if (!state.enabled || !state.approved) return emptyList()
        return state.pending.filter { seen.add("${it.id}:${it.code}") }
    }
}

/** What turning the lock off does, said before it does it. */
const val ACCOUNT_LOCK_OFF_COPY =
    "Any device you sign in on joins your account at once, also the ones waiting now. Your computers still tell you when one joins."

/** "Account lock was turned on from …" (F3-4): the copy comes from mobile-link, the desktop's words. */
data class LockConfirmCard(val sig: String, val title: String, val body: String)
