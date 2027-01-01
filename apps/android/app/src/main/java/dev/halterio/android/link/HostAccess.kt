package dev.halterio.android.link

import dev.halterio.android.model.CloudAccess
import dev.halterio.android.model.Scope
import dev.halterio.android.model.ScopeSource
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject

/** Older hosts omit this field. An empty array explicitly grants nothing. */
internal fun grantedScopes(json: String): List<Scope>? {
    val info = parseJson(json) as? JsonObject ?: return null
    if (info["grantedScopes"] !is JsonArray) return null
    return info.strings("grantedScopes").mapNotNull(Scope::of).distinct()
}

internal data class HostAccess(val scopes: List<Scope>, val source: ScopeSource)

/** A saved pairing only describes Direct Link. The relay uses the account's own grant. */
internal fun hostAccess(
    reported: List<Scope>?,
    pairing: List<String>?,
    signedIn: Boolean,
    cloudComputer: Boolean,
    cloud: CloudAccess,
): HostAccess {
    val source = when {
        reported != null -> ScopeSource.Host
        pairing != null -> ScopeSource.Pairing
        else -> ScopeSource.AccountDefault
    }
    val scopes = reported ?: pairing?.mapNotNull(Scope::of) ?: if (signedIn) Scope.phoneDefaults else emptyList()
    // On older hosts CloudComputers can still tell us if the phone passed the Cloud scope check.
    val granted = if (reported != null) Scope.Cloud in reported else cloud.scopeGranted ?: (Scope.Cloud in scopes)
    val showCloud = signedIn && !cloudComputer && granted
    return HostAccess(Scope.entries.filter { if (it == Scope.Cloud) showCloud else it in scopes }, source)
}
