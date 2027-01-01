package dev.halterio.android

import dev.halterio.android.link.ffi.CloudUnavailable
import dev.halterio.android.link.grantedScopes
import dev.halterio.android.link.hostAccess
import dev.halterio.android.model.CloudAccess
import dev.halterio.android.model.Scope
import dev.halterio.android.model.ScopeSource
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class HostAccessTests {
    @Test fun anEmptyGrantIsDifferentFromAnOlderHost() {
        assertNull(grantedScopes("""{"version":"old"}"""))
        assertNull(grantedScopes("""{"grantedScopes":null}"""))
        assertNull(grantedScopes("""{"grantedScopes":"admin"}"""))
        assertEquals(emptyList<Scope>(), grantedScopes("""{"grantedScopes":[]}"""))
        assertEquals(listOf(Scope.Drive), grantedScopes("""{"grantedScopes":["other","drive","drive",123]}"""))
        assertEquals(emptyList<Scope>(), grantedScopes("""{"grantedScopes":["future"]}"""))
    }

    @Test fun aHostCanGrantOrRemoveAnyPermissionRegardlessOfTheRoute() {
        val restricted = hostAccess(emptyList(), listOf("admin", "workspace"), true, false, CloudAccess.Available)
        assertEquals(ScopeSource.Host, restricted.source)
        assertEquals(emptyList<Scope>(), restricted.scopes)
        val granted = listOf(Scope.Admin, Scope.Cloud)
        val relay = hostAccess(granted, null, true, false, CloudAccess.Unavailable(CloudUnavailable.MISSING_SCOPE))
        assertEquals(granted, relay.scopes)
        assertEquals(listOf(Scope.Admin), hostAccess(granted, null, false, false, CloudAccess.Available).scopes)
        assertEquals(listOf(Scope.Admin), hostAccess(granted, null, true, true, CloudAccess.Available).scopes)
    }

    @Test fun onlyDirectLinksUseTheSavedPairingAndAnOlderHostsCloudReplyStillCounts() {
        val saved = listOf("observe", "workspace", "cloud")
        val direct = hostAccess(null, saved, true, false, CloudAccess.Unavailable(CloudUnavailable.MISSING_SCOPE))
        assertEquals(ScopeSource.Pairing, direct.source)
        assertEquals(listOf(Scope.Observe, Scope.Workspace), direct.scopes)
        val relay = hostAccess(null, null, true, false, CloudAccess.Unknown)
        assertEquals(ScopeSource.AccountDefault, relay.source)
        assertEquals(listOf(Scope.Observe, Scope.Drive, Scope.Review, Scope.Cloud), relay.scopes)
        assertEquals(emptyList<Scope>(), hostAccess(null, null, false, false, CloudAccess.Unknown).scopes)
        assertEquals(listOf(Scope.Cloud), hostAccess(null, emptyList(), true, false, CloudAccess.Available).scopes)
    }
}
